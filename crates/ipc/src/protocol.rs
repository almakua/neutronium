use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::location::parse_location;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathSpec {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col: Option<usize>,
}

impl PathSpec {
    // reads `path[:line[:col]]`, an existing file wins over the `:line` reading of its name
    pub fn from_arg(arg: &str, cwd: &Path) -> Self {
        let (path, line, col) = if cwd.join(arg).exists() {
            (arg.to_string(), None, None)
        } else {
            parse_location(arg)
        };
        let absolute = if Path::new(&path).is_absolute() {
            PathBuf::from(path)
        } else {
            cwd.join(path)
        };
        Self {
            path: absolute.to_string_lossy().into_owned(),
            line,
            col,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Split,
    Tab,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
pub enum Request {
    Open {
        paths: Vec<PathSpec>,
        mode: Mode,
        // id of the terminal the command was run from
        origin: Option<String>,
        // reply only once the opened editors are closed
        wait: bool,
        // folders in the paths join the workspace of the window instead of opening one
        #[serde(default, skip_serializing_if = "is_false")]
        add: bool,
    },
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Response {
    pub fn ok() -> Self {
        Self {
            ok: true,
            error: None,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(message.into()),
        }
    }
}

// one json document followed by a newline
pub fn encode_line<T: Serialize>(value: &T) -> String {
    let mut line = serde_json::to_string(value).unwrap_or_default();
    line.push('\n');
    line
}

pub fn decode_line<'a, T: Deserialize<'a>>(line: &'a str) -> Result<T, String> {
    serde_json::from_str(line.trim()).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_request_wire_format() {
        let request = Request::Open {
            paths: vec![PathSpec {
                path: "/a/b.rs".into(),
                line: Some(10),
                col: None,
            }],
            mode: Mode::Split,
            origin: Some("3".into()),
            wait: false,
            add: false,
        };
        let line = encode_line(&request);
        assert!(line.ends_with('\n'));
        assert_eq!(
            line.trim(),
            r#"{"cmd":"open","paths":[{"path":"/a/b.rs","line":10}],"mode":"split","origin":"3","wait":false}"#
        );
        assert_eq!(decode_line::<Request>(&line), Ok(request));
    }

    #[test]
    fn add_is_optional_on_the_wire() {
        let old = r#"{"cmd":"open","paths":[],"mode":"tab","origin":null,"wait":false}"#;
        assert!(matches!(
            decode_line::<Request>(old),
            Ok(Request::Open { add: false, .. })
        ));
        let request = Request::Open {
            paths: Vec::new(),
            mode: Mode::Tab,
            origin: None,
            wait: false,
            add: true,
        };
        let line = encode_line(&request);
        assert!(line.contains(r#""add":true"#));
        assert_eq!(decode_line::<Request>(&line), Ok(request));
    }

    #[test]
    fn null_origin_and_bad_input() {
        let line = r#"{"cmd":"open","paths":[],"mode":"tab","origin":null,"wait":true}"#;
        assert!(matches!(
            decode_line::<Request>(line),
            Ok(Request::Open {
                mode: Mode::Tab,
                origin: None,
                wait: true,
                ..
            })
        ));
        assert!(decode_line::<Request>("{\"cmd\":\"nope\"}").is_err());
        assert!(decode_line::<Request>("garbage").is_err());
    }

    #[test]
    fn args_become_absolute_with_location() {
        let spec = PathSpec::from_arg("src/a.rs:10:2", Path::new("/work"));
        assert_eq!(spec.path, "/work/src/a.rs");
        assert_eq!((spec.line, spec.col), (Some(10), Some(2)));
        let spec = PathSpec::from_arg("/abs/b.rs", Path::new("/work"));
        assert_eq!((spec.path.as_str(), spec.line), ("/abs/b.rs", None));
    }

    #[test]
    fn existing_file_keeps_its_colon_name() {
        let dir = std::env::temp_dir().join(format!("neu-spec-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("odd:3"), "").unwrap();
        let spec = PathSpec::from_arg("odd:3", &dir);
        assert_eq!(spec.line, None);
        assert!(spec.path.ends_with("odd:3"));
    }

    #[test]
    fn response_wire_format() {
        assert_eq!(encode_line(&Response::ok()).trim(), r#"{"ok":true}"#);
        let err = encode_line(&Response::error("boom"));
        assert_eq!(err.trim(), r#"{"ok":false,"error":"boom"}"#);
        assert_eq!(decode_line::<Response>(&err), Ok(Response::error("boom")));
    }
}
