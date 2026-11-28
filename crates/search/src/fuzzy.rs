use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{CaseMatching, Normalization, Pattern},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ranked {
    pub index: usize,
    pub score: u32,
    // char indices of the matched characters in the item
    pub hits: Vec<u32>,
}

pub(crate) fn pattern(query: &str) -> Pattern {
    Pattern::parse(query, CaseMatching::Smart, Normalization::Smart)
}

pub(crate) fn indices(pattern: &Pattern, matcher: &mut Matcher, text: &str) -> Vec<u32> {
    let mut buf = Vec::new();
    let mut hits = Vec::new();
    pattern.indices(Utf32Str::new(text, &mut buf), matcher, &mut hits);
    hits.sort_unstable();
    hits.dedup();
    hits
}

// fuzzy ranks short strings (commands, branches), `boost` adds to the score of an index
pub fn rank_strings(
    items: &[String],
    query: &str,
    boost: &dyn Fn(usize) -> u32,
    limit: usize,
) -> Vec<Ranked> {
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut scored: Vec<Ranked> = Vec::new();
    if query.trim().is_empty() {
        scored.extend(items.iter().enumerate().map(|(index, _)| Ranked {
            index,
            score: boost(index),
            hits: Vec::new(),
        }));
    } else {
        let pattern = pattern(query);
        let mut buf = Vec::new();
        for (index, item) in items.iter().enumerate() {
            if let Some(score) = pattern.score(Utf32Str::new(item, &mut buf), &mut matcher) {
                scored.push(Ranked {
                    index,
                    score: score + boost(index),
                    hits: Vec::new(),
                });
            }
        }
    }
    scored.sort_by(|a, b| b.score.cmp(&a.score).then(a.index.cmp(&b.index)));
    scored.truncate(limit);
    if !query.trim().is_empty() {
        let pattern = pattern(query);
        for r in &mut scored {
            r.hits = indices(&pattern, &mut matcher, &items[r.index]);
        }
    }
    scored
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<String> {
        ["Open File", "Open Folder", "Toggle Sidebar", "Split Right"]
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    #[test]
    fn matches_fuzzily_and_reports_hits() {
        let ranked = rank_strings(&items(), "tgsb", &|_| 0, 10);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].index, 2);
        assert_eq!(ranked[0].hits.len(), 4);
    }

    #[test]
    fn empty_query_orders_by_boost() {
        let ranked = rank_strings(&items(), "", &|i| if i == 3 { 100 } else { 0 }, 10);
        assert_eq!(ranked[0].index, 3);
        assert_eq!(ranked[1].index, 0);
        assert_eq!(ranked.len(), 4);
    }

    #[test]
    fn boost_breaks_ties_between_matches() {
        let plain = rank_strings(&items(), "open", &|_| 0, 10);
        assert_eq!(plain[0].index, 0);
        let boosted = rank_strings(&items(), "open", &|i| if i == 1 { 50 } else { 0 }, 10);
        assert_eq!(boosted[0].index, 1);
    }

    #[test]
    fn limit_applies() {
        assert_eq!(rank_strings(&items(), "", &|_| 0, 2).len(), 2);
    }
}
