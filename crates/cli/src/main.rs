use std::{
    env, io,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio, exit},
    thread,
    time::{Duration, Instant},
};

use ipc::{Mode, PathSpec, Request};

const USAGE: &str = "usage: neu [-s] [-w] <path[:line[:col]]|dir|file.neutronium-workspace>...
       neu --add [dir]...
       neu --install

  dir        open (or focus) the window of that folder
  workspace  open a workspace file in its window
  --add      add the folders (the current one without arguments) to the workspace of this window
  -s         open in a split right of this terminal (default: a tab of the editor pane)
  -t         same as the default, kept for compatibility
  -w         wait until the opened editors are closed
  --install  symlink neu into /usr/local/bin (or ~/.local/bin)";

struct Args {
    split: bool,
    wait: bool,
    add: bool,
    install: bool,
    specs: Vec<String>,
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args {
        split: false,
        wait: false,
        add: false,
        install: false,
        specs: Vec::new(),
    };
    let mut only_paths = false;
    for arg in args {
        match arg.as_str() {
            _ if only_paths => parsed.specs.push(arg),
            "--" => only_paths = true,
            "-s" | "--split" => parsed.split = true,
            // the default already opens tabs
            "-t" | "--tab" => parsed.split = false,
            "-w" | "--wait" => parsed.wait = true,
            "-a" | "--add" => parsed.add = true,
            "--install" => parsed.install = true,
            "-h" | "--help" => return Err(USAGE.to_string()),
            flag if flag.starts_with('-') && flag.len() > 1 => {
                return Err(format!("unknown option {flag}\n{USAGE}"));
            }
            _ => parsed.specs.push(arg),
        }
    }
    Ok(parsed)
}

// the app next to this binary, following the symlink `neu --install` makes
fn neutronium_binary() -> PathBuf {
    env::current_exe()
        .and_then(|exe| exe.canonicalize())
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("neutronium")))
        .filter(|path| path.exists())
        .unwrap_or_else(|| PathBuf::from("neutronium"))
}

// starts the app detached from this terminal
fn launch(paths: &[PathSpec]) -> io::Result<()> {
    Command::new(neutronium_binary())
        .args(paths.iter().map(|p| &p.path))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
}

fn wait_for_app(socket: &Path) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if std::os::unix::net::UnixStream::connect(socket).is_ok() {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    false
}

fn install() -> io::Result<()> {
    let exe = env::current_exe()?.canonicalize()?;
    let system = PathBuf::from("/usr/local/bin/neu");
    match link(&exe, &system) {
        Ok(()) => println!("linked {}", system.display()),
        Err(_) => {
            let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
            let dir = home.join(".local/bin");
            std::fs::create_dir_all(&dir)?;
            let local = dir.join("neu");
            link(&exe, &local)?;
            println!("linked {}", local.display());
            println!("add it to your PATH: export PATH=\"$HOME/.local/bin:$PATH\"");
        }
    }
    Ok(())
}

fn link(target: &Path, at: &Path) -> io::Result<()> {
    if at.symlink_metadata().is_ok() {
        std::fs::remove_file(at)?;
    }
    std::os::unix::fs::symlink(target, at)
}

fn fail(message: impl std::fmt::Display) -> ! {
    eprintln!("neu: {message}");
    exit(1)
}

fn main() {
    let args = match parse_args(env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            exit(2);
        }
    };
    if args.install {
        if let Err(err) = install() {
            fail(err);
        }
        return;
    }

    let cwd = env::current_dir().unwrap_or_default();
    let mut paths: Vec<PathSpec> = args
        .specs
        .iter()
        .map(|s| PathSpec::from_arg(s, &cwd))
        .collect();
    // `neu --add` alone adds the folder it runs in
    if args.add && paths.is_empty() {
        paths.push(PathSpec::from_arg(".", &cwd));
    }
    let origin = env::var("NEUTRONIUM_TERMINAL_ID")
        .ok()
        .filter(|id| !id.is_empty());
    let mode = if origin.is_some() && args.split {
        Mode::Split
    } else {
        Mode::Tab
    };
    let request = Request::Open {
        paths: paths.clone(),
        mode,
        origin,
        wait: args.wait,
        add: args.add,
    };

    let socket = ipc::socket_path();
    let reply = match ipc::send(&socket, &request) {
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            // nobody answers: start the app, with the paths unless we must wait
            let launch_paths = if args.wait { &[][..] } else { &paths[..] };
            if let Err(err) = launch(launch_paths) {
                fail(format!("cannot start neutronium: {err}"));
            }
            if !args.wait {
                return;
            }
            if !wait_for_app(&socket) {
                fail("neutronium did not come up");
            }
            ipc::send(&socket, &request)
        }
        other => other,
    };
    match reply {
        Ok(reply) if reply.ok => {}
        Ok(reply) => fail(reply.error.unwrap_or_else(|| "request failed".into())),
        Err(err) => fail(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        parse_args(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn flags_and_paths() {
        let args = parse(&["-s", "-w", "a.rs:3", "b.rs"]).unwrap();
        assert!(args.split && args.wait && !args.install);
        assert_eq!(args.specs, ["a.rs:3", "b.rs"]);
    }

    #[test]
    fn add_flag() {
        let args = parse(&["--add", "../lib"]).unwrap();
        assert!(args.add);
        assert_eq!(args.specs, ["../lib"]);
        assert!(!parse(&["a.rs"]).unwrap().add);
    }

    #[test]
    fn double_dash_ends_options() {
        let args = parse(&["--", "-s"]).unwrap();
        assert!(!args.split);
        assert_eq!(args.specs, ["-s"]);
    }

    #[test]
    fn tab_flag_is_the_default() {
        assert!(!parse(&["a.rs"]).unwrap().split);
        assert!(!parse(&["-t", "a.rs"]).unwrap().split);
        assert!(!parse(&["-s", "-t", "a.rs"]).unwrap().split);
    }

    #[test]
    fn unknown_flag_is_an_error() {
        assert!(parse(&["--nope"]).is_err());
    }
}
