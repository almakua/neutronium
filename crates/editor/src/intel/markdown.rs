use std::path::PathBuf;

use gpui::{
    AnyElement, FontStyle, FontWeight, HighlightStyle, InteractiveText, IntoElement, ParentElement,
    SharedString, Styled, StyledText, UnderlineStyle, div, px,
};
use theme::Theme;

#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Text(String),
    Code(String),
    Bold(Vec<Inline>),
    Italic(Vec<Inline>),
    Link { text: String, url: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(u8, Vec<Inline>),
    Para(Vec<Inline>),
    Item(Vec<Inline>),
    Code { lang: String, text: String },
    Rule,
}

pub fn parse(source: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut para: Vec<String> = Vec::new();
    let mut lines = source.lines().peekable();
    let flush = |para: &mut Vec<String>, blocks: &mut Vec<Block>| {
        if !para.is_empty() {
            blocks.push(Block::Para(inline(&para.join(" "))));
            para.clear();
        }
    };
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed
            .strip_prefix("```")
            .or_else(|| trimmed.strip_prefix("~~~"))
        {
            flush(&mut para, &mut blocks);
            let lang = rest
                .trim()
                .split([',', ' ', '{'])
                .next()
                .unwrap_or("")
                .to_string();
            let mut text = Vec::new();
            for next in lines.by_ref() {
                if next.trim_start().starts_with("```") || next.trim_start().starts_with("~~~") {
                    break;
                }
                text.push(next);
            }
            blocks.push(Block::Code {
                lang,
                text: text.join("\n"),
            });
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut para, &mut blocks);
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            flush(&mut para, &mut blocks);
            blocks.push(Block::Heading(
                hashes as u8,
                inline(trimmed[hashes..].trim()),
            ));
            continue;
        }
        let rule = trimmed.len() >= 3
            && (trimmed.chars().all(|c| c == '-')
                || trimmed.chars().all(|c| c == '*')
                || trimmed.chars().all(|c| c == '_'));
        if rule {
            flush(&mut para, &mut blocks);
            blocks.push(Block::Rule);
            continue;
        }
        let item = ["- ", "* ", "+ "]
            .iter()
            .find_map(|m| trimmed.strip_prefix(m))
            .or_else(|| {
                let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
                (digits > 0)
                    .then(|| trimmed[digits..].strip_prefix(". "))
                    .flatten()
            });
        if let Some(rest) = item {
            flush(&mut para, &mut blocks);
            blocks.push(Block::Item(inline(rest)));
            continue;
        }
        para.push(trimmed.trim_start_matches("> ").trim_end().to_string());
    }
    flush(&mut para, &mut blocks);
    blocks
}

fn boundary(chars: &[char], at: usize) -> bool {
    at == 0 || at >= chars.len() || !chars[at].is_alphanumeric()
}

pub fn inline(text: &str) -> Vec<Inline> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut i = 0;
    let flush = |buf: &mut String, out: &mut Vec<Inline>| {
        if !buf.is_empty() {
            out.push(Inline::Text(std::mem::take(buf)));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' if i + 1 < chars.len() && chars[i + 1].is_ascii_punctuation() => {
                buf.push(chars[i + 1]);
                i += 2;
            }
            '`' => {
                let ticks = chars[i..].iter().take_while(|c| **c == '`').count();
                let fence: String = "`".repeat(ticks);
                let rest: String = chars[i + ticks..].iter().collect();
                if let Some(end) = rest.find(&fence) {
                    flush(&mut buf, &mut out);
                    out.push(Inline::Code(rest[..end].trim().to_string()));
                    i += ticks + rest[..end].chars().count() + ticks;
                } else {
                    buf.push(c);
                    i += 1;
                }
            }
            '*' | '_' => {
                let double = chars.get(i + 1) == Some(&c);
                let marker = if double { 2 } else { 1 };
                // underscores inside words (snake_case) are not emphasis
                let ok = c == '*' || (i == 0 || !chars[i - 1].is_alphanumeric());
                let rest: String = chars[i + marker..].iter().collect();
                let fence: String = std::iter::repeat_n(c, marker).collect();
                let end = rest.find(&fence).filter(|e| *e > 0);
                match end {
                    Some(end)
                        if ok
                            && !rest.starts_with(' ')
                            && boundary(
                                &chars,
                                i + marker + rest[..end].chars().count() + marker,
                            ) =>
                    {
                        flush(&mut buf, &mut out);
                        let inner = inline(&rest[..end]);
                        out.push(if double {
                            Inline::Bold(inner)
                        } else {
                            Inline::Italic(inner)
                        });
                        i += marker + rest[..end].chars().count() + marker;
                    }
                    _ => {
                        buf.push(c);
                        i += 1;
                    }
                }
            }
            '[' => {
                let rest: String = chars[i + 1..].iter().collect();
                let link = rest.find("](").and_then(|close| {
                    let after = &rest[close + 2..];
                    after.find(')').map(|end| (close, end))
                });
                match link {
                    Some((close, end)) => {
                        flush(&mut buf, &mut out);
                        let label = rest[..close].to_string();
                        let url = rest[close + 2..close + 2 + end]
                            .split(' ')
                            .next()
                            .unwrap_or("")
                            .to_string();
                        out.push(Inline::Link {
                            text: label.clone(),
                            url,
                        });
                        i += 1
                            + label.chars().count()
                            + 2
                            + rest[close + 2..close + 2 + end].chars().count()
                            + 1;
                    }
                    None => {
                        buf.push(c);
                        i += 1;
                    }
                }
            }
            c => {
                buf.push(c);
                i += 1;
            }
        }
    }
    flush(&mut buf, &mut out);
    out
}

// plain text, highlight runs and link targets of inline content
struct Laid {
    text: String,
    runs: Vec<(std::ops::Range<usize>, HighlightStyle)>,
    links: Vec<(std::ops::Range<usize>, String)>,
}

fn lay(inlines: &[Inline], theme: &Theme, base: HighlightStyle, laid: &mut Laid) {
    for part in inlines {
        let start = laid.text.len();
        match part {
            Inline::Text(t) => laid.text.push_str(t),
            Inline::Code(t) => {
                laid.text.push_str(t);
                laid.runs.push((
                    start..laid.text.len(),
                    HighlightStyle {
                        color: Some(theme.syntax.string),
                        background_color: Some(theme.hover),
                        ..base
                    },
                ));
            }
            Inline::Bold(inner) => {
                let style = HighlightStyle {
                    font_weight: Some(FontWeight::BOLD),
                    ..base
                };
                lay(inner, theme, style, laid);
            }
            Inline::Italic(inner) => {
                let style = HighlightStyle {
                    font_style: Some(FontStyle::Italic),
                    ..base
                };
                lay(inner, theme, style, laid);
            }
            Inline::Link { text, url } => {
                laid.text.push_str(text);
                let range = start..laid.text.len();
                laid.runs.push((
                    range.clone(),
                    HighlightStyle {
                        color: Some(theme.accent),
                        underline: Some(UnderlineStyle {
                            thickness: px(1.),
                            color: Some(theme.accent),
                            wavy: false,
                        }),
                        ..base
                    },
                ));
                laid.links.push((range, url.clone()));
            }
        }
        if matches!(part, Inline::Text(_)) && base != HighlightStyle::default() {
            laid.runs.push((start..laid.text.len(), base));
        }
    }
}

fn prose(id: usize, inlines: &[Inline], theme: &Theme, base: HighlightStyle) -> AnyElement {
    let mut laid = Laid {
        text: String::new(),
        runs: Vec::new(),
        links: Vec::new(),
    };
    lay(inlines, theme, base, &mut laid);
    laid.runs.sort_by_key(|(r, _)| r.start);
    let styled = StyledText::new(SharedString::from(laid.text)).with_highlights(laid.runs);
    if laid.links.is_empty() {
        return styled.into_any_element();
    }
    let (ranges, urls): (Vec<_>, Vec<_>) = laid.links.into_iter().unzip();
    InteractiveText::new(("md-text", id), styled)
        .on_click(ranges, move |ix, _, cx| {
            let url = &urls[ix];
            if url.starts_with("http://")
                || url.starts_with("https://")
                || url.starts_with("mailto:")
            {
                cx.open_url(url);
            }
        })
        .into_any_element()
}

fn ext_for(lang: &str, fallback: &str) -> String {
    match lang.to_ascii_lowercase().as_str() {
        "" | "no_run" | "ignore" | "should_panic" | "edition2021" | "edition2018"
        | "edition2024" => fallback.to_string(),
        "rust" | "rs" => "rs".into(),
        "python" | "py" => "py".into(),
        "typescript" | "ts" | "tsx" => "ts".into(),
        "javascript" | "js" | "jsx" => "js".into(),
        "go" => "go".into(),
        "sh" | "bash" | "shell" | "zsh" => "sh".into(),
        "toml" => "toml".into(),
        "json" | "jsonc" => "json".into(),
        "markdown" | "md" => "md".into(),
        other => other.to_string(),
    }
}

// the blocks as elements, code highlighted with the language of the file unless labeled
pub(crate) fn render(
    blocks: &[Block],
    theme: &Theme,
    code_font: SharedString,
    default_ext: &str,
) -> AnyElement {
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .text_size(px(13.))
        .font_family(".SystemUIFont");
    for (ix, block) in blocks.iter().enumerate() {
        let el = match block {
            Block::Para(inlines) => div()
                .child(prose(ix, inlines, theme, HighlightStyle::default()))
                .into_any_element(),
            Block::Heading(level, inlines) => {
                let style = HighlightStyle {
                    font_weight: Some(FontWeight::BOLD),
                    ..Default::default()
                };
                div()
                    .text_size(px(if *level <= 2 { 15. } else { 13.5 }))
                    .child(prose(ix, inlines, theme, style))
                    .into_any_element()
            }
            Block::Item(inlines) => div()
                .flex()
                .gap(px(6.))
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.muted_fg)
                        .child("\u{2022}"),
                )
                .child(div().flex_1().min_w_0().child(prose(
                    ix,
                    inlines,
                    theme,
                    HighlightStyle::default(),
                )))
                .into_any_element(),
            Block::Rule => div()
                .h(px(1.))
                .w_full()
                .bg(theme.popover_border)
                .into_any_element(),
            Block::Code { lang, text } => {
                let ext = ext_for(lang, default_ext);
                let path = PathBuf::from(format!("snippet.{ext}"));
                let colors = crate::highlight_lines(&path, text, &theme.syntax);
                let mut lines = div()
                    .font_family(code_font.clone())
                    .text_size(px(12.5))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(4.))
                    .bg(theme.hover)
                    .flex()
                    .flex_col();
                for (n, line) in git::split_lines(text).into_iter().enumerate() {
                    let runs: Vec<(std::ops::Range<usize>, HighlightStyle)> = colors
                        .get(n)
                        .map(|c| {
                            let mut v: Vec<_> = c
                                .iter()
                                .map(|(r, color)| {
                                    (
                                        r.clone(),
                                        HighlightStyle {
                                            color: Some(*color),
                                            ..Default::default()
                                        },
                                    )
                                })
                                .collect();
                            v.sort_by_key(|(r, _)| r.start);
                            v
                        })
                        .unwrap_or_default();
                    let shown: String = if line.is_empty() {
                        " ".into()
                    } else {
                        line.to_string()
                    };
                    lines = lines.child(
                        div()
                            .whitespace_nowrap()
                            .child(StyledText::new(shown).with_highlights(runs)),
                    );
                }
                lines.into_any_element()
            }
        };
        col = col.child(el);
    }
    col.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_headings_lists_and_code() {
        let md = "# Title\n\nsome *text*\nmore\n\n- one\n- two\n\n```rust\nfn x() {}\n```\n---";
        let blocks = parse(md);
        assert!(matches!(&blocks[0], Block::Heading(1, _)));
        assert_eq!(
            blocks[1],
            Block::Para(vec![
                Inline::Text("some ".into()),
                Inline::Italic(vec![Inline::Text("text".into())]),
                Inline::Text(" more".into())
            ])
        );
        assert!(matches!(&blocks[2], Block::Item(_)));
        assert!(matches!(&blocks[3], Block::Item(_)));
        assert_eq!(
            blocks[4],
            Block::Code {
                lang: "rust".into(),
                text: "fn x() {}".into()
            }
        );
        assert_eq!(blocks[5], Block::Rule);
    }

    #[test]
    fn inline_code_bold_and_links() {
        let parts = inline("use `Vec<T>` and **bold** [docs](https://x.y/z) end");
        assert_eq!(parts[1], Inline::Code("Vec<T>".into()));
        assert_eq!(parts[3], Inline::Bold(vec![Inline::Text("bold".into())]));
        assert_eq!(
            parts[5],
            Inline::Link {
                text: "docs".into(),
                url: "https://x.y/z".into()
            }
        );
        assert_eq!(parts[6], Inline::Text(" end".into()));
    }

    #[test]
    fn snake_case_is_not_emphasis_and_escapes_work() {
        assert_eq!(inline("a_b_c"), vec![Inline::Text("a_b_c".into())]);
        assert_eq!(inline("2 * 3 * 4"), vec![Inline::Text("2 * 3 * 4".into())]);
        assert_eq!(inline("\\*lit\\*"), vec![Inline::Text("*lit*".into())]);
    }

    #[test]
    fn unterminated_fence_takes_the_rest() {
        let blocks = parse("```\nline1\nline2");
        assert_eq!(
            blocks,
            vec![Block::Code {
                lang: String::new(),
                text: "line1\nline2".into()
            }]
        );
    }
}
