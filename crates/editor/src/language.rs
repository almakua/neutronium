use std::{path::Path, sync::OnceLock};

use tree_sitter::Query;

// theme slot a highlight capture maps to
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Keyword,
    Function,
    Type,
    String,
    Number,
    Comment,
    Constant,
    Variable,
    Property,
    Operator,
    Punctuation,
    Attribute,
    Tag,
    Parameter,
    Macro,
}

impl Slot {
    pub fn from_capture(name: &str) -> Option<Slot> {
        let slot = match name {
            "text.title" | "markup.heading" => Slot::Keyword,
            "text.literal" | "markup.raw" => Slot::String,
            "text.uri" | "markup.link" => Slot::Function,
            "text.reference" => Slot::Constant,
            "string.escape" | "escape" => Slot::Operator,
            "function.macro" => Slot::Macro,
            "variable.parameter" => Slot::Parameter,
            _ => match name.split('.').next()? {
                "keyword" | "conditional" | "repeat" | "include" | "exception" => Slot::Keyword,
                "function" | "method" => Slot::Function,
                "type" | "constructor" | "module" | "namespace" => Slot::Type,
                "string" | "character" => Slot::String,
                "number" | "float" => Slot::Number,
                "comment" => Slot::Comment,
                "constant" | "boolean" | "label" => Slot::Constant,
                "variable" => Slot::Variable,
                "parameter" => Slot::Parameter,
                "property" | "field" => Slot::Property,
                "operator" => Slot::Operator,
                "punctuation" | "delimiter" => Slot::Punctuation,
                "attribute" => Slot::Attribute,
                "tag" => Slot::Tag,
                _ => return None,
            },
        };
        Some(slot)
    }
}

// the name of a language as the interface writes it
pub fn display_name(name: &str) -> String {
    match name {
        "javascript" => "JavaScript".into(),
        "typescript" => "TypeScript".into(),
        "tsx" => "TSX".into(),
        "json" | "toml" | "yaml" | "css" | "html" => name.to_uppercase(),
        _ => {
            let mut chars = name.chars();
            chars.next().map_or(String::new(), |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentStyle {
    Line(&'static str),
    Block(&'static str, &'static str),
}

pub struct LoadedQuery {
    pub query: Query,
    // slot of every capture index
    pub slots: Vec<Option<Slot>>,
}

pub struct Language {
    pub name: &'static str,
    extensions: &'static [&'static str],
    file_names: &'static [&'static str],
    grammar: fn() -> tree_sitter::Language,
    highlights: fn() -> String,
    pub comment: Option<CommentStyle>,
    query: OnceLock<Option<LoadedQuery>>,
}

impl Language {
    const fn new(
        name: &'static str,
        extensions: &'static [&'static str],
        file_names: &'static [&'static str],
        grammar: fn() -> tree_sitter::Language,
        highlights: fn() -> String,
        comment: Option<CommentStyle>,
    ) -> Self {
        Self {
            name,
            extensions,
            file_names,
            grammar,
            highlights,
            comment,
            query: OnceLock::new(),
        }
    }

    pub fn grammar(&self) -> tree_sitter::Language {
        (self.grammar)()
    }

    // compiled lazily, a broken query only disables highlighting
    pub fn query(&self) -> Option<&LoadedQuery> {
        self.query
            .get_or_init(|| {
                let query = Query::new(&self.grammar(), &(self.highlights)()).ok()?;
                let slots = query
                    .capture_names()
                    .iter()
                    .map(|name| Slot::from_capture(name))
                    .collect();
                Some(LoadedQuery { query, slots })
            })
            .as_ref()
    }
}

static LANGUAGES: [Language; 10] = [
    Language::new(
        "rust",
        &["rs"],
        &[],
        || tree_sitter_rust::LANGUAGE.into(),
        || tree_sitter_rust::HIGHLIGHTS_QUERY.to_string(),
        Some(CommentStyle::Line("//")),
    ),
    Language::new(
        "toml",
        &["toml"],
        &["Cargo.lock"],
        || tree_sitter_toml_ng::LANGUAGE.into(),
        || tree_sitter_toml_ng::HIGHLIGHTS_QUERY.to_string(),
        Some(CommentStyle::Line("#")),
    ),
    Language::new(
        "json",
        &["json"],
        &[],
        || tree_sitter_json::LANGUAGE.into(),
        || tree_sitter_json::HIGHLIGHTS_QUERY.to_string(),
        None,
    ),
    Language::new(
        "markdown",
        &["md", "markdown"],
        &[],
        || tree_sitter_md::LANGUAGE.into(),
        || tree_sitter_md::HIGHLIGHT_QUERY_BLOCK.to_string(),
        Some(CommentStyle::Block("<!--", "-->")),
    ),
    Language::new(
        "python",
        &["py", "pyi"],
        &[],
        || tree_sitter_python::LANGUAGE.into(),
        || tree_sitter_python::HIGHLIGHTS_QUERY.to_string(),
        Some(CommentStyle::Line("#")),
    ),
    Language::new(
        "javascript",
        &["js", "mjs", "cjs", "jsx"],
        &[],
        || tree_sitter_javascript::LANGUAGE.into(),
        || {
            format!(
                "{}\n{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY
            )
        },
        Some(CommentStyle::Line("//")),
    ),
    Language::new(
        "typescript",
        &["ts", "mts", "cts"],
        &[],
        || tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        || {
            format!(
                "{}\n{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_typescript::HIGHLIGHTS_QUERY
            )
        },
        Some(CommentStyle::Line("//")),
    ),
    Language::new(
        "tsx",
        &["tsx"],
        &[],
        || tree_sitter_typescript::LANGUAGE_TSX.into(),
        || {
            format!(
                "{}\n{}\n{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
                tree_sitter_typescript::HIGHLIGHTS_QUERY
            )
        },
        Some(CommentStyle::Line("//")),
    ),
    Language::new(
        "go",
        &["go"],
        &[],
        || tree_sitter_go::LANGUAGE.into(),
        || tree_sitter_go::HIGHLIGHTS_QUERY.to_string(),
        Some(CommentStyle::Line("//")),
    ),
    Language::new(
        "bash",
        &["sh", "bash", "zsh"],
        &[".bashrc", ".zshrc", ".profile", ".bash_profile"],
        || tree_sitter_bash::LANGUAGE.into(),
        || tree_sitter_bash::HIGHLIGHT_QUERY.to_string(),
        Some(CommentStyle::Line("#")),
    ),
];

pub fn language_for_path(path: &Path) -> Option<&'static Language> {
    let name = path.file_name()?.to_str()?;
    let ext = path.extension().and_then(|e| e.to_str());
    LANGUAGES.iter().find(|lang| {
        lang.file_names.contains(&name) || ext.is_some_and(|e| lang.extensions.contains(&e))
    })
}

#[cfg(test)]
pub fn language_by_name(name: &str) -> Option<&'static Language> {
    LANGUAGES.iter().find(|lang| lang.name == name)
}

// kinds of syntax nodes where brackets are plain text
pub fn is_literal_kind(kind: &str) -> bool {
    kind.contains("string") || kind.contains("comment") || kind.contains("char_literal")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_highlight_query_compiles() {
        for lang in &LANGUAGES {
            assert!(lang.query().is_some(), "query of {} failed", lang.name);
        }
    }

    #[test]
    fn language_from_path() {
        assert_eq!(language_for_path(Path::new("a/b.rs")).unwrap().name, "rust");
        assert_eq!(language_for_path(Path::new("x.tsx")).unwrap().name, "tsx");
        assert_eq!(language_for_path(Path::new(".zshrc")).unwrap().name, "bash");
        assert!(language_for_path(Path::new("notes.txt")).is_none());
    }

    #[test]
    fn capture_names_map_to_slots() {
        assert_eq!(display_name("rust"), "Rust");
        assert_eq!(display_name("javascript"), "JavaScript");
        assert_eq!(display_name("toml"), "TOML");
        assert_eq!(Slot::from_capture("keyword.control"), Some(Slot::Keyword));
        assert_eq!(Slot::from_capture("function.macro"), Some(Slot::Macro));
        assert_eq!(Slot::from_capture("text.title"), Some(Slot::Keyword));
        assert_eq!(
            Slot::from_capture("variable.parameter"),
            Some(Slot::Parameter)
        );
        assert_eq!(Slot::from_capture("variable.builtin"), Some(Slot::Variable));
        assert_eq!(Slot::from_capture("spell"), None);
    }
}
