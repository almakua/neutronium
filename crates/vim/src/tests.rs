use crate::{
    Mode, VKind,
    testing::{T, check},
};

#[test]
fn basic_motions() {
    check("|hello world", "w", "hello |world");
    check("|hello world", "$", "hello worl|d");
    check("hello wor|ld", "0", "|hello world");
    check("|a\nb\nc", "jj", "a\nb\n|c");
    check("|a\nb\nc", "G", "a\nb\n|c");
    check("a\nb\n|c", "gg", "|a\nb\nc");
    check("  x|y", "^", "  |xy");
    check("a|bc", "l", "ab|c");
    check("ab|c", "l", "ab|c");
    check("a|bc", "h", "|abc");
    check("|abc", "h", "|abc");
    check("|abcdef", "3l", "abc|def");
    check("abc|def", "2h", "a|bcdef");
    check("a\nb\nc\nd|", "2k", "a\n|b\nc\nd");
    check("a\nb\nc\nd", "3G", "a\nb\n|c\nd");
    check("a\nb\nc\nd", "2gg", "a\n|b\nc\nd");
    check("  a\n  b|", "gg", "  |a\n  b");
    check("a\nb\n", "G", "a\n|b\n");
}

#[test]
fn vertical_motion_keeps_the_column() {
    check("abcdef\nab\nabc|def", "kk", "abc|def\nab\nabcdef");
    check("abc|def\nab\nabcdef", "jj", "abcdef\nab\nabc|def");
    check("abc|def\nab\nabcdef", "j", "abcdef\na|b\nabcdef");
    check("ab|c\n\nxyz", "jj", "abc\n\nxy|z");
    check("|abc\nxyz\n", "$j", "abc\nxy|z\n");
}

#[test]
fn word_motions() {
    check("|foo bar baz", "2w", "foo bar |baz");
    check("|foo.bar baz", "w", "foo|.bar baz");
    check("|foo.bar baz", "W", "foo.bar |baz");
    check("foo bar|", "b", "foo |bar");
    check("foo ba|r", "b", "foo |bar");
    check("foo |bar", "b", "|foo bar");
    check("foo.ba|r", "B", "|foo.bar");
    check("|foo bar", "e", "fo|o bar");
    check("fo|o bar", "e", "foo ba|r");
    check("|foo.bar", "e", "fo|o.bar");
    check("|foo.bar", "E", "foo.ba|r");
    check("foo ba|r", "ge", "fo|o bar");
    check("|foo\n\nbar", "w", "foo\n|\nbar");
    check("foo\n|\nbar", "w", "foo\n\n|bar");
    check("foo\n\n|bar", "b", "foo\n|\nbar");
    check("|foo\nbar", "w", "foo\n|bar");
    check("|a b c d", "3w", "a b c |d");
}

#[test]
fn line_motions() {
    check("  fo|o  ", "^", "  |foo  ");
    check("fo|o  ", "g_", "fo|o  ");
    check("|foo  ", "g_", "fo|o  ");
    check("|a\nb\nc", "2$", "a\n|b\nc");
    check("ab|cdef", "|", "|abcdef");
    check("abcdef", "4|", "abc|def");
    check("a\n  b\nc", "+", "a\n  |b\nc");
    check("a\n  |b\nc", "-", "|a\n  b\nc");
    check("a\n  b\nc", "_", "|a\n  b\nc");
    check("a\n  b\nc", "2_", "a\n  |b\nc");
}

#[test]
fn find_char_motions() {
    check("|a,b,c,d", "f,", "a|,b,c,d");
    check("|a,b,c,d", "2f,", "a,b|,c,d");
    check("|a,b,c,d", "t,", "|a,b,c,d");
    check("|a,b,c,d", "2t,", "a,|b,c,d");
    check("a,b,c|,d", "F,", "a,b|,c,d");
    check("a,b,c|,d", "T,", "a,b,|c,d");
    check("|a,b,c,d", "f,;", "a,b|,c,d");
    check("|a,b,c,d", "f,;,", "a|,b,c,d");
    check("|a,b,c,d", "t,;", "a,|b,c,d");
    check("|a,b,c,d", "fz", "|a,b,c,d");
}

#[test]
fn matching_and_paragraphs() {
    check("|f(a, (b))", "f(%", "f(a, (b)|)");
    check("f(a, (b)|)", "%", "f|(a, (b))");
    check("|f(a, (b))", "%", "f(a, (b)|)");
    check("|{ [ ] }", "%", "{ [ ] |}");
    check("|a\nb\n\nc\n\nd", "}", "a\nb\n|\nc\n\nd");
    check("|a\nb\n\nc\n\nd", "2}", "a\nb\n\nc\n|\nd");
    check("a\nb\n\nc\n|\nd", "{", "a\nb\n|\nc\n\nd");
    check("a\nb\n\nc|\n\nd", "{", "a\nb\n|\nc\n\nd");
    check("|a\nb\n\nc", "3}", "a\nb\n\n|c");
}

#[test]
fn sentence_motions() {
    check(
        "|One two. Three four. Five",
        ")",
        "One two. |Three four. Five",
    );
    check(
        "|One two. Three four. Five",
        "2)",
        "One two. Three four. |Five",
    );
    check(
        "One two. Three |four. Five",
        "(",
        "One two. |Three four. Five",
    );
    check(
        "One two. |Three four. Five",
        "(",
        "|One two. Three four. Five",
    );
}

#[test]
fn search_motions() {
    check("|foo bar foo baz foo", "/foo<cr>", "foo bar |foo baz foo");
    check("|foo bar foo baz foo", "/foo<cr>n", "foo bar foo baz |foo");
    check("|foo bar foo baz foo", "/foo<cr>nn", "|foo bar foo baz foo");
    check("|foo bar foo baz foo", "/foo<cr>nN", "foo bar |foo baz foo");
    check("foo bar foo baz |foo", "?foo<cr>", "foo bar |foo baz foo");
    check("|foo bar\nbaz foo", "*", "foo bar\nbaz |foo");
    check("foo bar\nbaz |foo", "#", "|foo bar\nbaz foo");
    check("|foo foobar foo", "*", "foo foobar |foo");
    check("|foo bar", "/zzz<cr>", "|foo bar");
    check("|a1 a2 a3", "/a\\d<cr>", "a1 |a2 a3");
    check("|foo", "/<esc>", "|foo");
}

#[test]
fn marks_and_jumps() {
    check("|a\nb\nc\nd", "majjmb`a", "|a\nb\nc\nd");
    check("a\nb\n|c\nd", "mxgg`x", "a\nb\n|c\nd");
    check("a\n  |b\nc", "mxgg'x", "a\n  |b\nc");
    check("|a\nb\nc\nd", "G<c-o>", "|a\nb\nc\nd");
    check("|a\nb\nc\nd", "G<c-o><tab>", "a\nb\nc\n|d");
    check("|a\nb\nc\nd", "3GG<c-o><c-o>", "|a\nb\nc\nd");
    check("|a\nb\nc\nd", "3GG``", "a\nb\n|c\nd");
}

#[test]
fn simple_deletes() {
    check("|hello world", "dw", "|world");
    check("hello |world", "dw", "hello| ");
    check("|hello world", "x", "|ello world");
    check("hel|lo", "x", "hel|o");
    check("hel|lo", "3x", "he|l");
    check("he|llo", "X", "h|llo");
    check("|hello", "dl", "|ello");
    check("hello|", "x", "hel|l");
    check("|a b c", "d2w", "|c");
    check("|a b c", "2dw", "|c");
    check("|foo bar\nbaz", "dd", "|baz");
    check("foo\n|bar\nbaz", "dd", "foo\n|baz");
    check("foo\nbar\n|baz", "dd", "foo\n|bar");
    check("|foo", "dd", "|");
    check("|a\nb\nc\nd", "2dd", "|c\nd");
    check("|a\nb\nc\nd", "dj", "|c\nd");
    check("a\nb\n|c\nd", "dk", "a\n|d");
    check("  fo|o\nbar", "dd", "|bar");
    check("|foo bar", "D", "|");
    check("foo| bar", "D", "fo|o");
    check("|foo bar", "d$", "|");
    check("foo |bar", "d0", "|bar");
    check("foo |bar", "d^", "|bar");
    check("|foo bar\nbaz", "2D", "|");
}

#[test]
fn delete_with_motions() {
    check("|foo bar baz", "de", "| bar baz");
    check("foo |bar baz", "db", "|bar baz");
    check("foo b|ar baz", "db", "foo |ar baz");
    check("|a,b,c", "df,", "|b,c");
    check("|a,b,c", "dt,", "|,b,c");
    check("a,b|,c", "dF,", "a|,c");
    check("a,b|,c", "dT,", "a,|,c");
    check("|a\nb\n\nc", "d}", "|\nc");
    check("a\nb\n|c\nd", "dG", "a\n|b");
    check("a\nb\n|c\nd", "dgg", "|d");
    check("|(a b) c", "d%", "| c");
    check("|abcdef", "d3l", "|def");
    check("abc|def", "d3h", "|def");
    check("|foo bar", "dw", "|bar");
    check("foo\n|bar", "dw", "foo\n|");
    check("|foo\nbar", "dw", "|\nbar");
    check("|foo  \nbar", "dw", "|\nbar");
}

#[test]
fn change_commands() {
    check("|hello world", "cwbye<esc>", "by|e world");
    check("|hello world", "ceXX<esc>", "X|X world");
    check("hello |world", "cwX<esc>", "hello |X");
    check("|foo bar", "ccx<esc>", "|x");
    check("  |foo bar", "ccx<esc>", "  |x");
    check("|foo bar", "Cx<esc>", "|x");
    check("foo |bar", "Cx<esc>", "foo |x");
    check("foo| bar", "sx<esc>", "foo|xbar");
    check("|foo\nbar", "Sx<esc>", "|x\nbar");
    check("|foo", "cl1<esc>", "|1oo");
    check("a\n|b\nc", "cjX<esc>", "a\n|X");
    check("|foo bar", "c$x<esc>", "|x");
    check("|foo bar", "c0x<esc>", "|xfoo bar");
    check("foo |bar", "c0x<esc>", "|xbar");
    check("|foo\n\nbar", "cwx<esc>", "|x\n\nbar");
    check("|a  b", "cwX<esc>", "|X  b");
    check("|  b", "cwX<esc>", "|Xb");
    check("|foo bar", "c2wx<esc>", "|x");
    check("|foo bar baz", "c2wx<esc>", "|x baz");
}

#[test]
fn insert_commands() {
    check("|foo", "ix<esc>", "|xfoo");
    check("f|oo", "ax<esc>", "fo|xo");
    check("  fo|o", "Ix<esc>", "  |xfoo");
    check("fo|o", "Ax<esc>", "foo|x");
    check("foo|", "ox<esc>", "foo\n|x");
    check("a|b\nc", "ox<esc>", "ab\n|x\nc");
    check("ab|\nc", "Ox<esc>", "|x\nab\nc");
    check("  a|b", "ox<esc>", "  ab\n  |x");
    check("  a|b", "Ox<esc>", "  |x\n  ab");
    check("|ab", "3ix<esc>", "xx|xab");
    check("|ab", "3ax<esc>", "axx|xb");
    check("|ab", "2oxy<esc>", "ab\nxy\nx|y");
    check("a|b", "gIx<esc>", "|xab");
    check("ab|", "ix<esc>", "a|xb");
    check("|", "ihi<esc>", "h|i");
    check("|ab", "ix<esc>ix<esc>", "|xxab");
}

#[test]
fn replace_and_tilde() {
    check("|abc", "rx", "|xbc");
    check("|abc", "2rx", "x|xc");
    check("|abc", "5rx", "|abc");
    check("a|bc", "r<cr>", "a\n|c");
    check("|abc", "~", "A|bc");
    check("|abc", "3~", "AB|C");
    check("|abc", "5~", "AB|C");
    check("|aBc", "g~~", "|AbC");
    check("|abc def", "gUw", "|ABC def");
    check("|ABC def", "guw", "|abc def");
    check("|abc", "gUU", "|ABC");
    check("|ABC", "guu", "|abc");
    check("ab|c", "g~l", "ab|C");
    check("|abc", "Rxy<esc>", "x|yc");
    check("|ab", "Rxyz<esc>", "xy|z");
    check("|abc", "Rxy<bs><esc>", "|xbc");
    check("|abc", "Rxy<bs><bs><esc>", "|abc");
}

#[test]
fn yank_and_paste() {
    check("|foo bar", "yw$p", "foo barfoo| ");
    check("|foo bar", "yiwwP", "foo fo|obar");
    check("|a\nb", "yyp", "a\n|a\nb");
    check("|a\nb", "yyP", "|a\na\nb");
    check("a\n|b", "yyp", "a\nb\n|b");
    check("|a\nb", "ddp", "b\n|a");
    check("|a\nb\nc", "yy2p", "a\n|a\na\nb\nc");
    check("|ab", "ylp", "a|ab");
    check("|ab", "ylP", "|aab");
    check("|ab", "xp", "b|a");
    check("|ab", "xP", "|ab");
    check("|abc", "yl3p", "aaa|abc");
    check("|a\nb", "yjGp", "a\nb\n|a\nb");
    check("|foo", "yyjp", "foo\n|foo");
    check("|foo bar", "ywwgP", "foo foo |bar");
}

#[test]
fn registers() {
    let mut t = T::new("|one two three");
    t.keys("\"ayw");
    t.keys("w\"byw");
    t.keys("$\"ap");
    assert_eq!(t.text(), "one two threeone ");
    t.keys("\"bp");
    assert_eq!(t.text(), "one two threeone two ");
}

#[test]
fn register_semantics() {
    let mut t = T::new("|a b c");
    t.keys("yw");
    t.keys("wdw");
    // the delete moved to the unnamed register, the yank stays in 0
    t.keys("\"0P");
    assert_eq!(t.text(), "a a c");
    let mut t = T::new("|one\ntwo\nthree");
    t.keys("dddddd");
    t.keys("\"1p\"2p\"3p");
    assert_eq!(t.text(), "\nthree\ntwo\none");
    let mut t = T::new("|abc");
    t.keys("x");
    t.keys("\"-p");
    assert_eq!(t.text(), "bac");
    let mut t = T::new("|abc def");
    t.keys("yw\"_dwP");
    assert_eq!(t.text(), "abc def");
}

#[test]
fn black_hole_and_append() {
    let mut t = T::new("|a b");
    t.keys("yw");
    t.keys("w\"_dw");
    t.keys("P");
    assert_eq!(t.text(), "aa  ");
    let mut t = T::new("|a\nb");
    t.keys("\"Ayy");
    t.keys("j\"Ayy");
    t.keys("G\"ap");
    assert_eq!(t.text(), "a\nb\na\nb");
}

#[test]
fn clipboard_registers() {
    let mut t = T::new("|foo bar");
    t.keys("\"+yw");
    assert_eq!(t.host.clip.as_deref(), Some("foo "));
    t.host.clip = Some("ZZ".into());
    t.keys("$\"+p");
    assert_eq!(t.text(), "foo barZZ");
    let mut t = T::new("|foo");
    t.sh.opts.system_clipboard = true;
    t.keys("yy");
    assert_eq!(t.host.clip.as_deref(), Some("foo\n"));
    t.host.clip = Some("line\n".into());
    t.keys("p");
    assert_eq!(t.text(), "foo\nline");
}

#[test]
fn undo_and_redo() {
    let mut t = T::new("|hello");
    t.keys("x");
    t.keys("x");
    t.keys("u");
    assert_eq!(t.text(), "ello");
    t.keys("u");
    assert_eq!(t.text(), "hello");
    t.keys("<c-r>");
    assert_eq!(t.text(), "ello");
    t.keys("<c-r>");
    assert_eq!(t.text(), "llo");
    check("|a", "ix<esc>u", "|a");
    check("|abc", "ixyz<esc>u", "|abc");
}

#[test]
fn insert_session_is_one_undo_step() {
    let mut t = T::new("|foo");
    t.keys("cwbar<esc>");
    assert_eq!(t.text(), "bar");
    t.keys("u");
    assert_eq!(t.text(), "foo");
    let mut t = T::new("|a");
    t.keys("ohello<cr>world<esc>");
    assert_eq!(t.text(), "a\nhello\nworld");
    t.keys("u");
    assert_eq!(t.text(), "a");
    let mut t = T::new("|a");
    t.keys("ix<esc>iy<esc>");
    t.keys("u");
    assert_eq!(t.text(), "xa");
}

#[test]
fn dot_repeat() {
    check("|a b c d", "dw.", "|c d");
    check("|a b c d", "dw..", "|d");
    check("|a b c d e", "d2w.", "|e");
    check("|a b c d e f", "dw2.", "|d e f");
    check("|abc abc", "cwx<esc>w.", "x |x");
    check("|a\nb\nc\nd", "dd.", "|c\nd");
    check("|abcdef", "x...", "|ef");
    check("|foo", "A!<esc>.", "foo!|!");
    check("|a\nb", "A;<esc>j.", "a;\nb|;");
    check("|a", "ox<esc>.", "a\nx\n|x");
    check("|a", "ix<esc>3.", "xx|xxa");
    check("a b|", "x.", "|a");
    check("|foo bar", "ciwx<esc>w.", "x |x");
    check("|a.b.c", "r-l.", "-|-b.c");
}

#[test]
fn dot_repeats_text_objects_and_paste() {
    check("|(a) (b)", "di(f(l.", "() (|)");
    check("|a b", "yyp.", "a b\na b\n|a b");
    check("|a\nb\nc", "J.", "a b| c");
}

#[test]
fn indent_commands() {
    check("|a", ">>", "    |a");
    check("|a\nb", ">j", "    |a\n    b");
    check("|a\nb", "2>>", "    |a\n    b");
    check("    |a", "<<", "|a");
    check("  |a", "<<", "|a");
    check("        |a", "<<", "    |a");
    check("|a\n\nb", ">2j", "    |a\n\n    b");
    check("|a", ">>.", "        |a");
    check("|a\nb\nc", ">ip", "    |a\n    b\n    c");
}

#[test]
fn join_lines() {
    check("|a\nb", "J", "a| b");
    check("|a\n  b", "J", "a| b");
    check("|a\nb\nc", "3J", "a b| c");
    check("|a \nb", "J", "a| b");
    check("|a\nb", "gJ", "a|b");
    check("|a\n)", "J", "a|)");
    check("|a\n\nb", "J", "|a\nb");
    check("|a\nb\nc\nd", "2J", "a| b\nc\nd");
}

#[test]
fn increment() {
    check("|x 5", "<c-a>", "x |6");
    check("x |5", "<c-a>", "x |6");
    check("|x 5", "10<c-a>", "x 1|5");
    check("|x 5", "<c-x>", "x |4");
    check("|x 0", "<c-x>", "x -|1");
    check("|x -1", "<c-a>", "x |0");
    check("|0x0f", "<c-a>", "0x1|0");
    check("|007", "<c-a>", "00|8");
    check("|a", "<c-a>", "|a");
    check("|1 2", "<c-a>.", "|3 2");
}

#[test]
fn text_objects_delete() {
    check("|foo bar", "diw", "| bar");
    check("foo b|ar", "daw", "fo|o");
    check("foo |bar baz", "daw", "foo |baz");
    check("foo |bar baz", "diw", "foo | baz");
    check("f(a, b|)", "di(", "f(|)");
    check("f(a, b|)", "da(", "|f");
    check("f(a, b|)", "dib", "f(|)");
    check("f[a, b|]", "di[", "f[|]");
    check("f{a, b|}", "di{", "f{|}");
    check("f{a, b|}", "diB", "f{|}");
    check("f<a, b|>", "di<", "f<|>");
    check("say \"h|i\" ok", "di\"", "say \"|\" ok");
    check("say \"h|i\" ok", "da\"", "say |ok");
    check("say 'h|i' ok", "di'", "say '|' ok");
    check("say `h|i` ok", "di`", "say `|` ok");
    check("|say \"hi\" ok", "ci\"x<esc>", "say \"|x\" ok");
    check("a\nb\n\nc", "dap", "|c");
    check("|a\nb\n\nc", "dip", "|\nc");
    check("<div><b>x|</b></div>", "dit", "<div><b>|</b></div>");
    check("<div><b>x|</b></div>", "dat", "<div>|</div>");
    check("<div><b>x</b>|</div>", "dit", "<div>|</div>");
    check("f(a, |b, c)", "dia", "f(a, |, c)");
    check("f(a, |b, c)", "daa", "f(a, |c)");
    check("f(a, b, |c)", "daa", "f(a, b|)");
    check("f(|a, b)", "cia1<esc>", "f(|1, b)");
    check("|foo bar", "yiwP", "fo|ofoo bar");
    check("x = (|a + b)", "ci(z<esc>", "x = (|z)");
    check("|a b", "d2aw", "|");
}

#[test]
fn block_objects_with_newlines() {
    check(
        "fn x() {\n    fo|o;\n    bar;\n}\n",
        "di{",
        "fn x() {\n|}\n",
    );
    check(
        "fn x() {\n    fo|o;\n}\n",
        "ci{y<esc>",
        "fn x() {\n    |y\n}\n",
    );
    check("fn x() {\n    fo|o;\n}\n", "da{", "fn x()| \n");
}

#[test]
fn counts_on_text_objects() {
    check("((a|b))", "d2i(", "(|)");
}

#[test]
fn visual_mode_basics() {
    let mut t = T::new("|hello world");
    t.keys("v");
    assert_eq!(t.mode(), Mode::Visual(VKind::Char));
    t.keys("e");
    assert_eq!(t.sel(), (0, 5));
    t.keys("d");
    assert_eq!(t.text(), " world");
    assert_eq!(t.mode(), Mode::Normal);
    check("|hello world", "vey$p", "hello worldhell|o");
    check("|abc", "vly", "|abc");
    check("a|bc", "vd", "a|c");
    check("|abc", "vlld", "|");
    check("|abc", "v$d", "|");
    check("|a\nb", "v$d", "|b");
    check("|abc def", "vwd", "|ef");
    check("abc |def", "vbd", "|ef");
    check("|abc", "vc1<esc>", "|1bc");
    check("|abc", "vlc12<esc>", "1|2c");
    check("|abc", "vU", "|Abc");
    check("|ABC", "vlu", "|abC");
    check("|abc", "v~", "|Abc");
    check("|abc", "vlrx", "|xxc");
    check("|abc", "vo<esc>", "|abc");
    check("|abc", "vl<esc>", "a|bc");
    check("a|bc", "v<esc>", "a|bc");
}

#[test]
fn visual_swap_and_extend() {
    let mut t = T::new("a|bcd");
    t.keys("vl");
    assert_eq!(t.sel(), (1, 3));
    t.keys("o");
    assert_eq!(t.sel(), (3, 1));
    t.keys("h");
    assert_eq!(t.sel(), (3, 0));
    t.keys("d");
    assert_eq!(t.text(), "d");
    let mut t = T::new("|foo bar baz");
    t.keys("viw");
    assert_eq!(t.sel(), (0, 3));
    t.keys("iw");
    assert_eq!(t.sel(), (0, 4));
    t.keys("iw");
    assert_eq!(t.sel(), (0, 7));
    let mut t = T::new("f(|a)");
    t.keys("vi(");
    assert_eq!(t.sel(), (2, 3));
    t.keys("a(");
    assert_eq!(t.sel(), (1, 4));
}

#[test]
fn visual_line_mode() {
    let mut t = T::new("|a\nb\nc");
    t.keys("V");
    assert_eq!(t.mode(), Mode::Visual(VKind::Line));
    assert_eq!(t.sel(), (0, 2));
    t.keys("jd");
    assert_eq!(t.text(), "c");
    check("|a\nb\nc", "VjyGp", "a\nb\nc\n|a\nb");
    check("|a\nb\nc", "Vj>", "    |a\n    b\nc");
    check("a\n|b\nc", "Vd", "a\n|c");
    check("a\nb\n|c", "Vd", "a\n|b");
    check("|a\nb", "Vcx<esc>", "|x\nb");
    check("|ab\ncd", "Vu", "|ab\ncd");
    check("|ab\ncd", "VU", "|AB\ncd");
    check("|a\nb\nc", "Vjk<esc>", "|a\nb\nc");
    check("|a\nb\nc", "VjJ", "a| b\nc");
}

#[test]
fn visual_block_mode() {
    check("a|bc\nabc\nabc", "<c-v>jld", "|a\na\nabc");
    check("|abc\nabc", "<c-v>jIX<esc>", "|Xabc\nXabc");
    check("a|bc\nabc", "<c-v>jIX<esc>", "a|Xbc\naXbc");
    check("a|bc\nabc", "<c-v>jAX<esc>", "ab|Xc\nabXc");
    check("|abc\nab\nabc", "<c-v>jj$AX<esc>", "abc|X\nabX\nabcX");
    check("a|bc\na\nabc", "<c-v>jjIX<esc>", "a|Xbc\na\naXbc");
    check("a|bc\na\nabc", "<c-v>jjAX<esc>", "ab|Xc\na X\nabXc");
    check("|abc\nabc", "<c-v>jlcX<esc>", "|Xc\nXc");
    check("|abc\nabc", "<c-v>jly", "|abc\nabc");
    check("|ab\nab", "<c-v>jlrx", "|xx\nxx");
    check("|abc\nabc", "<c-v>jlld", "|\n");
    check("|ab\ncd", "<c-v>j$d", "|\n");
}

#[test]
fn gv_and_visual_marks() {
    let mut t = T::new("|abc def");
    t.keys("vl<esc>");
    t.keys("$gv");
    assert_eq!(t.mode(), Mode::Visual(VKind::Char));
    assert_eq!(t.sel(), (0, 2));
    check("|abc def", "vl<esc>w`<", "|abc def");
    check("|abc def", "vl<esc>w`>", "a|bc def");
}

#[test]
fn visual_paste() {
    check("|foo bar", "yiwwviwp", "foo fo|o");
    let mut t = T::new("|foo bar");
    t.keys("yiwwviwp");
    // the replaced word is now the unnamed register
    t.keys("0P");
    assert_eq!(t.text(), "barfoo foo");
    let mut t = T::new("|foo bar");
    t.keys("yiwwviwP");
    assert_eq!(t.text(), "foo foo");
    check("|a\nb", "yyjVp", "a\n|a");
}

#[test]
fn macros() {
    let mut t = T::new("|a\nb\nc");
    t.keys("qaA!<esc>jq");
    assert_eq!(t.text(), "a!\nb\nc");
    t.keys("@a");
    assert_eq!(t.text(), "a!\nb!\nc");
    t.keys("@@");
    assert_eq!(t.text(), "a!\nb!\nc!");
    let mut t = T::new("|1\n2\n3\n4\n5");
    t.keys("qqA.<esc>jq");
    t.keys("3@q");
    assert_eq!(t.text(), "1.\n2.\n3.\n4.\n5");
    let mut t = T::new("|foo bar baz");
    t.keys("qwdwq");
    t.keys("@w");
    assert_eq!(t.text(), "baz");
    t.keys("\"wp");
    assert!(t.text().contains("dw"));
}

#[test]
fn macro_with_count_and_registers() {
    let mut t = T::new("|a");
    t.keys("qaylpq");
    assert_eq!(t.text(), "aa");
    t.keys("2@a");
    assert_eq!(t.text(), "aaaa");
    let mut t = T::new("|abcdef");
    t.keys("qalq");
    t.keys("qAlq");
    assert_eq!(t.sh.regs.get(Some('a')).unwrap().text, "ll");
    t.keys("@a");
    assert_eq!(t.render(), "abcd|ef");
}

#[test]
fn surround_add() {
    check("|foo", "ysiw)", "|(foo)");
    check("|foo", "ysiw(", "|( foo )");
    check("|foo", "ysiw]", "|[foo]");
    check("|foo", "ysiw[", "|[ foo ]");
    check("|foo", "ysiw}", "|{foo}");
    check("|foo", "ysiw\"", "|\"foo\"");
    check("|foo", "ysiw'", "|'foo'");
    check("|foo", "ysiw`", "|`foo`");
    check("|foo", "ysiwb", "|(foo)");
    check("|foo", "ysiwB", "|{foo}");
    check("|foo", "ysiwr", "|[foo]");
    check("|foo", "ysiwa", "|<foo>");
    check("  |foo bar", "yss)", "  |(foo bar)");
    check("|foo bar", "ysw)", "|(foo )bar");
    check("|foo bar", "ys$\"", "|\"foo bar\"");
    check("|foo", "ysiwtdiv<cr>", "|<div>foo</div>");
    check("|foo", "ysiw<p class=\"x\">", "|<p class=\"x\">foo</p>");
    check("|foo", "ysiwx", "|foo");
}

#[test]
fn surround_change_and_delete() {
    check("\"f|oo\"", "cs\"'", "|'foo'");
    check("(f|oo)", "cs)]", "|[foo]");
    check("(f|oo)", "cs([", "|[ foo ]");
    check("( f|oo )", "cs)]", "|[ foo ]");
    check("\"f|oo\"", "ds\"", "|foo");
    check("(f|oo)", "ds)", "|foo");
    check("( f|oo )", "ds(", "|foo");
    check("[f|oo]", "ds]", "|foo");
    check("{f|oo}", "ds}", "|foo");
    check("x \"f|oo\" y", "cs\"'", "x |'foo' y");
    check("<a>f|oo</a>", "dst", "|foo");
    check("<a>f|oo</a>", "cst(", "|( foo )");
    check("(f|oo)", "cs)tb<cr>", "|<b>foo</b>");
    check("foo", "dsq", "|foo");
}

#[test]
fn visual_surround() {
    check("|foo bar", "viwS)", "|(foo) bar");
    check("|foo bar", "veS\"", "|\"foo\" bar");
    check("|foo", "vS(", "|( f )oo");
}

#[test]
fn ex_basics() {
    let mut t = T::new("|a\nb\nc");
    t.keys(":2<cr>");
    assert_eq!(t.render(), "a\n|b\nc");
    t.keys(":$<cr>");
    assert_eq!(t.render(), "a\nb\n|c");
    t.keys(":1<cr>");
    assert_eq!(t.render(), "|a\nb\nc");
    t.keys(":%d<cr>");
    assert_eq!(t.text(), "");
    check("|a\nb\nc", ":2d<cr>", "a\n|c");
    check("|a\nb\nc", ":1,2d<cr>", "|c");
    check("|a\nb\nc", ":.,$d<cr>", "|");
    check("|a\nb\nc", ":2,3d<cr>", "|a");
    check("|a\nb\nc", ":d<cr>p", "b\n|a\nc");
    check("|a\nb\nc", ":+1d<cr>", "a\n|c");
    check("a\nb\n|c", ":-1d<cr>", "a\n|c");
    check("|a\nb\nc", ":2y<cr>p", "a\n|b\nb\nc");
    check("|a\nb\nc", ":3<cr>:1m$<cr>", "b\nc\n|a");
    check("|a\nb\nc", ":1m0<cr>", "|a\nb\nc");
    check("a\nb\n|c", ":3m0<cr>", "|c\na\nb");
    check("|a\nb\nc", ":1t$<cr>", "a\nb\nc\n|a");
    check("|a\nb\nc", ":1t.<cr>", "a\n|a\nb\nc");
    check("|a\nb", ":2t0<cr>", "|b\na\nb");
    check("|a\nb", ":><cr>", "    |a\nb");
    check("|a\nb", ":%>><cr>", "        |a\n        b");
    check("    |a\n    b", ":%<<cr>", "|a\nb");
    check("|a\nb\nc", ":1,2j<cr>", "a| b\nc");
    check("|a\nb\nc", ":j!<cr>", "a|b\nc");
    check("|a b", ":s/ /-/<cr>", "|a-b");
}

#[test]
fn ex_ranges_with_marks_and_patterns() {
    check("|a\nb\nc\nd", "jmajmb:'a,'bd<cr>", "a\n|d");
    check("|a\nb\nc\nd", ":/c/d<cr>", "a\nb\n|d");
    check("a\nb\nc\n|d", ":?b?d<cr>", "a\n|c\nd");
    check("|a\nb\nc\nd", "Vj<esc>:'<,'>d<cr>", "|c\nd");
    check("|a\nb\nc\nd", "jVj:<c-u>'<,'>d<cr>", "a\n|d");
    check("|a\nb\nc\nd", "Vj:d<cr>", "|c\nd");
    check("|a\nb\nc\nd", ":2;+1d<cr>", "a\n|d");
    check("|a\nb\nc\nd", ":.,+1d<cr>", "|c\nd");
    check("a\nb\nc\n|d", ":.-2,.d<cr>", "|a");
}

#[test]
fn substitute() {
    check("|foo foo", ":s/foo/bar/<cr>", "|bar foo");
    check("|foo foo", ":s/foo/bar/g<cr>", "|bar bar");
    check("|foo\nfoo", ":%s/foo/bar/<cr>", "bar\n|bar");
    check("|a\nb\nc", ":%s/$/;/<cr>", "a;\nb;\n|c;");
    check("|a\nb", ":%s/^/> /<cr>", "> a\n|> b");
    check("|Foo foo", ":s/foo/x/gi<cr>", "|x x");
    check("|Foo foo", ":s/foo/x/g<cr>", "|Foo x");
    check("|foo", ":s/o/0/g<cr>", "|f00");
    check(
        "|john smith",
        ":s/\\(\\w\\+\\) \\(\\w\\+\\)/\\2 \\1/<cr>",
        "|smith john",
    );
    check(
        "|john smith",
        ":s/\\v(\\w+) (\\w+)/\\2, \\1/<cr>",
        "|smith, john",
    );
    check("|abc", ":s/b/[&]/<cr>", "|a[b]c");
    check("|abc", ":s/b/\\&/<cr>", "|a&c");
    check("|abc", ":s/b/\\r/<cr>", "|a\nc");
    check("|a b", ":s/ /\\n/<cr>", "|a\nb");
    check("|a/b", ":s#/#-#<cr>", "|a-b");
    check("|a/b", ":s/\\//-/<cr>", "|a-b");
    check("|aaa", ":s/a/b/<cr>:s<cr>", "|bba");
    check("|aaa", ":s/a/b/<cr>&", "|bba");
    check("|a\na\na", ":s/a/b/<cr>j:&&<cr>", "b\n|b\na");
    check("|a\na\na", ":s/a/b/<cr>:%&<cr>", "b\nb\n|b");
    check("|x", ":s/y/z/<cr>", "|x");
    check("|a b", ":s/a\\|b/X/g<cr>", "|X X");
    check("|ab", ":s/\\(a\\)\\(b\\)/\\u\\1\\U\\2/<cr>", "|AB");
    check("|a\nb\nc\nd", ":2,3s/./x/<cr>", "a\nx\n|x\nd");
    check("|a\nb\nc\nd", ":s/./x/ 2<cr>", "x\n|x\nc\nd");
    check("|foo bar", ":s/\\<b/B/<cr>", "|foo Bar");
    check("|a\nb", ":%s/\\n//<cr>", "|ab");
    check("|a.b", ":s/./x/<cr>", "|x.b");
    check("|a.b", ":s/\\./x/<cr>", "|axb");
}

#[test]
fn substitute_confirm() {
    let mut t = T::new("|a a a");
    t.keys(":s/a/b/gc<cr>");
    t.keys("y");
    t.keys("n");
    t.keys("y");
    assert_eq!(t.text(), "b a b");
    let mut t = T::new("|a a a");
    t.keys(":s/a/b/gc<cr>");
    t.keys("a");
    assert_eq!(t.text(), "b b b");
    let mut t = T::new("|a a a");
    t.keys(":s/a/b/gc<cr>");
    t.keys("yq");
    assert_eq!(t.text(), "b a a");
    let mut t = T::new("|a a a");
    t.keys(":s/a/b/gc<cr>");
    t.keys("l");
    assert_eq!(t.text(), "b a a");
    // one undo step for the whole thing
    let mut t = T::new("|a a a");
    t.keys(":s/a/b/gc<cr>yyy");
    t.keys("u");
    assert_eq!(t.text(), "a a a");
}

#[test]
fn global_and_vglobal() {
    check("|a\nfoo\nb\nfoo", ":g/foo/d<cr>", "a\n|b");
    check("|foo\nb\nfoo\nc", ":g/foo/d<cr>", "b\n|c");
    check("|a\nb\nc", ":v/b/d<cr>", "|b");
    check("|a\nb\nc", ":g!/b/d<cr>", "|b");
    check("|a\nfoo\nb", ":g/foo/s/o/0/g<cr>", "a\n|f00\nb");
    check(
        "|a\nfoo\nb\nfoo",
        ":g/foo/normal Ax<cr>",
        "a\nfoox\nb\nfoo|x",
    );
    check("|a\nb\nc", ":g/./m0<cr>", "|c\nb\na");
    check("|a\nb", ":g/a/t.<cr>", "a\n|a\nb");
    check("|a\nb\nc", ":2,3g/./d<cr>", "|a");
    check("|a\nb\na\nb", ":g/a/+1d<cr>", "a\n|a");
    check("|x\nfoo\nbar", ":g/foo\\|bar/d<cr>", "|x");
    check("|a\nb", ":g/zzz/d<cr>", "|a\nb");
}

#[test]
fn global_is_one_undo_step() {
    let mut t = T::new("|foo\nb\nfoo\nc");
    t.keys(":g/foo/d<cr>");
    assert_eq!(t.text(), "b\nc");
    t.keys("u");
    assert_eq!(t.text(), "foo\nb\nfoo\nc");
}

#[test]
fn normal_command() {
    check("|a\nb\nc", ":%norm A;<cr>", "a;\nb;\nc|;");
    check("|a\nb\nc", ":norm Ax<cr>", "a|x\nb\nc");
    check("|a\nb\nc", ":2,3norm Ix<cr>", "a\nxb\n|xc");
    check("|a\nb", ":%norm dd<cr>", "|");
    check("|ab\nab", ":%norm lx<cr>", "a\n|a");
    let mut t = T::new("|a\nb");
    t.keys(":%norm ihello<lt>esc>x<cr>");
    assert_eq!(t.text(), "hella\nhellb");
    let mut t = T::new("|a\nb");
    t.keys(":%norm Ax<cr>");
    t.keys("u");
    assert_eq!(t.text(), "a\nb");
}

#[test]
fn sort_command() {
    check("|c\na\nb", ":sort<cr>", "|a\nb\nc");
    check("|c\na\nb", ":sort!<cr>", "|c\nb\na");
    check("|b\na\nb", ":sort u<cr>", "|a\nb");
    check("|10\n9\n100", ":sort n<cr>", "|9\n10\n100");
    check("|10\n9\n100", ":sort<cr>", "|10\n100\n9");
    check("|B\na\nC", ":sort i<cr>", "|a\nB\nC");
    check("|B\na\nC", ":sort<cr>", "|B\nC\na");
    check("|c\na\nb\nz", ":1,3sort<cr>", "|a\nb\nc\nz");
}

#[test]
fn ex_file_commands() {
    use crate::HostCmd::*;
    let mut t = T::new("|a");
    t.keys(":w<cr>:q<cr>:q!<cr>:wq<cr>:wa<cr>:qa<cr>");
    assert_eq!(
        t.host.cmds,
        vec![
            Save,
            Close { force: false },
            Close { force: true },
            Save,
            Close { force: false },
            SaveAll,
            QuitAll
        ]
    );
    let mut t = T::new("|a");
    t.keys(":e foo.txt<cr>:sp<cr>:vs<cr>:bn<cr>:bp<cr>");
    assert_eq!(
        t.host.cmds,
        vec![
            Open("foo.txt".into()),
            SplitDown,
            SplitRight,
            NextTab,
            PrevTab
        ]
    );
    let mut t = T::new("|a");
    t.keys(":nosuchcmd<cr>");
    assert!(t.host.messages[0].contains("nosuchcmd"));
    t.keys(":set wrap<cr>");
    assert!(t.host.cmds.contains(&SetWrap(true)));
}

#[test]
fn set_options() {
    let mut t = T::new("|Foo foo");
    t.keys(":set ic<cr>/FOO<cr>");
    assert_eq!(t.render(), "Foo |foo");
    t.keys(":set noic<cr>");
    assert!(!t.sh.opts.ignorecase);
    t.keys(":set ic scs<cr>");
    assert!(t.sh.opts.smartcase);
    t.keys(":noh<cr>");
    assert!(!t.sh.hl_search);
}

#[test]
fn command_line_editing() {
    let mut t = T::new("|a\nb\nc");
    t.keys(":2dx<bs><cr>");
    assert_eq!(t.text(), "a\nc");
    let mut t = T::new("|a\nb\nc");
    t.keys(":zzz<esc>");
    assert_eq!(t.mode(), Mode::Normal);
    assert!(t.vim.cmdline_view().is_none());
    t.keys(":2<c-u>3<cr>");
    assert_eq!(t.render(), "a\nb\n|c");
    t.keys(":<up><cr>");
    assert_eq!(t.render(), "a\nb\n|c");
    let mut t = T::new("|a\nb");
    t.keys(":1d<cr>");
    t.keys(":<up>");
    assert_eq!(t.vim.cmdline_view().unwrap().0, ":1d");
    t.keys("<esc>");
    t.keys(":<bs>");
    assert!(t.vim.cmdline_view().is_none());
    let mut t = T::new("|foo");
    t.keys("yiw:s/<c-r>0/bar/<cr>");
    assert_eq!(t.text(), "bar");
    let mut t = T::new("|foo bar");
    t.keys(":s/<c-r><c-w>/x/<cr>");
    assert_eq!(t.text(), "x bar");
    let mut t = T::new("|a");
    t.keys(":w<left><left><c-b>");
    assert_eq!(t.vim.cmdline_view().unwrap().1, 1);
    let mut t = T::new("|x");
    t.keys(":sort<c-w>");
    assert_eq!(t.vim.cmdline_view().unwrap().0, ":");
}

#[test]
fn search_history_and_register() {
    let mut t = T::new("|foo bar foo");
    t.keys("/foo<cr>");
    assert_eq!(t.sh.regs.last_search, "foo");
    t.keys("/<up><cr>");
    assert_eq!(t.render(), "|foo bar foo");
    t.keys("\":p");
    assert_eq!(t.text().len(), "foo bar foo".len());
    t.keys(":2<cr>");
    assert_eq!(t.sh.regs.last_command, "2");
}

#[test]
fn search_with_operators() {
    check("|foo bar baz", "d/baz<cr>", "|baz");
    check("|foo bar baz", "c/bar<cr>x<esc>", "|xbar baz");
    check("|foo bar baz", "y/baz<cr>$p", "foo bar bazfoo bar| ");
    check("|foo\nbar", "d/bar<cr>", "|bar");
    check("|a b c", "d/c<cr>.", "|c");
}

#[test]
fn search_highlight_state() {
    let mut t = T::new("|foo bar");
    t.keys("/bar<cr>");
    assert!(t.host.search.as_deref().unwrap().contains("bar"));
    t.keys(":noh<cr>");
    assert!(t.host.search.is_none());
    t.keys("*");
    assert!(t.host.search.is_some());
    let mut t = T::new("|Foo");
    t.sh.opts.ignorecase = true;
    t.keys("/foo<cr>");
    assert!(t.host.search.as_deref().unwrap().contains("(?i)"));
}

#[test]
fn mappings_in_insert_mode() {
    let mut t = T::new("|");
    t.sh.maps
        .add(crate::MapMode::Insert, "jk", "<esc>", true, " ");
    t.keys("ia");
    t.keys("jk");
    assert_eq!(t.text(), "a");
    assert_eq!(t.mode(), Mode::Normal);
    // a lone j is inserted once the next key breaks the mapping
    let mut t = T::new("|");
    t.sh.maps
        .add(crate::MapMode::Insert, "jk", "<esc>", true, " ");
    t.keys("ijx");
    assert_eq!(t.text(), "jx");
    assert_eq!(t.mode(), Mode::Insert);
    // and after the timeout
    let mut t = T::new("|");
    t.sh.maps
        .add(crate::MapMode::Insert, "jk", "<esc>", true, " ");
    t.keys("ij");
    assert_eq!(t.text(), "");
    t.timeout();
    assert_eq!(t.text(), "j");
    t.keys("<esc>");
    assert_eq!(t.mode(), Mode::Normal);
}

#[test]
fn mappings_in_normal_mode() {
    let mut t = T::new("|a\nb\nc");
    t.sh.maps
        .add(crate::MapMode::Normal, "<leader>d", ":d<cr>", false, " ");
    t.keys(" d");
    assert_eq!(t.text(), "b\nc");
    let mut t = T::new("|a b");
    t.sh.maps.add(crate::MapMode::Normal, "Q", "dw", true, " ");
    t.keys("Q");
    assert_eq!(t.text(), "b");
    // recursive mappings expand again, noremap ones do not
    let mut t = T::new("|abc");
    t.sh.maps.add(crate::MapMode::Normal, "x", "l", false, " ");
    t.sh.maps.add(crate::MapMode::Normal, "y", "x", false, " ");
    t.keys("y");
    assert_eq!(t.render(), "a|bc");
    let mut t = T::new("|abc");
    t.sh.maps.add(crate::MapMode::Normal, "x", "l", false, " ");
    t.sh.maps.add(crate::MapMode::Normal, "y", "x", true, " ");
    t.keys("y");
    assert_eq!(t.text(), "bc");
}

#[test]
fn mapping_prefix_and_timeout() {
    let mut t = T::new("|a\nb\nc");
    t.sh.maps
        .add(crate::MapMode::Normal, "<leader>w", ":1d<cr>", false, " ");
    t.sh.maps
        .add(crate::MapMode::Normal, "<leader>wa", ":2d<cr>", false, " ");
    t.keys(" w");
    assert_eq!(t.text(), "a\nb\nc");
    t.timeout();
    assert_eq!(t.text(), "b\nc");
    let mut t = T::new("|a\nb\nc");
    t.sh.maps
        .add(crate::MapMode::Normal, "<leader>w", ":1d<cr>", false, " ");
    t.sh.maps
        .add(crate::MapMode::Normal, "<leader>wa", ":2d<cr>", false, " ");
    t.keys(" wa");
    assert_eq!(t.text(), "a\nc");
}

#[test]
fn mapping_to_actions() {
    let mut t = T::new("|a");
    t.sh.maps.add(
        crate::MapMode::Normal,
        "<leader>s",
        "<action>workspace::SplitRight",
        false,
        " ",
    );
    t.keys(" s");
    assert!(
        t.host
            .cmds
            .contains(&crate::HostCmd::Action("workspace::SplitRight".into()))
    );
}

#[test]
fn visual_and_operator_mappings() {
    let mut t = T::new("|abc");
    t.sh.maps.add(crate::MapMode::Visual, "L", "$", true, " ");
    t.keys("vLd");
    assert_eq!(t.text(), "");
    let mut t = T::new("|foo bar");
    t.sh.maps
        .add(crate::MapMode::Operator, "W", "iw", true, " ");
    t.keys("dW");
    assert_eq!(t.text(), " bar");
}

#[test]
fn jump_labels() {
    let mut t = T::new("|ab x ab y ab");
    t.keys("gsab");
    assert_eq!(t.host.labels.len(), 2);
    let first = t.host.labels[1].1.clone();
    t.keys(&first);
    assert_eq!(t.render(), "ab x ab y |ab");
    assert!(t.host.labels.is_empty());
    let mut t = T::new("|ab x ab y ab");
    t.keys("dgsab");
    let second = t.host.labels[0].1.clone();
    t.keys(&second);
    assert_eq!(t.text(), "ab y ab");
    // a single match jumps at once
    check("|x ab y", "gsab", "x |ab y");
    check("|x y", "gsab", "|x y");
    let mut t = T::new("|ab ab ab");
    t.keys("gsab<esc>");
    assert!(t.host.labels.is_empty());
    assert_eq!(t.render(), "|ab ab ab");
}

#[test]
fn escape_and_pending_state() {
    let mut t = T::new("|abc");
    t.keys("d");
    assert_eq!(t.vim.pending_text(), "d");
    t.keys("<esc>");
    assert_eq!(t.vim.pending_text(), "");
    t.keys("2d<esc>x");
    assert_eq!(t.text(), "bc");
    let mut t = T::new("|abc");
    t.keys("dz");
    assert_eq!(t.text(), "abc");
    t.keys("x");
    assert_eq!(t.text(), "bc");
}

#[test]
fn escape_is_left_to_the_editor_when_idle() {
    let mut t = T::new("|abc");
    let out = t.vim.key(&mut t.sh, &mut t.host, crate::Key::esc());
    assert!(!out.handled);
    t.keys("i");
    let out = t.vim.key(&mut t.sh, &mut t.host, crate::Key::esc());
    assert!(out.handled);
}

#[test]
fn unknown_ctrl_keys_pass_through() {
    let mut t = T::new("|abc");
    let out = t.vim.key(&mut t.sh, &mut t.host, crate::Key::ctrl('z'));
    assert!(!out.handled);
    // printable keys are always taken in normal mode
    let out = t.vim.key(&mut t.sh, &mut t.host, crate::Key::ch('Z'));
    assert!(out.handled);
}

#[test]
fn typed_text_in_insert_mode_is_left_to_the_editor() {
    let mut t = T::new("|abc");
    t.keys("i");
    let out = t.vim.key(&mut t.sh, &mut t.host, crate::Key::ch('x'));
    assert!(!out.handled);
}

#[test]
fn multi_cursor_motions_and_operators() {
    check("|ab cd\n|ef gh", "w", "ab |cd\nef |gh");
    check("|ab cd\n|ef gh", "x", "|b cd\n|f gh");
    check("|ab cd\n|ef gh", "dw", "|cd\n|gh");
    check("|ab cd\n|ef gh", "$", "ab c|d\nef g|h");
    check("a|b\nc|d", "ix<esc>", "a|xb\nc|xd");
    check("|ab\n|cd", "Ax<esc>", "ab|x\ncd|x");
    check("|ab\n|cd", "yyp", "ab\n|ab\ncd\n|ab");
    check("|ab\n|cd", "ciwx<esc>", "|x\n|x");
    check("|ab\n|cd", "dd", "|");
    check("|ab\n|cd\nef", "J", "ab| cd\nef");
    check("|a b\n|c d", "ysiw)", "|(a) b\n|(c) d");
}

#[test]
fn multi_cursor_insert_edits_all() {
    let mut t = T::new("|a\n|b");
    t.keys("ix");
    assert_eq!(t.text(), "xa\nxb");
    t.keys("<esc>");
    assert_eq!(t.render(), "|xa\n|xb");
    check("|a\n|b", "A!<esc>", "a|!\nb|!");
    check("|a\n|b", "o1<esc>", "a\n|1\nb\n|1");
}

#[test]
fn external_selection_enters_visual_mode() {
    let mut t = T::new("|abc def");
    t.host.sels = vec![crate::Sel { anchor: 0, head: 3 }];
    t.keys("d");
    assert_eq!(t.text(), " def");
    assert_eq!(t.mode(), Mode::Normal);
    let mut t = T::new("|abc");
    t.host.sels = vec![crate::Sel { anchor: 1, head: 1 }];
    t.keys("x");
    assert_eq!(t.text(), "ac");
}

#[test]
fn external_cursor_is_clamped() {
    let mut t = T::new("|abc");
    t.host.sels = vec![crate::Sel::cursor(3)];
    t.keys("x");
    assert_eq!(t.text(), "ab");
}

#[test]
fn scrolling_commands() {
    let text: String = (0..100).map(|i| format!("{i}\n")).collect();
    let mut t = T::new(&format!("|{text}"));
    t.host.viewport = (0, 19);
    t.keys("<c-d>");
    assert_eq!(t.host.viewport.0, 10);
    assert_eq!(t.host.rope.char_to_line(t.sel().1), 10);
    t.keys("<c-u>");
    assert_eq!(t.host.viewport.0, 0);
    t.keys("<c-f>");
    assert_eq!(t.host.viewport.0, 19);
    t.keys("<c-b>");
    assert_eq!(t.host.viewport.0, 0);
    t.keys("H");
    assert_eq!(t.host.rope.char_to_line(t.sel().1), 0);
    t.keys("L");
    assert_eq!(t.host.rope.char_to_line(t.sel().1), 19);
    t.keys("M");
    assert_eq!(t.host.rope.char_to_line(t.sel().1), 9);
    t.keys("5H");
    assert_eq!(t.host.rope.char_to_line(t.sel().1), 4);
    t.keys("<c-e>");
    assert_eq!(t.host.viewport.0, 1);
}

#[test]
fn window_and_misc_commands() {
    use crate::HostCmd::*;
    let mut t = T::new("|a");
    t.keys("<c-w>v<c-w>s<c-w>l<c-w>c");
    assert_eq!(
        t.host.cmds,
        vec![
            SplitRight,
            SplitDown,
            FocusPane('l'),
            Close { force: false }
        ]
    );
    let mut t = T::new("|a");
    t.keys("gdgDK");
    assert_eq!(t.host.cmds, vec![Definition, Declaration, Hover]);
    let mut t = T::new("|a");
    t.keys("ZZ");
    assert_eq!(t.host.cmds, vec![Save, Close { force: false }]);
    let mut t = T::new("|a");
    t.keys("ZQ");
    assert_eq!(t.host.cmds, vec![Close { force: true }]);
}

#[test]
fn jump_back_falls_back_to_the_editor_stack() {
    let mut t = T::new("|a\nb");
    t.keys("<c-o>");
    assert_eq!(t.host.cmds, vec![crate::HostCmd::NavBack]);
    t.keys("<tab>");
    assert_eq!(t.host.cmds.last(), Some(&crate::HostCmd::NavForward));
}

#[test]
fn format_operator_asks_the_host() {
    let mut t = T::new("|a\nb\nc");
    t.keys("=j");
    assert_eq!(t.host.cmds, vec![crate::HostCmd::Format(0..4)]);
}

#[test]
fn marks_follow_edits() {
    let mut t = T::new("a\n|b\nc");
    t.keys("mx");
    t.keys("ggOnew<esc>");
    t.keys("`x");
    assert_eq!(t.render(), "new\na\n|b\nc");
    let mut t = T::new("a\n|b\nc");
    t.keys("mx");
    t.keys("ggx");
    t.keys("`x");
    assert_eq!(t.render(), "\n|b\nc");
}

#[test]
fn gi_resumes_the_last_insert() {
    check("|a\nb", "Ax<esc>jgiy<esc>", "ax|y\nb");
}

#[test]
fn ctrl_o_in_insert_mode() {
    let mut t = T::new("|abc");
    t.keys("A<c-o>0x");
    assert_eq!(t.text(), "xabc");
    assert_eq!(t.mode(), Mode::Insert);
}

#[test]
fn ctrl_r_in_insert_mode() {
    let mut t = T::new("|foo");
    t.keys("yiwA <c-r>0<esc>");
    assert_eq!(t.text(), "foo foo");
}

#[test]
fn visual_block_dot_and_o() {
    check("|ab\nab", "<c-v>jlo<esc>", "|ab\nab");
    let mut t = T::new("|ab\nab");
    t.keys("<c-v>j");
    assert_eq!(t.host.sels.len(), 2);
    t.keys("l");
    assert_eq!(t.host.sels.len(), 2);
    t.keys("<esc>");
    assert_eq!(t.host.sels.len(), 1);
}

#[test]
fn view_reports_the_mode() {
    use crate::View;
    let mut t = T::new("|abc");
    assert_eq!(t.vim.view(), View::Normal);
    t.keys("d");
    assert_eq!(t.vim.view(), View::OperatorPending);
    t.keys("<esc>i");
    assert_eq!(t.vim.view(), View::Insert);
    t.keys("<esc>R");
    assert_eq!(t.vim.view(), View::Replace);
    t.keys("<esc>v");
    assert_eq!(t.vim.view(), View::Visual);
    t.keys("<esc>V");
    assert_eq!(t.vim.view(), View::VisualLine);
    t.keys("<esc><c-v>");
    assert_eq!(t.vim.view(), View::VisualBlock);
    t.keys("<esc>:");
    assert_eq!(t.vim.view(), View::Command);
}

#[test]
fn carets_in_visual_mode() {
    let mut t = T::new("|abc");
    assert!(t.vim.carets().is_none());
    t.keys("vl");
    assert_eq!(t.vim.carets(), Some(vec![1]));
}

#[test]
fn recording_state() {
    let mut t = T::new("|abc");
    t.keys("qa");
    assert_eq!(t.sh.recording.as_ref().map(|r| r.0), Some('a'));
    t.keys("lq");
    assert!(t.sh.recording.is_none());
    assert_eq!(t.sh.regs.get(Some('a')).unwrap().text, "l");
}

fn fuzz(seed0: u64, rounds: usize, starts: &[&str]) {
    let alphabet: Vec<&str> = vec![
        "h",
        "j",
        "k",
        "l",
        "w",
        "b",
        "e",
        "W",
        "B",
        "E",
        "0",
        "$",
        "^",
        "G",
        "gg",
        "x",
        "X",
        "d",
        "c",
        "y",
        "p",
        "P",
        "u",
        "<c-r>",
        ".",
        "i",
        "a",
        "A",
        "I",
        "o",
        "O",
        "<esc>",
        "v",
        "V",
        "<c-v>",
        "iw",
        "aw",
        "i(",
        "a\"",
        "ip",
        "ap",
        "it",
        "ia",
        "J",
        "~",
        "r",
        "f",
        "t",
        ";",
        ",",
        "%",
        "{",
        "}",
        "(",
        ")",
        "n",
        "N",
        "*",
        "/",
        "<cr>",
        "<bs>",
        "q",
        "a",
        "@",
        "@@",
        "x",
        "y",
        "z",
        "s",
        "S",
        "D",
        "C",
        "Y",
        ">",
        "<",
        "=",
        "gu",
        "gU",
        "g~",
        "<c-a>",
        "<c-x>",
        "m",
        "'",
        "`",
        "ys",
        "cs",
        "ds",
        ":",
        "s/a/b/g<cr>",
        "d<cr>",
        "g/a/d<cr>",
        "(",
        ")",
        "\"",
        "foo",
        " ",
        "2",
        "3",
        "gv",
        "o",
        "<tab>",
        "<c-o>",
        "R",
    ];
    let docs = starts;
    let mut seed: u64 = seed0;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for round in 0..rounds {
        let doc = docs[round % docs.len()];
        let mut t = T::new(doc);
        let mut log = String::new();
        for _ in 0..40 {
            let k = alphabet[(next() % alphabet.len() as u64) as usize];
            log.push_str(k);
            let keys = k.to_string();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                t.keys(&keys);
            }));
            assert!(result.is_ok(), "panic on {log:?} in {doc:?}");
            let len = t.host.rope.len_chars();
            for s in &t.host.sels {
                assert!(
                    s.head <= len && s.anchor <= len,
                    "cursor outside the text after {log:?} in {doc:?}"
                );
            }
            assert!(!t.host.sels.is_empty(), "no cursor after {log:?}");
            if t.mode() == Mode::Normal && !t.vim.once {
                let doc = crate::Doc::new(t.host.rope.clone());
                for s in &t.host.sels {
                    assert_eq!(
                        doc.clamp_cursor(s.head),
                        s.head,
                        "normal mode cursor off the text after {log:?} in {doc_text:?}",
                        doc_text = t.text()
                    );
                }
            }
        }
    }
}

// random typing must never panic or leave the cursor outside the text
#[test]
fn random_key_sequences_keep_the_state_sane() {
    let docs = [
        "|fn main() {\n    let x = (1, 2);\n    foo(\"a\", b);\n}\n",
        "|a b c\n\n  d e\n<p>x</p>\nlast",
        "|",
        "|single",
        "|x\n\n\ny\n",
    ];
    fuzz(0x9e3779b97f4a7c15, 6000, &docs);
    fuzz(0x1234_5678_9abc_def1, 6000, &docs);
}

#[test]
fn random_key_sequences_with_several_cursors() {
    let docs = [
        "|ab cd\n|ef gh\n|ij",
        "a|b\nc|d e\n|f",
        "|one two\n|three\n",
    ];
    fuzz(0xdead_beef_cafe_f00d, 6000, &docs);
}

#[test]
fn tab_completes_command_names() {
    let mut t = T::new("|b\na");
    t.keys(":sor<tab><cr>");
    assert_eq!(t.text(), "a\nb");
}
