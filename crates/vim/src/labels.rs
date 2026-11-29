// jump label names: single keys while they suffice, two keys beyond that
const KEYS: &str = "asdfghjklqwertyuiopzxcvbnm";

pub fn assign(n: usize) -> Vec<String> {
    let keys: Vec<char> = KEYS.chars().collect();
    if n <= keys.len() {
        return keys.iter().take(n).map(|c| c.to_string()).collect();
    }
    let mut out = Vec::with_capacity(n);
    'outer: for a in &keys {
        for b in &keys {
            out.push(format!("{a}{b}"));
            if out.len() == n {
                break 'outer;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_prefix_free() {
        for n in [3, 26, 27, 100] {
            let names = assign(n);
            assert_eq!(names.len(), n);
            let mut sorted = names.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(sorted.len(), n);
            for a in &names {
                for b in &names {
                    assert!(a == b || !b.starts_with(a.as_str()));
                }
            }
        }
    }
}
