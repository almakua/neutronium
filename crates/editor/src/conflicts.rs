// merge conflict regions, line indexes are 0 based
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub start: usize,
    pub mid: usize,
    pub end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accept {
    Ours,
    Theirs,
    Both,
}

// finds `<<<<<<<` ... `=======` ... `>>>>>>>` blocks, incomplete ones are ignored
pub fn find<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<Conflict> {
    let mut out = Vec::new();
    let mut start = None;
    let mut mid = None;
    for (ix, line) in lines.enumerate() {
        if line.starts_with("<<<<<<<") {
            start = Some(ix);
            mid = None;
        } else if line.starts_with("=======") && start.is_some() {
            mid = Some(ix);
        } else if line.starts_with(">>>>>>>")
            && let (Some(s), Some(m)) = (start, mid)
        {
            out.push(Conflict {
                start: s,
                mid: m,
                end: ix,
            });
            start = None;
            mid = None;
        }
    }
    out
}

// the lines that replace the whole block for a choice
pub fn resolve<'a>(lines: &[&'a str], conflict: Conflict, accept: Accept) -> Vec<&'a str> {
    let ours = &lines[conflict.start + 1..conflict.mid];
    let theirs = &lines[conflict.mid + 1..conflict.end];
    match accept {
        Accept::Ours => ours.to_vec(),
        Accept::Theirs => theirs.to_vec(),
        Accept::Both => ours.iter().chain(theirs).copied().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str =
        "a\n<<<<<<< HEAD\nours1\nours2\n=======\ntheirs\n>>>>>>> topic\nz\n<<<<<<< x\nopen\n";

    #[test]
    fn finds_complete_blocks_only() {
        let conflicts = find(TEXT.lines());
        assert_eq!(
            conflicts,
            vec![Conflict {
                start: 1,
                mid: 4,
                end: 6
            }]
        );
    }

    #[test]
    fn resolves_each_choice() {
        let lines: Vec<&str> = TEXT.lines().collect();
        let c = find(TEXT.lines())[0];
        assert_eq!(resolve(&lines, c, Accept::Ours), ["ours1", "ours2"]);
        assert_eq!(resolve(&lines, c, Accept::Theirs), ["theirs"]);
        assert_eq!(
            resolve(&lines, c, Accept::Both),
            ["ours1", "ours2", "theirs"]
        );
    }
}
