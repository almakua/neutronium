use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
};

fn command(workdir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(workdir)
        // never wait for a password or an editor, errors come back as text
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn failure(stdout: &str, stderr: &str, code: Option<i32>) -> String {
    let stderr = stderr.trim();
    if !stderr.is_empty() {
        return stderr.to_string();
    }
    let stdout = stdout.trim();
    if !stdout.is_empty() {
        return stdout.to_string();
    }
    format!("git exited with status {}", code.unwrap_or(-1))
}

// runs git and returns its stdout, the error is the text git printed
pub fn run(workdir: &Path, args: &[&str], stdin: Option<&str>) -> Result<String, String> {
    let mut cmd = command(workdir, args);
    if stdin.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().map_err(|e| format!("cannot run git: {e}"))?;
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let input = input.as_bytes().to_vec();
        // written from a thread so a big patch cannot deadlock against the output pipes
        std::thread::spawn(move || {
            let _ = pipe.write_all(&input);
        });
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        Ok(stdout)
    } else {
        Err(failure(
            &stdout,
            &String::from_utf8_lossy(&out.stderr),
            out.status.code(),
        ))
    }
}

// like `run`, reporting each line git writes to stderr while it works (fetch, push progress)
pub fn run_streaming(
    workdir: &Path,
    args: &[&str],
    mut progress: impl FnMut(&str),
) -> Result<String, String> {
    let mut child = command(workdir, args)
        .spawn()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let mut stdout_pipe = child.stdout.take();
    let stdout_reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(pipe) = stdout_pipe.as_mut() {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    });
    let mut all_err = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let mut buf = [0u8; 1024];
        let mut line = Vec::new();
        loop {
            let n = match stderr.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            for &byte in &buf[..n] {
                // progress lines end with \r, normal ones with \n
                if byte == b'\n' || byte == b'\r' {
                    if !line.is_empty() {
                        let text = String::from_utf8_lossy(&line).into_owned();
                        progress(&text);
                        all_err.push_str(&text);
                        all_err.push('\n');
                        line.clear();
                    }
                } else {
                    line.push(byte);
                }
            }
        }
        if !line.is_empty() {
            let text = String::from_utf8_lossy(&line).into_owned();
            progress(&text);
            all_err.push_str(&text);
        }
    }
    let status = child
        .wait()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let stdout = stdout_reader.join().unwrap_or_default();
    if status.success() {
        Ok(stdout)
    } else {
        Err(failure(&stdout, &all_err, status.code()))
    }
}
