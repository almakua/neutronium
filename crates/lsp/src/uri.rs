use std::{
    path::{Path, PathBuf},
    str::FromStr,
};

use lsp_types::Uri;

fn keep(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/')
}

// `file://` uri of an absolute path
pub fn from_path(path: &Path) -> Uri {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if keep(b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    Uri::from_str(&out).unwrap_or_else(|_| Uri::from_str("file:///").expect("valid uri"))
}

pub fn to_path(uri: &Uri) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    if uri.scheme().is_none_or(|s| s.as_str() != "file") {
        return None;
    }
    let raw = uri.path().as_str().as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%'
            && i + 2 < raw.len()
            && let Ok(byte) = u8::from_str_radix(std::str::from_utf8(&raw[i + 1..i + 3]).ok()?, 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(raw[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_with_special_characters() {
        for p in ["/a/b.rs", "/tmp/with space/é#x.rs", "/x/100%/y"] {
            let uri = from_path(Path::new(p));
            assert_eq!(to_path(&uri).as_deref(), Some(Path::new(p)), "{uri:?}");
        }
        assert_eq!(from_path(Path::new("/a b")).as_str(), "file:///a%20b");
    }

    #[test]
    fn non_file_scheme_is_none() {
        let uri = Uri::from_str("https://example.com/x").unwrap();
        assert_eq!(to_path(&uri), None);
    }
}
