// a language whose tests can be found in the editor
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Rust,
    Python,
    Go,
    Js,
}

impl Lang {
    // from a file name
    pub fn from_path(path: &std::path::Path) -> Option<Self> {
        Some(match path.extension()?.to_str()? {
            "rs" => Lang::Rust,
            "py" => Lang::Python,
            "go" => Lang::Go,
            "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" => Lang::Js,
            _ => return None,
        })
    }

    // from the name of an editor language
    pub fn from_language(name: &str) -> Option<Self> {
        Some(match name {
            "rust" => Lang::Rust,
            "python" => Lang::Python,
            "go" => Lang::Go,
            "javascript" | "typescript" | "tsx" => Lang::Js,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseKind {
    Test,
    // a module, class or describe block holding tests
    Suite,
}

// a test or a group of tests found in a file
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestCase {
    pub kind: CaseKind,
    pub lang: Lang,
    pub name: String,
    // enclosing modules, classes or describe blocks, outermost first
    pub scope: Vec<String>,
    // 0 based line of the name and of the last line of the test
    pub line: usize,
    pub end_line: usize,
}

impl TestCase {
    // the name inside its file, like `tests::adds` or `TestX::test_y`
    pub fn id(&self) -> String {
        let parts = self.scope.iter().chain(std::iter::once(&self.name));
        let sep = match self.lang {
            Lang::Rust | Lang::Python => "::",
            Lang::Go => "/",
            Lang::Js => " ",
        };
        parts.cloned().collect::<Vec<_>>().join(sep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(lang: Lang, scope: &[&str], name: &str) -> TestCase {
        TestCase {
            kind: CaseKind::Test,
            lang,
            name: name.into(),
            scope: scope.iter().map(|s| s.to_string()).collect(),
            line: 0,
            end_line: 0,
        }
    }

    #[test]
    fn ids_follow_each_framework() {
        assert_eq!(case(Lang::Rust, &["a", "tests"], "x").id(), "a::tests::x");
        assert_eq!(
            case(Lang::Python, &["TestA"], "test_b").id(),
            "TestA::test_b"
        );
        assert_eq!(case(Lang::Go, &[], "TestX").id(), "TestX");
        assert_eq!(
            case(Lang::Js, &["math", "adds"], "two").id(),
            "math adds two"
        );
        assert_eq!(Lang::from_language("tsx"), Some(Lang::Js));
        assert_eq!(Lang::from_language("toml"), None);
    }
}
