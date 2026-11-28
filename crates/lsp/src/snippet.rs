#![allow(clippy::single_range_in_vec_init)]

use std::ops::Range;

// one tab stop: every range that shares its index (mirrors)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub index: usize,
    pub ranges: Vec<Range<usize>>,
}

// expanded snippet: plain text plus tab stops in visiting order, `$0` last
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snippet {
    pub text: String,
    pub stops: Vec<Stop>,
}

pub fn parse(source: &str) -> Snippet {
    let chars: Vec<char> = source.chars().collect();
    let mut text = String::new();
    let mut count = 0usize;
    let mut found: Vec<(usize, Range<usize>)> = Vec::new();
    parse_into(&chars, &mut 0, &mut text, &mut count, &mut found, false);

    let mut stops: Vec<Stop> = Vec::new();
    for (index, range) in found {
        match stops.iter_mut().find(|s| s.index == index) {
            Some(stop) => stop.ranges.push(range),
            None => stops.push(Stop {
                index,
                ranges: vec![range],
            }),
        }
    }
    // $0 is the final position, 1.. in order
    stops.sort_by_key(|s| if s.index == 0 { usize::MAX } else { s.index });
    if stops.last().is_none_or(|s| s.index != 0) && !stops.is_empty() {
        stops.push(Stop {
            index: 0,
            ranges: vec![count..count],
        });
    }
    Snippet { text, stops }
}

fn parse_into(
    chars: &[char],
    at: &mut usize,
    out: &mut String,
    count: &mut usize,
    found: &mut Vec<(usize, Range<usize>)>,
    nested: bool,
) {
    while *at < chars.len() {
        let c = chars[*at];
        match c {
            '}' if nested => return,
            '\\' if *at + 1 < chars.len()
                && matches!(chars[*at + 1], '$' | '}' | '\\' | ',' | '|') =>
            {
                out.push(chars[*at + 1]);
                *count += 1;
                *at += 2;
            }
            '$' => {
                *at += 1;
                dollar(chars, at, out, count, found);
            }
            c => {
                out.push(c);
                *count += 1;
                *at += 1;
            }
        }
    }
}

fn read_number(chars: &[char], at: &mut usize) -> Option<usize> {
    let start = *at;
    while *at < chars.len() && chars[*at].is_ascii_digit() {
        *at += 1;
    }
    (*at > start).then(|| {
        chars[start..*at]
            .iter()
            .collect::<String>()
            .parse()
            .unwrap_or(0)
    })
}

fn read_name(chars: &[char], at: &mut usize) -> String {
    let start = *at;
    while *at < chars.len() && (chars[*at].is_ascii_alphanumeric() || chars[*at] == '_') {
        *at += 1;
    }
    chars[start..*at].iter().collect()
}

fn dollar(
    chars: &[char],
    at: &mut usize,
    out: &mut String,
    count: &mut usize,
    found: &mut Vec<(usize, Range<usize>)>,
) {
    let Some(&next) = chars.get(*at) else {
        out.push('$');
        *count += 1;
        return;
    };
    if next.is_ascii_digit() {
        let index = read_number(chars, at).unwrap_or(0);
        found.push((index, *count..*count));
    } else if next == '{' {
        *at += 1;
        let start = *at;
        if let Some(index) = read_number(chars, at) {
            match chars.get(*at) {
                Some('}') => {
                    *at += 1;
                    found.push((index, *count..*count));
                }
                Some(':') => {
                    *at += 1;
                    let from = *count;
                    parse_into(chars, at, out, count, found, true);
                    *at += 1;
                    found.push((index, from..*count));
                }
                Some('|') => {
                    *at += 1;
                    // choices: the first one is inserted
                    let mut first = true;
                    let from = *count;
                    while *at < chars.len() && chars[*at] != '|' {
                        if chars[*at] == ',' {
                            first = false;
                        } else if first {
                            let c = if chars[*at] == '\\' && *at + 1 < chars.len() {
                                *at += 1;
                                chars[*at]
                            } else {
                                chars[*at]
                            };
                            out.push(c);
                            *count += 1;
                        }
                        *at += 1;
                    }
                    // skip "|}"
                    *at = (*at + 2).min(chars.len());
                    found.push((index, from..*count));
                }
                _ => {}
            }
        } else {
            // a variable: its default is inserted, or nothing
            let _ = read_name(chars, at);
            if chars.get(*at) == Some(&':') {
                *at += 1;
                parse_into(chars, at, out, count, &mut Vec::new(), true);
            }
            *at += 1;
        }
        let _ = start;
    } else if next.is_ascii_alphabetic() || next == '_' {
        // `$name` variable without a default
        let _ = read_name(chars, at);
    } else {
        out.push('$');
        *count += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_has_no_stops() {
        let s = parse("hello");
        assert_eq!(s.text, "hello");
        assert!(s.stops.is_empty());
    }

    #[test]
    fn numbered_stops_and_implicit_end() {
        let s = parse("foo($1, $2)");
        assert_eq!(s.text, "foo(, )");
        assert_eq!(s.stops.len(), 3);
        assert_eq!(s.stops[0].ranges, [4..4]);
        assert_eq!(s.stops[1].ranges, [6..6]);
        assert_eq!(
            s.stops[2],
            Stop {
                index: 0,
                ranges: vec![7..7]
            }
        );
    }

    #[test]
    fn placeholders_with_defaults_and_final_stop() {
        let s = parse("fn ${1:name}(${2:args}) {\n\t$0\n}");
        assert_eq!(s.text, "fn name(args) {\n\t\n}");
        assert_eq!(s.stops[0].ranges, [3..7]);
        assert_eq!(s.stops[1].ranges, [8..12]);
        assert_eq!(s.stops[2].index, 0);
        assert_eq!(s.stops[2].ranges, [17..17]);
    }

    #[test]
    fn mirrors_share_a_stop() {
        let s = parse("${1:x} + $1");
        assert_eq!(s.text, "x + ");
        assert_eq!(s.stops[0].ranges, [0..1, 4..4]);
    }

    #[test]
    fn nested_placeholder_is_flattened() {
        let s = parse("${1:a ${2:b}} c");
        assert_eq!(s.text, "a b c");
        assert_eq!(s.stops[0].ranges, [0..3]);
        assert_eq!(s.stops[1].ranges, [2..3]);
    }

    #[test]
    fn choices_variables_and_escapes() {
        let s = parse("${1|one,two|} \\$x ${TM_FILENAME:file} $TM_SELECTED_TEXT end");
        assert_eq!(s.text, "one $x file  end");
        let s = parse("a\\}b $");
        assert_eq!(s.text, "a}b $");
    }
}
