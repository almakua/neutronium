use std::{
    collections::{HashMap, VecDeque},
    fmt,
    future::Future,
    io::BufReader,
    path::Path,
    pin::Pin,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
        mpsc,
    },
    task::{Context, Poll},
    thread,
    time::{Duration, Instant},
};

use futures::channel::{mpsc::UnboundedReceiver, oneshot};
use lsp_types::request::Request;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::framing;

#[derive(Clone, Debug, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default)]
    pub data: Option<Value>,
}

impl RpcError {
    pub const REQUEST_CANCELLED: i64 = -32800;
    pub const CONTENT_MODIFIED: i64 = -32801;
    pub const SERVER_CANCELLED: i64 = -32802;
}

#[derive(Clone, Debug)]
pub enum RequestError {
    Rpc(RpcError),
    // the server went away or the request was cancelled locally
    Closed,
    Decode(String),
}

impl RequestError {
    // errors that just mean "stale answer", not worth telling the user about
    pub fn is_benign(&self) -> bool {
        match self {
            RequestError::Closed => true,
            RequestError::Rpc(e) => matches!(
                e.code,
                RpcError::REQUEST_CANCELLED
                    | RpcError::CONTENT_MODIFIED
                    | RpcError::SERVER_CANCELLED
            ),
            RequestError::Decode(_) => false,
        }
    }
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RequestError::Rpc(e) => write!(f, "{} ({})", e.message, e.code),
            RequestError::Closed => write!(f, "language server closed"),
            RequestError::Decode(e) => write!(f, "bad response: {e}"),
        }
    }
}

// what the server sends on its own
#[derive(Debug)]
pub enum Incoming {
    Notification {
        method: String,
        params: Value,
    },
    // answer with `Client::respond` using the same id
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    // the process ended, with its exit code when known
    Exited(Option<i32>),
}

type Callback = Box<dyn FnOnce(Result<Value, RequestError>) + Send>;

// an answer on its way, decoded off the main thread
pub struct Pending<T> {
    pub id: i64,
    rx: oneshot::Receiver<Result<T, RequestError>>,
}

impl<T> Future for Pending<T> {
    type Output = Result<T, RequestError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match Pin::new(&mut self.rx).poll(cx) {
            Poll::Ready(Ok(result)) => Poll::Ready(result),
            Poll::Ready(Err(_)) => Poll::Ready(Err(RequestError::Closed)),
            Poll::Pending => Poll::Pending,
        }
    }
}

struct Inner {
    name: String,
    out: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    pending: Arc<Mutex<HashMap<i64, Callback>>>,
    next_id: AtomicI64,
    child: Arc<Mutex<Child>>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    closed: Arc<AtomicBool>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // closing stdin first lets well behaved servers leave on their own
        self.out.lock().unwrap().take();
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

impl Client {
    // starts the server process and the threads that talk to it
    pub fn spawn(
        name: &str,
        command: &[String],
        cwd: &Path,
        env: &[(String, String)],
    ) -> std::io::Result<(Client, UnboundedReceiver<Incoming>)> {
        let (program, args) = command
            .split_first()
            .ok_or_else(|| std::io::Error::other("empty command"))?;
        let mut child = Command::new(program)
            .args(args)
            .envs(env.iter().map(|(k, v)| (k, v)))
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");

        let (events, incoming) = futures::channel::mpsc::unbounded();
        let (out, out_rx) = mpsc::channel::<Vec<u8>>();
        let pending: Arc<Mutex<HashMap<i64, Callback>>> = Arc::default();
        let tail: Arc<Mutex<VecDeque<String>>> = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(child));

        thread::spawn(move || {
            use std::io::Write;
            let mut stdin = stdin;
            while let Ok(bytes) = out_rx.recv() {
                if stdin.write_all(&bytes).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        });

        let lines = tail.clone();
        thread::spawn(move || {
            use std::io::BufRead;
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let mut lines = lines.lock().unwrap();
                if lines.len() >= 30 {
                    lines.pop_front();
                }
                lines.push_back(line);
            }
        });

        let reader_pending = pending.clone();
        let reader_closed = closed.clone();
        let reader_child = child.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Ok(Some(message)) = framing::read_message(&mut reader) {
                dispatch(message, &reader_pending, &events);
            }
            reader_closed.store(true, Ordering::SeqCst);
            let callbacks: Vec<Callback> = reader_pending
                .lock()
                .unwrap()
                .drain()
                .map(|(_, c)| c)
                .collect();
            for callback in callbacks {
                callback(Err(RequestError::Closed));
            }
            // give the process a moment to report its status
            let deadline = Instant::now() + Duration::from_millis(200);
            let code = loop {
                if let Ok(Some(status)) = reader_child.lock().unwrap().try_wait() {
                    break status.code();
                }
                if Instant::now() > deadline {
                    break None;
                }
                thread::sleep(Duration::from_millis(10));
            };
            let _ = events.unbounded_send(Incoming::Exited(code));
        });

        let client = Client {
            inner: Arc::new(Inner {
                name: name.to_string(),
                out: Mutex::new(Some(out)),
                pending,
                next_id: AtomicI64::new(1),
                child,
                stderr: tail,
                closed,
            }),
        };
        Ok((client, incoming))
    }

    pub fn name(&self) -> &str {
        &self.inner.name
    }

    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }

    pub fn stderr_tail(&self) -> Vec<String> {
        self.inner.stderr.lock().unwrap().iter().cloned().collect()
    }

    fn send(&self, message: &Value) -> bool {
        let bytes = framing::encode(message);
        match self.inner.out.lock().unwrap().as_ref() {
            Some(tx) => tx.send(bytes).is_ok(),
            None => false,
        }
    }

    // low level request, `callback` runs on the reader thread
    pub fn request_with(
        &self,
        method: &str,
        params: Value,
        callback: impl FnOnce(Result<Value, RequestError>) + Send + 'static,
    ) -> i64 {
        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        self.inner
            .pending
            .lock()
            .unwrap()
            .insert(id, Box::new(callback));
        let sent = !self.is_closed()
            && self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        if !sent && let Some(callback) = self.inner.pending.lock().unwrap().remove(&id) {
            callback(Err(RequestError::Closed));
        }
        id
    }

    pub fn request_raw(&self, method: &str, params: Value) -> Pending<Value> {
        let (tx, rx) = oneshot::channel();
        let id = self.request_with(method, params, move |result| {
            let _ = tx.send(result);
        });
        Pending { id, rx }
    }

    // typed request, the answer is decoded on the reader thread
    pub fn request<R: Request>(&self, params: R::Params) -> Pending<R::Result>
    where
        R::Result: DeserializeOwned + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let params = serde_json::to_value(params).unwrap_or(Value::Null);
        let id = self.request_with(R::METHOD, params, move |result| {
            let result = result.and_then(|value| {
                serde_json::from_value(value).map_err(|e| RequestError::Decode(e.to_string()))
            });
            let _ = tx.send(result);
        });
        Pending { id, rx }
    }

    // drops the local waiter and tells the server to stop working on it
    pub fn cancel(&self, id: i64) {
        self.inner.pending.lock().unwrap().remove(&id);
        self.notify_raw("$/cancelRequest", json!({ "id": id }));
    }

    pub fn notify<N: lsp_types::notification::Notification>(&self, params: N::Params) {
        let params = serde_json::to_value(params).unwrap_or(Value::Null);
        self.notify_raw(N::METHOD, params);
    }

    pub fn notify_raw(&self, method: &str, params: Value) {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    pub fn respond(&self, id: Value, result: Value) {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    pub fn respond_error(&self, id: Value, code: i64, message: &str) {
        self.send(
            &json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
        );
    }

    // shutdown request and exit notification, then the process is killed if it lingers
    pub fn shutdown_blocking(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let (tx, rx) = mpsc::channel();
        self.request_with("shutdown", Value::Null, move |_| {
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(timeout);
        self.notify_raw("exit", Value::Null);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.inner.child.lock().unwrap().try_wait() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.inner.child.lock().unwrap().kill();
    }
}

fn dispatch(
    message: Value,
    pending: &Mutex<HashMap<i64, Callback>>,
    events: &futures::channel::mpsc::UnboundedSender<Incoming>,
) {
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .map(String::from);
    let id = message.get("id").cloned();
    match (method, id) {
        (Some(method), Some(id)) => {
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            let _ = events.unbounded_send(Incoming::Request { id, method, params });
        }
        (Some(method), None) => {
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            let _ = events.unbounded_send(Incoming::Notification { method, params });
        }
        (None, Some(id)) => {
            let Some(id) = id.as_i64() else { return };
            let Some(callback) = pending.lock().unwrap().remove(&id) else {
                return;
            };
            let result = match message.get("error") {
                Some(error) => Err(match serde_json::from_value::<RpcError>(error.clone()) {
                    Ok(e) => RequestError::Rpc(e),
                    Err(e) => RequestError::Decode(e.to_string()),
                }),
                None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
            };
            callback(result);
        }
        (None, None) => {}
    }
}
