use crate::{
    key::{Code, Key},
    motion::Motion,
    object::{self, Object},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Delete,
    Change,
    Yank,
    Indent,
    Outdent,
    Format,
    Lower,
    Upper,
    Toggle,
    // add a surround with this char
    Surround(char),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Motion(Motion),
    Object(Object, bool),
    Lines,
    // visual mode: the selection itself
    Selection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InsertAt {
    // i a I A o O gi gI
    Here,
    After,
    LineStart,
    LineEnd,
    Below,
    Above,
    LastInsert,
    Column0,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pos {
    Center,
    Top,
    Bottom,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Insert(InsertAt),
    Replace,
    Visual(crate::engine::VKind),
    // x and X
    DeleteChar { back: bool },
    // s and S
    Subst { line: bool },
    ReplaceChar(char),
    Paste { before: bool, cursor_after: bool },
    Join { spaces: bool },
    Undo,
    Redo,
    Dot,
    Record(char),
    Macro(char),
    MacroLast,
    // D C Y
    ToEnd(Op),
    ToggleCase,
    Incr(isize),
    SetMark(char),
    ScrollTo { pos: Pos, first_non_blank: bool },
    ScrollLines(isize),
    ScrollHalf(isize),
    ScrollPage(isize),
    Reselect,
    Colon,
    RepeatSubst,
    Definition,
    Declaration,
    Hover,
    JumpBack,
    JumpForward,
    Window(char),
    SaveClose,
    CloseNoSave,
    SurroundDelete(char),
    SurroundChange(char, char),
    // visual only
    Swap { corner: bool },
    BlockInsert { append: bool },
    VisualObject(Object, bool),
    VisualSurround(char),
    Exit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CmdKind {
    Motion(Motion),
    Op(Op, Target),
    Act(Act),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cmd {
    pub reg: Option<char>,
    pub count: Option<usize>,
    pub kind: CmdKind,
    // the keys `.` replays: register and body, counts left out
    pub dot_keys: Vec<Key>,
    pub change: bool,
    // `/` and `?` need a pattern from the command line before the command can run
    pub needs_pattern: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    Incomplete,
    Invalid,
    Done(Cmd),
}

pub struct ParseCtx<'a> {
    // starts of the visible matches of two typed chars
    pub label_matches: &'a dyn Fn(char, char) -> Vec<usize>,
}

enum Fail {
    Incomplete,
    Invalid,
}

type R<T> = Result<T, Fail>;

struct P<'a> {
    keys: &'a [Key],
    i: usize,
    count_idx: Vec<usize>,
}

impl P<'_> {
    fn next(&mut self) -> R<Key> {
        let k = *self.keys.get(self.i).ok_or(Fail::Incomplete)?;
        self.i += 1;
        Ok(k)
    }

    fn char(&mut self) -> R<char> {
        let k = self.next()?;
        match k.code {
            Code::Char(c) if !k.ctrl => Ok(c),
            Code::Enter => Ok('\n'),
            _ => Err(Fail::Invalid),
        }
    }

    // digits at the cursor, a leading zero is not part of a count
    fn count(&mut self) -> Option<usize> {
        let mut n: Option<usize> = None;
        while let Some(k) = self.keys.get(self.i) {
            match k.char() {
                Some(c @ '0'..='9') if c != '0' || n.is_some() => {
                    n = Some(
                        n.unwrap_or(0)
                            .saturating_mul(10)
                            .saturating_add(c as usize - '0' as usize),
                    );
                    self.count_idx.push(self.i);
                    self.i += 1;
                }
                _ => break,
            }
        }
        n
    }
}

fn mul(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    match (a, b) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(1).saturating_mul(b.unwrap_or(1))),
    }
}

pub fn parse(keys: &[Key], visual: bool, ctx: &ParseCtx) -> Parsed {
    let mut p = P {
        keys,
        i: 0,
        count_idx: Vec::new(),
    };
    let mut reg = None;
    let mut count = None;
    let mut reg_keys = Vec::new();
    loop {
        if let Some(n) = p.count() {
            count = mul(count, Some(n));
            continue;
        }
        match p.keys.get(p.i).and_then(Key::char) {
            Some('"') => {
                let Some(next) = p.keys.get(p.i + 1) else {
                    return Parsed::Incomplete;
                };
                match next.char() {
                    Some(c) if crate::register::Registers::is_valid(c) => {
                        reg = Some(c);
                        reg_keys = vec![p.keys[p.i], *next];
                        p.i += 2;
                    }
                    _ => return Parsed::Invalid,
                }
            }
            _ => break,
        }
    }
    let body_start = p.i;
    match body(&mut p, visual, ctx) {
        Ok((kind, inner_count, needs_pattern)) => {
            let change = is_change(&kind);
            let dot_keys = reg_keys
                .into_iter()
                .chain(
                    keys.iter()
                        .enumerate()
                        .skip(body_start)
                        .filter(|(i, _)| !p.count_idx.contains(i))
                        .map(|(_, k)| *k),
                )
                .collect();
            Parsed::Done(Cmd {
                reg,
                count: mul(count, inner_count),
                kind,
                dot_keys,
                change,
                needs_pattern,
            })
        }
        Err(Fail::Incomplete) => Parsed::Incomplete,
        Err(Fail::Invalid) => Parsed::Invalid,
    }
}

fn is_change(kind: &CmdKind) -> bool {
    match kind {
        CmdKind::Motion(_) => false,
        CmdKind::Op(Op::Yank, _) => false,
        CmdKind::Op(..) => true,
        CmdKind::Act(a) => {
            matches!(
                a,
                Act::Insert(_)
                    | Act::Replace
                    | Act::DeleteChar { .. }
                    | Act::Subst { .. }
                    | Act::ReplaceChar(_)
                    | Act::Paste { .. }
                    | Act::Join { .. }
                    | Act::ToggleCase
                    | Act::Incr(_)
                    | Act::RepeatSubst
                    | Act::SurroundDelete(_)
                    | Act::SurroundChange(..)
                    | Act::VisualSurround(_)
            ) || matches!(a, Act::ToEnd(op) if *op != Op::Yank)
        }
    }
}

type Body = (CmdKind, Option<usize>, bool);

fn done(kind: CmdKind) -> R<Body> {
    Ok((kind, None, false))
}

fn act(a: Act) -> R<Body> {
    done(CmdKind::Act(a))
}

fn op_of(c: char) -> Option<Op> {
    Some(match c {
        'd' => Op::Delete,
        'c' => Op::Change,
        'y' => Op::Yank,
        '>' => Op::Indent,
        '<' => Op::Outdent,
        '=' => Op::Format,
        _ => return None,
    })
}

fn body(p: &mut P, visual: bool, ctx: &ParseCtx) -> R<Body> {
    let k = p.next()?;
    if k.ctrl
        && let Code::Char(c) = k.code
    {
        if c == 'w' {
            return act(Act::Window(p.char()?));
        }
        return match ctrl_cmd(c) {
            Err(Fail::Invalid) => Ok(motion_body(motion(k, p, ctx)?)),
            other => other,
        };
    }
    match k.code {
        Code::Char(c) => char_cmd(c, k, p, visual, ctx),
        Code::Esc => act(Act::Exit),
        Code::Enter
        | Code::Backspace
        | Code::Up
        | Code::Down
        | Code::Left
        | Code::Right
        | Code::Home
        | Code::End => Ok(motion_body(motion(k, p, ctx)?)),
        Code::Tab => act(Act::JumpForward),
        Code::PageUp => act(Act::ScrollPage(-1)),
        Code::PageDown => act(Act::ScrollPage(1)),
        Code::Delete => act(Act::DeleteChar { back: false }),
    }
}

fn motion_body((m, search): (Motion, bool)) -> Body {
    (CmdKind::Motion(m), None, search)
}

fn ctrl_cmd(c: char) -> R<Body> {
    match c {
        'r' => act(Act::Redo),
        'o' => act(Act::JumpBack),
        'i' => act(Act::JumpForward),
        'd' => act(Act::ScrollHalf(1)),
        'u' => act(Act::ScrollHalf(-1)),
        'e' => act(Act::ScrollLines(1)),
        'y' => act(Act::ScrollLines(-1)),
        'f' => act(Act::ScrollPage(1)),
        'b' => act(Act::ScrollPage(-1)),
        'v' => act(Act::Visual(crate::engine::VKind::Block)),
        'a' => act(Act::Incr(1)),
        'x' => act(Act::Incr(-1)),
        'c' | '[' => act(Act::Exit),
        _ => Err(Fail::Invalid),
    }
}

fn char_cmd(c: char, k: Key, p: &mut P, visual: bool, ctx: &ParseCtx) -> R<Body> {
    if visual {
        if let Some(r) = visual_cmd(c, p)? {
            return Ok(r);
        }
    } else if let Some(op) = op_of(c) {
        return operator(op, c, p, ctx);
    }
    match c {
        'i' | 'a' if visual => {
            let obj = object::from_key(p.char()?).ok_or(Fail::Invalid)?;
            act(Act::VisualObject(obj, c == 'a'))
        }
        'i' => act(Act::Insert(InsertAt::Here)),
        'a' => act(Act::Insert(InsertAt::After)),
        'I' => act(Act::Insert(InsertAt::LineStart)),
        'A' => act(Act::Insert(InsertAt::LineEnd)),
        'o' => act(Act::Insert(InsertAt::Below)),
        'O' => act(Act::Insert(InsertAt::Above)),
        'R' => act(Act::Replace),
        'v' => act(Act::Visual(crate::engine::VKind::Char)),
        'V' => act(Act::Visual(crate::engine::VKind::Line)),
        'x' => act(Act::DeleteChar { back: false }),
        'X' => act(Act::DeleteChar { back: true }),
        's' => act(Act::Subst { line: false }),
        'S' => act(Act::Subst { line: true }),
        'r' => act(Act::ReplaceChar(p.char()?)),
        'p' => act(Act::Paste {
            before: false,
            cursor_after: false,
        }),
        'P' => act(Act::Paste {
            before: true,
            cursor_after: false,
        }),
        'J' => act(Act::Join { spaces: true }),
        'u' => act(Act::Undo),
        '.' => act(Act::Dot),
        'D' => act(Act::ToEnd(Op::Delete)),
        'C' => act(Act::ToEnd(Op::Change)),
        'Y' => act(Act::ToEnd(Op::Yank)),
        '~' => act(Act::ToggleCase),
        'm' => act(Act::SetMark(p.char()?)),
        '@' => {
            let r = p.char()?;
            match r {
                '@' => act(Act::MacroLast),
                ':' => act(Act::Macro(':')),
                r if r.is_ascii_alphanumeric() || r == '"' => act(Act::Macro(r)),
                _ => Err(Fail::Invalid),
            }
        }
        'q' => {
            let r = p.char()?;
            if r.is_ascii_alphanumeric() || r == '"' {
                act(Act::Record(r))
            } else {
                Err(Fail::Invalid)
            }
        }
        ':' => act(Act::Colon),
        '&' => act(Act::RepeatSubst),
        'K' => act(Act::Hover),
        'Z' => match p.char()? {
            'Z' => act(Act::SaveClose),
            'Q' => act(Act::CloseNoSave),
            _ => Err(Fail::Invalid),
        },
        'z' => {
            let k = p.next()?;
            match (k.code, k.char()) {
                (Code::Enter, _) => act(Act::ScrollTo {
                    pos: Pos::Top,
                    first_non_blank: true,
                }),
                (_, Some('t')) => act(Act::ScrollTo {
                    pos: Pos::Top,
                    first_non_blank: false,
                }),
                (_, Some('.')) => act(Act::ScrollTo {
                    pos: Pos::Center,
                    first_non_blank: true,
                }),
                (_, Some('z')) => act(Act::ScrollTo {
                    pos: Pos::Center,
                    first_non_blank: false,
                }),
                (_, Some('-')) => act(Act::ScrollTo {
                    pos: Pos::Bottom,
                    first_non_blank: true,
                }),
                (_, Some('b')) => act(Act::ScrollTo {
                    pos: Pos::Bottom,
                    first_non_blank: false,
                }),
                _ => Err(Fail::Invalid),
            }
        }
        'g' => g_cmd(p, visual, ctx),
        _ => Ok(motion_body(motion(k, p, ctx)?)),
    }
}

fn visual_cmd(c: char, p: &mut P) -> R<Option<Body>> {
    let r = match c {
        'o' => act(Act::Swap { corner: false }),
        'O' => act(Act::Swap { corner: true }),
        'I' => act(Act::BlockInsert { append: false }),
        'A' => act(Act::BlockInsert { append: true }),
        'd' | 'x' => done(CmdKind::Op(Op::Delete, Target::Selection)),
        'X' | 'D' => done(CmdKind::Op(Op::Delete, Target::Lines)),
        'c' | 's' => done(CmdKind::Op(Op::Change, Target::Selection)),
        'C' => done(CmdKind::Op(Op::Change, Target::Lines)),
        'y' => done(CmdKind::Op(Op::Yank, Target::Selection)),
        'Y' => done(CmdKind::Op(Op::Yank, Target::Lines)),
        '>' => done(CmdKind::Op(Op::Indent, Target::Selection)),
        '<' => done(CmdKind::Op(Op::Outdent, Target::Selection)),
        '=' => done(CmdKind::Op(Op::Format, Target::Selection)),
        'u' => done(CmdKind::Op(Op::Lower, Target::Selection)),
        'U' => done(CmdKind::Op(Op::Upper, Target::Selection)),
        '~' => done(CmdKind::Op(Op::Toggle, Target::Selection)),
        'S' => act(Act::VisualSurround(p.char()?)),
        _ => return Ok(None),
    };
    r.map(Some)
}

fn g_cmd(p: &mut P, visual: bool, ctx: &ParseCtx) -> R<Body> {
    let k = p.next()?;
    let Some(c) = k.char() else {
        if k.is_ctrl('a') {
            return act(Act::Incr(1));
        }
        return Err(Fail::Invalid);
    };
    if visual {
        match c {
            'u' => return done(CmdKind::Op(Op::Lower, Target::Selection)),
            'U' => return done(CmdKind::Op(Op::Upper, Target::Selection)),
            '~' => return done(CmdKind::Op(Op::Toggle, Target::Selection)),
            'J' => return act(Act::Join { spaces: false }),
            'v' => return act(Act::Reselect),
            'p' => {
                return act(Act::Paste {
                    before: false,
                    cursor_after: true,
                });
            }
            _ => {}
        }
    } else {
        let op = match c {
            'u' => Some(Op::Lower),
            'U' => Some(Op::Upper),
            '~' => Some(Op::Toggle),
            _ => None,
        };
        if let Some(op) = op {
            return operator(op, c, p, ctx);
        }
    }
    match c {
        'v' => act(Act::Reselect),
        'i' => act(Act::Insert(InsertAt::LastInsert)),
        'I' => act(Act::Insert(InsertAt::Column0)),
        'J' => act(Act::Join { spaces: false }),
        'p' => act(Act::Paste {
            before: false,
            cursor_after: true,
        }),
        'P' => act(Act::Paste {
            before: true,
            cursor_after: true,
        }),
        'd' => act(Act::Definition),
        'D' => act(Act::Declaration),
        'g' => Ok(motion_body((Motion::FileStart, false))),
        's' => Ok(motion_body(labels(p, ctx)?)),
        _ => Ok(motion_body(g_motion(c, p)?)),
    }
}

fn g_motion(c: char, _p: &mut P) -> R<(Motion, bool)> {
    let m = match c {
        'e' => Motion::WordEndBack(false),
        'E' => Motion::WordEndBack(true),
        '_' => Motion::LastNonBlank,
        'j' => Motion::VisualDown,
        'k' => Motion::VisualUp,
        '0' => Motion::LineStart,
        '^' => Motion::FirstNonBlank,
        '$' => Motion::LineEnd,
        _ => return Err(Fail::Invalid),
    };
    Ok((m, false))
}

fn labels(p: &mut P, ctx: &ParseCtx) -> R<(Motion, bool)> {
    let a = p.char()?;
    let b = p.char()?;
    let matches = (ctx.label_matches)(a, b);
    match matches.len() {
        0 => Err(Fail::Invalid),
        1 => Ok((Motion::Jump(matches[0]), false)),
        n => {
            let names = crate::labels::assign(n);
            let mut typed = String::new();
            while p.i < p.keys.len() {
                typed.push(p.char()?);
            }
            if let Some(ix) = names.iter().position(|l| *l == typed) {
                return Ok((Motion::Jump(matches[ix]), false));
            }
            if names.iter().any(|l| l.starts_with(&typed)) && !typed.is_empty() {
                return Err(Fail::Incomplete);
            }
            if typed.is_empty() {
                return Err(Fail::Incomplete);
            }
            Err(Fail::Invalid)
        }
    }
}

// the key after an operator: counts, doubled operator, objects, surround or a motion
fn operator(op: Op, c: char, p: &mut P, ctx: &ParseCtx) -> R<Body> {
    let inner = p.count();
    let k = p.next()?;
    let same = |ch: char| k.char() == Some(ch);
    let doubled = same(c) || (c != 'd' && c != 'c' && c != 'y' && !"<>=".contains(c) && same('g'));
    if doubled {
        if same('g') {
            // gugu: the second g needs its own repeat of the operator key
            let again = p.char()?;
            if again != c {
                return Err(Fail::Invalid);
            }
        }
        return Ok((CmdKind::Op(op, Target::Lines), inner, false));
    }
    if matches!(op, Op::Delete | Op::Change | Op::Yank) && same('s') {
        return surround(op, p, ctx, inner);
    }
    if same('i') || same('a') {
        let obj = object::from_key(p.char()?).ok_or(Fail::Invalid)?;
        return Ok((
            CmdKind::Op(op, Target::Object(obj, same('a'))),
            inner,
            false,
        ));
    }
    let (m, search) = if same('g') {
        let c2 = p.char()?;
        match c2 {
            'g' => (Motion::FileStart, false),
            's' => labels(p, ctx)?,
            other => g_motion(other, p)?,
        }
    } else {
        motion(k, p, ctx)?
    };
    Ok((CmdKind::Op(op, Target::Motion(m)), inner, search))
}

fn surround(op: Op, p: &mut P, ctx: &ParseCtx, inner: Option<usize>) -> R<Body> {
    match op {
        Op::Delete => act(Act::SurroundDelete(p.char()?)),
        Op::Change => {
            let old = p.char()?;
            let new = p.char()?;
            act(Act::SurroundChange(old, new))
        }
        _ => {
            // ys{motion}{char}, yss{char}
            let k = p.next()?;
            let target = if k.char() == Some('s') {
                Target::Lines
            } else if matches!(k.char(), Some('i' | 'a')) {
                let obj = object::from_key(p.char()?).ok_or(Fail::Invalid)?;
                Target::Object(obj, k.char() == Some('a'))
            } else if k.char() == Some('g') {
                let c2 = p.char()?;
                let m = match c2 {
                    'g' => Motion::FileStart,
                    other => g_motion(other, p)?.0,
                };
                Target::Motion(m)
            } else {
                Target::Motion(motion(k, p, ctx)?.0)
            };
            let ch = p.char()?;
            Ok((CmdKind::Op(Op::Surround(ch), target), inner, false))
        }
    }
}

// motions that start with this key, the flag is set for the ones that need a pattern
fn motion(k: Key, p: &mut P, ctx: &ParseCtx) -> R<(Motion, bool)> {
    let _ = ctx;
    if k.ctrl {
        return match k.code {
            Code::Char('h') => Ok((Motion::Left, false)),
            Code::Char('n' | 'j') => Ok((Motion::Down, false)),
            Code::Char('p') => Ok((Motion::Up, false)),
            _ => Err(Fail::Invalid),
        };
    }
    let m = match k.code {
        Code::Left => Motion::Left,
        Code::Right => Motion::Right,
        Code::Up => Motion::Up,
        Code::Down => Motion::Down,
        Code::Backspace => Motion::LeftWrap,
        Code::Enter => Motion::NextLineFnb,
        Code::Home => Motion::LineStart,
        Code::End => Motion::LineEnd,
        Code::Char(c) => match c {
            'h' => Motion::Left,
            'l' => Motion::Right,
            'j' => Motion::Down,
            'k' => Motion::Up,
            ' ' => Motion::RightWrap,
            'w' => Motion::WordFwd(false),
            'W' => Motion::WordFwd(true),
            'b' => Motion::WordBack(false),
            'B' => Motion::WordBack(true),
            'e' => Motion::WordEnd(false),
            'E' => Motion::WordEnd(true),
            '0' => Motion::LineStart,
            '^' => Motion::FirstNonBlank,
            '$' => Motion::LineEnd,
            'G' => Motion::FileEnd,
            '+' => Motion::NextLineFnb,
            '-' => Motion::PrevLineFnb,
            '_' => Motion::LineFnb,
            '|' => Motion::Column,
            '%' => Motion::Matching,
            '{' => Motion::ParaBack,
            '}' => Motion::ParaFwd,
            '(' => Motion::SentBack,
            ')' => Motion::SentFwd,
            'H' => Motion::ScreenTop,
            'M' => Motion::ScreenMiddle,
            'L' => Motion::ScreenBottom,
            '*' => Motion::WordSearch { forward: true },
            '#' => Motion::WordSearch { forward: false },
            'n' => Motion::SearchNext { reverse: false },
            'N' => Motion::SearchNext { reverse: true },
            ';' => Motion::RepeatFind { reverse: false },
            ',' => Motion::RepeatFind { reverse: true },
            'f' | 'F' | 't' | 'T' => Motion::Find {
                ch: p.char()?,
                forward: c == 'f' || c == 't',
                till: c == 't' || c == 'T',
            },
            '/' | '?' => {
                return Ok((
                    Motion::Search {
                        pattern: String::new(),
                        forward: c == '/',
                    },
                    true,
                ));
            }
            '\'' | '`' => Motion::Mark {
                name: p.char()?,
                exact: c == '`',
            },
            '[' | ']' => {
                let target = p.char()?;
                match target {
                    '(' | '{' | ')' | '}' => Motion::Unmatched {
                        open: match target {
                            ')' => '(',
                            '}' => '{',
                            t => t,
                        },
                        forward: c == ']',
                    },
                    _ => return Err(Fail::Invalid),
                }
            }
            _ => return Err(Fail::Invalid),
        },
        _ => return Err(Fail::Invalid),
    };
    Ok((m, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::parse_keys;

    fn no_labels(_: char, _: char) -> Vec<usize> {
        vec![]
    }

    fn p(keys: &str) -> Parsed {
        parse(
            &parse_keys(keys),
            false,
            &ParseCtx {
                label_matches: &no_labels,
            },
        )
    }

    fn cmd(keys: &str) -> Cmd {
        match p(keys) {
            Parsed::Done(c) => c,
            other => panic!("{keys}: {other:?}"),
        }
    }

    #[test]
    fn counts_multiply() {
        let c = cmd("2d3w");
        assert_eq!(c.count, Some(6));
        assert_eq!(c.dot_keys, parse_keys("dw"));
        assert_eq!(cmd("3j").count, Some(3));
        assert_eq!(cmd("10G").count, Some(10));
    }

    #[test]
    fn operators_and_targets() {
        assert_eq!(cmd("dd").kind, CmdKind::Op(Op::Delete, Target::Lines));
        assert_eq!(
            cmd("ciw").kind,
            CmdKind::Op(Op::Change, Target::Object(Object::Word(false), false))
        );
        assert_eq!(
            cmd("d}").kind,
            CmdKind::Op(Op::Delete, Target::Motion(Motion::ParaFwd))
        );
        assert_eq!(cmd("guu").kind, CmdKind::Op(Op::Lower, Target::Lines));
        assert_eq!(cmd("gUgU").kind, CmdKind::Op(Op::Upper, Target::Lines));
        assert_eq!(cmd(">>").kind, CmdKind::Op(Op::Indent, Target::Lines));
        assert_eq!(
            cmd("dfx").kind,
            CmdKind::Op(
                Op::Delete,
                Target::Motion(Motion::Find {
                    ch: 'x',
                    forward: true,
                    till: false
                })
            )
        );
    }

    #[test]
    fn incomplete_and_invalid() {
        assert_eq!(p("d"), Parsed::Incomplete);
        assert_eq!(p("2d"), Parsed::Incomplete);
        assert_eq!(p("f"), Parsed::Incomplete);
        assert_eq!(p("\"a"), Parsed::Incomplete);
        assert_eq!(p("dq"), Parsed::Invalid);
        assert_eq!(p("g"), Parsed::Incomplete);
    }

    #[test]
    fn registers_and_dot_keys() {
        let c = cmd("\"a3yy");
        assert_eq!(c.reg, Some('a'));
        assert_eq!(c.count, Some(3));
        assert_eq!(c.dot_keys, parse_keys("\"ayy"));
        assert!(!c.change);
        assert!(cmd("x").change);
    }

    #[test]
    fn surround_commands() {
        assert_eq!(cmd("ds\"").kind, CmdKind::Act(Act::SurroundDelete('"')));
        assert_eq!(
            cmd("cs\"'").kind,
            CmdKind::Act(Act::SurroundChange('"', '\''))
        );
        assert_eq!(
            cmd("ysiw)").kind,
            CmdKind::Op(
                Op::Surround(')'),
                Target::Object(Object::Word(false), false)
            )
        );
        assert_eq!(
            cmd("yss(").kind,
            CmdKind::Op(Op::Surround('('), Target::Lines)
        );
    }

    #[test]
    fn search_needs_a_pattern() {
        assert!(cmd("/").needs_pattern);
        assert!(cmd("d/").needs_pattern);
        assert!(!cmd("n").needs_pattern);
    }

    #[test]
    fn labels_resolve_by_typing() {
        let two = |_: char, _: char| vec![3, 9];
        let ctx = ParseCtx {
            label_matches: &two,
        };
        let r = parse(&parse_keys("gsab"), false, &ctx);
        assert_eq!(r, Parsed::Incomplete);
        let first = crate::labels::assign(2)[1].clone();
        let r = parse(&parse_keys(&format!("gsab{first}")), false, &ctx);
        match r {
            Parsed::Done(c) => assert_eq!(c.kind, CmdKind::Motion(Motion::Jump(9))),
            other => panic!("{other:?}"),
        }
    }
}
