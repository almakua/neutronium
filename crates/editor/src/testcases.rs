use ropey::Rope;
use tasks::{CaseKind, Lang, TestCase};
use tree_sitter::{Node, Tree};

// deep enough for any real file, keeps a broken tree from recursing forever
const MAX_DEPTH: usize = 64;

// the tests and test groups of a parsed file
pub(crate) fn discover(language: &str, tree: &Tree, rope: &Rope) -> Vec<TestCase> {
    let Some(lang) = Lang::from_language(language) else {
        return Vec::new();
    };
    let mut walker = Walker {
        lang,
        rope,
        scope: Vec::new(),
        out: Vec::new(),
    };
    walker.visit(tree.root_node(), 0);
    walker.out
}

struct Walker<'a> {
    lang: Lang,
    rope: &'a Rope,
    scope: Vec<String>,
    out: Vec<TestCase>,
}

impl Walker<'_> {
    fn text(&self, node: Node) -> String {
        let range = node.byte_range();
        let end = range.end.min(self.rope.len_bytes());
        self.rope.byte_slice(range.start.min(end)..end).to_string()
    }

    fn field(&self, node: Node, name: &str) -> Option<String> {
        node.child_by_field_name(name).map(|n| self.text(n))
    }

    fn push(&mut self, kind: CaseKind, name: String, node: Node, at: Node) {
        self.out.push(TestCase {
            kind,
            lang: self.lang,
            name,
            scope: self.scope.clone(),
            line: at.start_position().row,
            end_line: node.end_position().row,
        });
    }

    fn children(&mut self, node: Node, depth: usize) {
        let mut cursor = node.walk();
        let kids: Vec<Node> = node.children(&mut cursor).collect();
        for child in kids {
            self.visit(child, depth + 1);
        }
    }

    fn visit(&mut self, node: Node, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        match self.lang {
            Lang::Rust => self.rust(node, depth),
            Lang::Python => self.python(node, depth),
            Lang::Go => self.go(node, depth),
            Lang::Js => self.js(node, depth),
        }
    }

    // rust

    // attribute texts right above an item, comments in between are skipped
    fn attributes(&self, node: Node) -> Vec<String> {
        let mut out = Vec::new();
        let mut prev = node.prev_sibling();
        while let Some(p) = prev {
            match p.kind() {
                "attribute_item" => out.push(self.text(p)),
                "line_comment" | "block_comment" => {}
                _ => break,
            }
            prev = p.prev_sibling();
        }
        out
    }

    fn rust(&mut self, node: Node, depth: usize) {
        match node.kind() {
            "function_item" => {
                let is_test = self.attributes(node).iter().any(|a| is_test_attribute(a));
                if let (true, Some(name)) = (is_test, node.child_by_field_name("name")) {
                    let at = name;
                    let name = self.text(name);
                    self.push(CaseKind::Test, name, node, at);
                }
            }
            "mod_item" => {
                let Some(name_node) = node.child_by_field_name("name") else {
                    return;
                };
                let name = self.text(name_node);
                let cfg_test = self
                    .attributes(node)
                    .iter()
                    .any(|a| a.replace(' ', "").contains("cfg(test)"));
                if node.child_by_field_name("body").is_none() {
                    return;
                }
                if cfg_test || name == "tests" || name == "test" {
                    self.push(CaseKind::Suite, name.clone(), node, name_node);
                }
                self.scope.push(name);
                self.children(node, depth);
                self.scope.pop();
            }
            _ => self.children(node, depth),
        }
    }

    // python

    fn python(&mut self, node: Node, depth: usize) {
        match node.kind() {
            "class_definition" => {
                let Some(name_node) = node.child_by_field_name("name") else {
                    return;
                };
                let name = self.text(name_node);
                let unittest = self
                    .field(node, "superclasses")
                    .is_some_and(|s| s.contains("TestCase"));
                if !(name.starts_with("Test") || unittest) {
                    return;
                }
                self.push(CaseKind::Suite, name.clone(), node, name_node);
                self.scope.push(name);
                self.children(node, depth);
                self.scope.pop();
            }
            "function_definition" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let name = self.text(name_node);
                    if name.starts_with("test") {
                        self.push(CaseKind::Test, name, node, name_node);
                    }
                }
            }
            _ => self.children(node, depth),
        }
    }

    // go

    fn go(&mut self, node: Node, depth: usize) {
        if node.kind() != "function_declaration" {
            if matches!(node.kind(), "source_file") {
                self.children(node, depth);
            }
            return;
        }
        let Some(name_node) = node.child_by_field_name("name") else {
            return;
        };
        let name = self.text(name_node);
        let rest = name.strip_prefix("Test");
        let named = rest.is_some_and(|r| !r.chars().next().is_some_and(|c| c.is_lowercase()));
        let takes_t = self
            .field(node, "parameters")
            .is_some_and(|p| p.contains("testing.T"));
        if named && takes_t {
            self.push(CaseKind::Test, name, node, name_node);
        }
    }

    // javascript and typescript

    // the call is `test(...)`, `it.only(...)` or `describe(...)`: the function name it stands for
    fn js_callee(&self, call: Node) -> Option<String> {
        let function = call.child_by_field_name("function")?;
        let name = match function.kind() {
            "identifier" => self.text(function),
            "member_expression" => {
                let object = function.child_by_field_name("object")?;
                let property = self.field(function, "property")?;
                if object.kind() != "identifier"
                    || !matches!(property.as_str(), "only" | "skip" | "concurrent" | "todo")
                {
                    return None;
                }
                self.text(object)
            }
            _ => return None,
        };
        matches!(name.as_str(), "test" | "it" | "describe").then_some(name)
    }

    // the title of a call: its first argument when that is a plain string
    fn js_title(&self, call: Node) -> Option<String> {
        let arguments = call.child_by_field_name("arguments")?;
        let first = arguments.named_child(0)?;
        let text = self.text(first);
        match first.kind() {
            "string" => Some(text[1..text.len().saturating_sub(1)].to_string()),
            "template_string" if !text.contains("${") => {
                Some(text[1..text.len().saturating_sub(1)].to_string())
            }
            _ => None,
        }
    }

    fn js(&mut self, node: Node, depth: usize) {
        if node.kind() != "call_expression" {
            return self.children(node, depth);
        }
        let (Some(callee), Some(title)) = (self.js_callee(node), self.js_title(node)) else {
            return self.children(node, depth);
        };
        if callee == "describe" {
            self.push(CaseKind::Suite, title.clone(), node, node);
            self.scope.push(title);
            self.children(node, depth);
            self.scope.pop();
        } else {
            self.push(CaseKind::Test, title, node, node);
        }
    }
}

// `#[test]`, `#[tokio::test(flavor = "x")]`, `#[rstest]` and the like
fn is_test_attribute(attribute: &str) -> bool {
    let inner = attribute.trim().trim_start_matches("#[").trim_start();
    let path: String = inner
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == ':')
        .collect();
    matches!(
        path.rsplit("::").next(),
        Some("test" | "rstest" | "test_case")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Text, language::language_by_name, syntax::Syntax};

    fn found(language: &str, source: &str) -> Vec<(CaseKind, String, usize)> {
        let text = Text::with_text(source);
        let mut syntax = Syntax::default();
        syntax.set_language(language_by_name(language));
        let job = syntax.start_parse(&text).unwrap();
        syntax.finish_parse(job.run());
        syntax
            .tests()
            .iter()
            .map(|t| (t.kind, t.id(), t.line))
            .collect()
    }

    #[test]
    fn rust_tests_and_test_modules() {
        let src = "fn helper() {}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn adds() {}\n\n    // note\n    #[tokio::test(flavor = \"x\")]\n    async fn later() {}\n\n    fn not_a_test() {}\n\n    mod inner {\n        #[test]\n        fn deep() {}\n    }\n}\n";
        assert_eq!(
            found("rust", src),
            [
                (CaseKind::Suite, "tests".into(), 3),
                (CaseKind::Test, "tests::adds".into(), 7),
                (CaseKind::Test, "tests::later".into(), 11),
                (CaseKind::Test, "tests::inner::deep".into(), 17),
            ]
        );
    }

    #[test]
    fn rust_test_attribute_forms() {
        assert!(is_test_attribute("#[test]"));
        assert!(is_test_attribute("#[tokio::test]"));
        assert!(is_test_attribute("#[ test ]"));
        assert!(is_test_attribute("#[rstest]"));
        assert!(!is_test_attribute("#[cfg(test)]"));
        assert!(!is_test_attribute("#[derive(Debug)]"));
        assert!(!is_test_attribute("#[test_helper]"));
    }

    #[test]
    fn python_functions_and_classes() {
        let src = "import unittest\n\ndef test_top():\n    pass\n\ndef helper():\n    pass\n\nclass TestThing:\n    def test_a(self):\n        pass\n    def check(self):\n        pass\n\nclass Plain:\n    def test_hidden(self):\n        pass\n\nclass Cases(unittest.TestCase):\n    def test_b(self):\n        pass\n";
        assert_eq!(
            found("python", src),
            [
                (CaseKind::Test, "test_top".into(), 2),
                (CaseKind::Suite, "TestThing".into(), 8),
                (CaseKind::Test, "TestThing::test_a".into(), 9),
                (CaseKind::Suite, "Cases".into(), 18),
                (CaseKind::Test, "Cases::test_b".into(), 19),
            ]
        );
    }

    #[test]
    fn go_test_functions() {
        let src = "package x\n\nimport \"testing\"\n\nfunc TestAdd(t *testing.T) {}\n\nfunc Testimony(t *testing.T) {}\n\nfunc TestNoArg() {}\n\nfunc helper(t *testing.T) {}\n\nfunc Test_under(t *testing.T) {}\n";
        assert_eq!(
            found("go", src),
            [
                (CaseKind::Test, "TestAdd".into(), 4),
                (CaseKind::Test, "Test_under".into(), 12),
            ]
        );
    }

    #[test]
    fn js_calls_and_describe_blocks() {
        let src = "describe('math', () => {\n  test('adds', () => {});\n  it.only(\"subtracts\", () => {});\n  describe('nested', () => {\n    it(`works`, () => {});\n  });\n  test(dynamic, () => {});\n});\nfoo('x');\n";
        assert_eq!(
            found("javascript", src),
            [
                (CaseKind::Suite, "math".into(), 0),
                (CaseKind::Test, "math adds".into(), 1),
                (CaseKind::Test, "math subtracts".into(), 2),
                (CaseKind::Suite, "math nested".into(), 3),
                (CaseKind::Test, "math nested works".into(), 4),
            ]
        );
        let ts = "it('typed', async () => { const x: number = 1; });";
        assert_eq!(
            found("typescript", ts),
            [(CaseKind::Test, "typed".into(), 0)]
        );
    }

    #[test]
    fn other_languages_have_no_tests() {
        assert!(found("toml", "a = 1").is_empty());
    }
}
