use std::cmp::Ordering;

// case insensitive natural order: "file2" before "file10", digit runs compare by value
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut a_chars = a.chars().peekable();
    let mut b_chars = b.chars().peekable();
    loop {
        match (a_chars.peek().copied(), b_chars.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let xs = take_digits(&mut a_chars);
                let ys = take_digits(&mut b_chars);
                let (xt, yt) = (xs.trim_start_matches('0'), ys.trim_start_matches('0'));
                let order = xt.len().cmp(&yt.len()).then_with(|| xt.cmp(yt));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a_chars.next();
                b_chars.next();
            }
        }
    }
}

fn take_digits(chars: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut out = String::new();
    while let Some(c) = chars.peek().copied().filter(char::is_ascii_digit) {
        out.push(c);
        chars.next();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(names: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = names.iter().map(|s| s.to_string()).collect();
        v.sort_by(|a, b| natural_cmp(a, b));
        v
    }

    #[test]
    fn numbers_compare_by_value() {
        assert_eq!(sorted(&["f10", "f2", "f1"]), ["f1", "f2", "f10"]);
        assert_eq!(sorted(&["a01", "a1", "a2"]), ["a01", "a1", "a2"]);
    }

    #[test]
    fn case_is_ignored_first() {
        assert_eq!(sorted(&["b", "A", "a", "B"]), ["A", "a", "B", "b"]);
        assert_eq!(
            sorted(&["Zed", "apple", "Mango"]),
            ["apple", "Mango", "Zed"]
        );
    }

    #[test]
    fn prefix_goes_first() {
        assert_eq!(sorted(&["ab", "a", "a1"]), ["a", "a1", "ab"]);
    }
}
