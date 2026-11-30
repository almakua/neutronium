use std::{
    io,
    path::{Path, PathBuf},
};

const ZSHENV: &str = include_str!("../shell/zshenv");
const ZPROFILE: &str = include_str!("../shell/zprofile");
const ZSHRC: &str = include_str!("../shell/zshrc");
const BASH_RC: &str = include_str!("../shell/bash_rc");

// how to start the shell: program, arguments and extra environment
#[derive(Debug, PartialEq, Eq)]
pub struct ShellSpec {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

// `~/Library/Application Support/neutronium/shell`
pub fn integration_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Application Support/neutronium/shell"))
}

// writes the embedded wrapper scripts, leaving files that are already current alone
pub fn install_scripts(base: &Path) -> io::Result<()> {
    let files = [
        ("zsh/.zshenv", ZSHENV),
        ("zsh/.zprofile", ZPROFILE),
        ("zsh/.zshrc", ZSHRC),
        ("bash/rc.bash", BASH_RC),
    ];
    for (name, content) in files {
        let path = base.join(name);
        if std::fs::read_to_string(&path).is_ok_and(|current| current == content) {
            continue;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, content)?;
    }
    Ok(())
}

// login shell, with the wrappers that report the cwd when the shell is zsh or bash
pub fn shell_spec(
    shell: &str,
    integration: Option<&Path>,
    user_zdotdir: Option<&str>,
    home: &str,
) -> ShellSpec {
    let name = Path::new(shell)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut spec = ShellSpec {
        program: shell.to_string(),
        args: vec!["-l".into()],
        env: Vec::new(),
    };
    let Some(dir) = integration else {
        return spec;
    };
    match name.as_str() {
        "zsh" => {
            let user = user_zdotdir.filter(|d| !d.is_empty()).unwrap_or(home);
            spec.env.push((
                "ZDOTDIR".into(),
                dir.join("zsh").to_string_lossy().into_owned(),
            ));
            spec.env
                .push(("NEUTRONIUM_USER_ZDOTDIR".into(), user.to_string()));
        }
        "bash" => {
            spec.args = vec![
                "--rcfile".into(),
                dir.join("bash/rc.bash").to_string_lossy().into_owned(),
                "-i".into(),
            ];
        }
        _ => return spec,
    }
    // tells the terminal to size for command blocks before the first prompt arrives
    spec.env
        .push(("NEUTRONIUM_SHELL_INTEGRATION".into(), "1".into()));
    spec
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zsh_gets_the_zdotdir_wrapper() {
        let spec = shell_spec("/bin/zsh", Some(Path::new("/s")), None, "/home/me");
        assert_eq!(spec.args, ["-l"]);
        assert!(spec.env.contains(&("ZDOTDIR".into(), "/s/zsh".into())));
        assert!(
            spec.env
                .contains(&("NEUTRONIUM_USER_ZDOTDIR".into(), "/home/me".into()))
        );
        assert!(
            spec.env
                .contains(&("NEUTRONIUM_SHELL_INTEGRATION".into(), "1".into()))
        );
    }

    #[test]
    fn existing_zdotdir_is_preserved() {
        let spec = shell_spec("/bin/zsh", Some(Path::new("/s")), Some("/conf/zsh"), "/h");
        assert!(
            spec.env
                .contains(&("NEUTRONIUM_USER_ZDOTDIR".into(), "/conf/zsh".into()))
        );
    }

    #[test]
    fn bash_uses_an_rcfile() {
        let spec = shell_spec("/usr/local/bin/bash", Some(Path::new("/s")), None, "/h");
        assert_eq!(spec.args, ["--rcfile", "/s/bash/rc.bash", "-i"]);
        assert_eq!(
            spec.env,
            [("NEUTRONIUM_SHELL_INTEGRATION".to_string(), "1".to_string())]
        );
    }

    #[test]
    fn other_shells_just_log_in() {
        let spec = shell_spec("/opt/homebrew/bin/fish", Some(Path::new("/s")), None, "/h");
        assert_eq!(spec.args, ["-l"]);
        assert!(spec.env.is_empty());
        let spec = shell_spec("/bin/zsh", None, None, "/h");
        assert!(spec.env.is_empty());
    }

    #[test]
    fn scripts_are_written_once() {
        let dir = std::env::temp_dir().join(format!("neu-shell-{}", std::process::id()));
        install_scripts(&dir).unwrap();
        assert!(dir.join("zsh/.zshrc").exists());
        assert!(dir.join("bash/rc.bash").exists());
        let before = std::fs::metadata(dir.join("zsh/.zshrc"))
            .unwrap()
            .modified()
            .unwrap();
        install_scripts(&dir).unwrap();
        let after = std::fs::metadata(dir.join("zsh/.zshrc"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(before, after);
    }
}
