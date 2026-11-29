use std::{
    io::{self, BufRead, BufReader, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::Arc,
    thread,
};

use crate::protocol::{Request, Response, decode_line, encode_line};

// `NEUTRONIUM_SOCKET` wins, so terminals talk to the instance they run in
pub fn socket_path() -> PathBuf {
    if let Some(path) = std::env::var_os("NEUTRONIUM_SOCKET").filter(|p| !p.is_empty()) {
        return PathBuf::from(path);
    }
    let home = std::env::var_os("HOME").unwrap_or_default();
    PathBuf::from(home).join("Library/Application Support/neutronium/neu.sock")
}

pub enum Acquired {
    // we own the socket and must serve it
    Listener(UnixListener),
    // another instance answers on it
    InUse,
}

// binds the socket, removing a stale one left by a dead instance
pub fn acquire(path: &Path) -> io::Result<Acquired> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    for _ in 0..2 {
        match UnixListener::bind(path) {
            Ok(listener) => {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
                return Ok(Acquired::Listener(listener));
            }
            Err(err) if err.kind() == io::ErrorKind::AddrInUse => {
                if UnixStream::connect(path).is_ok() {
                    return Ok(Acquired::InUse);
                }
                std::fs::remove_file(path)?;
            }
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(io::ErrorKind::AddrInUse, "socket is busy"))
}

// sends one request and blocks until the reply arrives
pub fn send(path: &Path, request: &Request) -> io::Result<Response> {
    let mut stream = UnixStream::connect(path)?;
    stream.write_all(encode_line(request).as_bytes())?;
    stream.flush()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    if line.is_empty() {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "no reply"));
    }
    decode_line(&line).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

// accepts connections on background threads, the handler may block (for `wait`)
pub fn serve<F>(listener: UnixListener, handler: F)
where
    F: Fn(Request) -> Response + Send + Sync + 'static,
{
    let handler = Arc::new(handler);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let handler = handler.clone();
            thread::spawn(move || handle(stream, &*handler));
        }
    });
}

fn handle(stream: UnixStream, handler: &dyn Fn(Request) -> Response) {
    let mut line = String::new();
    let Ok(read_half) = stream.try_clone() else {
        return;
    };
    if BufReader::new(read_half).read_line(&mut line).is_err() {
        return;
    }
    let response = match decode_line::<Request>(&line) {
        Ok(request) => handler(request),
        Err(err) => Response::error(format!("bad request: {err}")),
    };
    let mut stream = stream;
    let _ = stream.write_all(encode_line(&response).as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Mode;

    fn temp_socket(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("neu-test-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("neu.sock")
    }

    fn open_request() -> Request {
        Request::Open {
            paths: Vec::new(),
            mode: Mode::Tab,
            origin: None,
            wait: false,
            add: false,
        }
    }

    #[test]
    fn request_reply_roundtrip() {
        let path = temp_socket("roundtrip");
        let Acquired::Listener(listener) = acquire(&path).unwrap() else {
            panic!("expected a listener");
        };
        serve(listener, |_| Response::error("seen"));
        let reply = send(&path, &open_request()).unwrap();
        assert_eq!(reply, Response::error("seen"));
    }

    #[test]
    fn second_acquire_sees_the_first() {
        let path = temp_socket("single");
        let Acquired::Listener(listener) = acquire(&path).unwrap() else {
            panic!("expected a listener");
        };
        serve(listener, |_| Response::ok());
        assert!(matches!(acquire(&path).unwrap(), Acquired::InUse));
    }

    #[test]
    fn stale_socket_is_replaced() {
        let path = temp_socket("stale");
        drop(UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        assert!(matches!(acquire(&path).unwrap(), Acquired::Listener(_)));
    }

    #[test]
    fn bad_json_gets_an_error_reply() {
        let path = temp_socket("bad");
        let Acquired::Listener(listener) = acquire(&path).unwrap() else {
            panic!("expected a listener");
        };
        serve(listener, |_| Response::ok());
        let mut stream = UnixStream::connect(&path).unwrap();
        stream.write_all(b"nonsense\n").unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        let reply: Response = decode_line(&line).unwrap();
        assert!(!reply.ok);
    }
}
