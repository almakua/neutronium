// real keystrokes through gpui into an editor with vim mode on
use gpui::{AppContext, Entity, Keystroke, Modifiers, TestAppContext, VisualTestContext};
use theme::{Config, Theme};

use crate::{Buffer, Editor, Text};

fn config(vim_mode: bool) -> Config {
    Config {
        vim_mode,
        ..Config::default()
    }
}

fn setup<'a>(
    text: &str,
    config: Config,
    cx: &'a mut TestAppContext,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        cx.set_global(Theme::dark());
        cx.set_global(config);
        crate::actions::init(cx);
    });
    let buffer = cx.update(|cx| cx.new(|_| Buffer::new(Text::with_text(text), None)));
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_buffer(buffer, cx));
    cx.update(|window, cx| {
        let handle = editor.read(cx).focus_handle.clone();
        window.focus(&handle);
    });
    cx.run_until_parked();
    (editor, cx)
}

fn keystroke(key: vim::Key) -> Keystroke {
    let named = |name: &str| (name.to_string(), None, Modifiers::default());
    let (key_name, key_char, mods) = match (key.code, key.ctrl) {
        (vim::Code::Char(c), false) => {
            if c == ' ' {
                (
                    "space".to_string(),
                    Some(" ".to_string()),
                    Modifiers::default(),
                )
            } else {
                (
                    c.to_ascii_lowercase().to_string(),
                    Some(c.to_string()),
                    Modifiers {
                        shift: c.is_ascii_uppercase(),
                        ..Default::default()
                    },
                )
            }
        }
        (vim::Code::Char(c), true) => (
            c.to_string(),
            None,
            Modifiers {
                control: true,
                ..Default::default()
            },
        ),
        (vim::Code::Esc, _) => named("escape"),
        (vim::Code::Enter, _) => named("enter"),
        (vim::Code::Backspace, _) => named("backspace"),
        (vim::Code::Tab, _) => named("tab"),
        (vim::Code::Delete, _) => named("delete"),
        (vim::Code::Up, _) => named("up"),
        (vim::Code::Down, _) => named("down"),
        (vim::Code::Left, _) => named("left"),
        (vim::Code::Right, _) => named("right"),
        (vim::Code::Home, _) => named("home"),
        (vim::Code::End, _) => named("end"),
        (vim::Code::PageUp, _) => named("pageup"),
        (vim::Code::PageDown, _) => named("pagedown"),
    };
    Keystroke {
        key: key_name,
        key_char,
        modifiers: mods,
    }
}

// vim notation (`ciw`, `<esc>`, `<c-v>`) typed one key at a time
fn type_keys(cx: &mut VisualTestContext, keys: &str) {
    for key in vim::parse_keys(keys) {
        let ks = keystroke(key);
        cx.update(|window, cx| {
            window.dispatch_keystroke(ks, cx);
        });
        cx.run_until_parked();
    }
}

fn press(cx: &mut VisualTestContext, keystroke: &str) {
    cx.simulate_keystrokes(keystroke);
}

fn text(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> String {
    editor.read_with(cx, |e, cx| e.content(cx))
}

// the text with `|` at the primary cursor
fn shown(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> String {
    editor.read_with(cx, |e, cx| {
        let t = e.content(cx);
        let head = e.selections.primary().head;
        let mut out: String = t.chars().take(head).collect();
        out.push('|');
        out.extend(t.chars().skip(head));
        out
    })
}

fn mode(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> String {
    editor.read_with(cx, |e, cx| e.vim_status(cx).unwrap_or_default())
}

#[gpui::test]
fn change_inner_word_and_dot_repeat(cx: &mut TestAppContext) {
    let (editor, cx) = setup("foo bar baz", config(true), cx);
    type_keys(cx, "wciwx<esc>");
    assert_eq!(text(&editor, cx), "foo x baz");
    type_keys(cx, "w.");
    assert_eq!(text(&editor, cx), "foo x x");
    assert_eq!(mode(&editor, cx), "NORMAL");
}

#[gpui::test]
fn delete_a_paragraph_and_repeat(cx: &mut TestAppContext) {
    let (editor, cx) = setup("a\nb\n\nc\nd\n\ne\n", config(true), cx);
    type_keys(cx, "dap");
    assert_eq!(text(&editor, cx), "c\nd\n\ne\n");
    type_keys(cx, ".");
    assert_eq!(text(&editor, cx), "e\n");
}

#[gpui::test]
fn change_inside_parentheses(cx: &mut TestAppContext) {
    let (editor, cx) = setup("f(a, b)", config(true), cx);
    type_keys(cx, "fbci(x<esc>");
    assert_eq!(text(&editor, cx), "f(x)");
    assert_eq!(shown(&editor, cx), "f(|x)");
}

#[gpui::test]
fn visual_block_insert(cx: &mut TestAppContext) {
    let (editor, cx) = setup("ab\nab\nab", config(true), cx);
    type_keys(cx, "<c-v>jjIX<esc>");
    assert_eq!(text(&editor, cx), "Xab\nXab\nXab");
    assert_eq!(editor.read_with(cx, |e, _| e.selections.len()), 1);
    type_keys(cx, "gg<c-v>jj$AY<esc>");
    assert_eq!(text(&editor, cx), "XabY\nXabY\nXabY");
}

#[gpui::test]
fn macros_record_and_replay(cx: &mut TestAppContext) {
    let (editor, cx) = setup("a\nb\nc\nd", config(true), cx);
    type_keys(cx, "qqA!<esc>jq");
    assert_eq!(text(&editor, cx), "a!\nb\nc\nd");
    type_keys(cx, "@q@@");
    assert_eq!(text(&editor, cx), "a!\nb!\nc!\nd");
    type_keys(cx, "u");
    assert_eq!(text(&editor, cx), "a!\nb!\nc\nd");
}

#[gpui::test]
fn ex_substitute_global_and_normal(cx: &mut TestAppContext) {
    let (editor, cx) = setup("a1 a2\nfoo\na3", config(true), cx);
    type_keys(cx, ":%s/a/b/g<cr>");
    assert_eq!(text(&editor, cx), "b1 b2\nfoo\nb3");
    type_keys(cx, ":g/foo/d<cr>");
    assert_eq!(text(&editor, cx), "b1 b2\nb3");
    type_keys(cx, ":%norm A;<cr>");
    assert_eq!(text(&editor, cx), "b1 b2;\nb3;");
    // the whole `:g` and `:normal` run is one undo step
    type_keys(cx, "u");
    assert_eq!(text(&editor, cx), "b1 b2\nb3");
    type_keys(cx, "u");
    assert_eq!(text(&editor, cx), "b1 b2\nfoo\nb3");
}

#[gpui::test]
fn surround_commands(cx: &mut TestAppContext) {
    let (editor, cx) = setup("foo bar", config(true), cx);
    type_keys(cx, "ysiw\"");
    assert_eq!(text(&editor, cx), "\"foo\" bar");
    type_keys(cx, "cs\"'");
    assert_eq!(text(&editor, cx), "'foo' bar");
    type_keys(cx, "ds'");
    assert_eq!(text(&editor, cx), "foo bar");
    type_keys(cx, "wviwS)");
    assert_eq!(text(&editor, cx), "foo (bar)");
}

#[gpui::test]
fn jump_labels_move_the_cursor(cx: &mut TestAppContext) {
    let (editor, cx) = setup("ab x ab y ab", config(true), cx);
    type_keys(cx, "gsab");
    let labels = editor.read_with(cx, |e, _| e.vim_labels().to_vec());
    assert_eq!(labels.len(), 2);
    let target = labels[1].clone();
    type_keys(cx, &target.1);
    assert_eq!(
        editor.read_with(cx, |e, _| e.selections.primary().head),
        target.0
    );
    assert!(editor.read_with(cx, |e, _| e.vim_labels().is_empty()));
}

#[gpui::test]
fn insert_mapping_leaves_insert_mode(cx: &mut TestAppContext) {
    let mut c = config(true);
    c.vim.imap.insert("jk".into(), "<esc>".into());
    let (editor, cx) = setup("", c, cx);
    type_keys(cx, "iab");
    type_keys(cx, "jk");
    assert_eq!(text(&editor, cx), "ab");
    assert_eq!(mode(&editor, cx), "NORMAL");
    // a j that is not followed by k stays in the text
    type_keys(cx, "ijx<esc>");
    assert_eq!(text(&editor, cx), "ajxb");
}

#[gpui::test]
fn leader_mappings_and_action_mappings(cx: &mut TestAppContext) {
    let mut c = config(true);
    c.vim.leader = ",".into();
    c.vim.nmap.insert("<leader>d".into(), ":d<cr>".into());
    let (editor, cx) = setup("a\nb\nc", c, cx);
    type_keys(cx, ",d");
    assert_eq!(text(&editor, cx), "b\nc");
    // a mapped palette action runs through the window
    let mut c = config(true);
    c.vim
        .nnoremap
        .insert("<leader>w".into(), "<action>editor::SelectAll".into());
    let (editor, cx) = setup("abc", c, cx);
    type_keys(cx, " w");
    assert_eq!(
        editor.read_with(cx, |e, _| e.selections.primary().range()),
        0..3
    );
}

#[gpui::test]
fn the_mapping_timeout_flushes_a_prefix(cx: &mut TestAppContext) {
    let mut c = config(true);
    c.vim.imap.insert("jk".into(), "<esc>".into());
    c.vim_timeout_ms = 50;
    let (editor, cx) = setup("", c, cx);
    type_keys(cx, "ij");
    assert_eq!(text(&editor, cx), "");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    cx.run_until_parked();
    assert_eq!(text(&editor, cx), "j");
    assert_eq!(mode(&editor, cx), "INSERT");
}

#[gpui::test]
fn cmd_shortcuts_keep_working_in_every_mode(cx: &mut TestAppContext) {
    let (editor, cx) = setup("abc def", config(true), cx);
    press(cx, "cmd-a");
    assert_eq!(
        editor.read_with(cx, |e, _| e.selections.primary().range()),
        0..7
    );
    type_keys(cx, "<esc>");
    // undo through the keymap undoes what vim did
    type_keys(cx, "0x");
    assert_eq!(text(&editor, cx), "bc def");
    press(cx, "cmd-z");
    assert_eq!(text(&editor, cx), "abc def");
    // and in insert mode
    type_keys(cx, "i");
    press(cx, "cmd-a");
    assert_eq!(
        editor.read_with(cx, |e, _| e.selections.primary().range()),
        0..7
    );
}

#[gpui::test]
fn without_vim_mode_nothing_changes(cx: &mut TestAppContext) {
    let (editor, cx) = setup("", config(false), cx);
    type_keys(cx, "dd");
    assert_eq!(text(&editor, cx), "dd");
    assert!(editor.read_with(cx, |e, cx| e.vim_status(cx)).is_none());
    assert!(!editor.read_with(cx, |e, _| e.vim_enabled()));
    type_keys(cx, "<esc>");
    assert_eq!(text(&editor, cx), "dd");
}

#[gpui::test]
fn vim_mode_follows_the_config_live(cx: &mut TestAppContext) {
    let (editor, cx) = setup("abc", config(false), cx);
    type_keys(cx, "x");
    assert_eq!(text(&editor, cx), "xabc");
    cx.update(|_, cx| cx.set_global(config(true)));
    cx.run_until_parked();
    assert!(editor.read_with(cx, |e, _| e.vim_enabled()));
    type_keys(cx, "<esc>0x");
    assert_eq!(text(&editor, cx), "abc");
    cx.update(|_, cx| cx.set_global(config(false)));
    cx.run_until_parked();
    type_keys(cx, "x");
    assert_eq!(text(&editor, cx), "xabc");
}

#[gpui::test]
fn insert_sessions_and_commands_undo_as_one_step(cx: &mut TestAppContext) {
    let (editor, cx) = setup("foo bar", config(true), cx);
    type_keys(cx, "cwhello world<esc>");
    assert_eq!(text(&editor, cx), "hello world bar");
    type_keys(cx, "u");
    assert_eq!(text(&editor, cx), "foo bar");
    type_keys(cx, "<c-r>");
    assert_eq!(text(&editor, cx), "hello world bar");
    // a pause between typed words does not split the step either
    type_keys(cx, "ofirst");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    type_keys(cx, " second<esc>");
    type_keys(cx, "u");
    assert_eq!(text(&editor, cx), "hello world bar");
}

#[gpui::test]
fn dot_repeats_typed_text_from_the_real_input_path(cx: &mut TestAppContext) {
    let (editor, cx) = setup("a\nb\nc", config(true), cx);
    type_keys(cx, "A!!<esc>j.j.");
    assert_eq!(text(&editor, cx), "a!!\nb!!\nc!!");
    type_keys(cx, "ggOnew<esc>");
    assert_eq!(text(&editor, cx), "new\na!!\nb!!\nc!!");
}

#[gpui::test]
fn the_mode_line_and_cursor_state(cx: &mut TestAppContext) {
    let (editor, cx) = setup("abc def", config(true), cx);
    assert_eq!(mode(&editor, cx), "NORMAL");
    type_keys(cx, "d");
    assert_eq!(mode(&editor, cx), "OP d");
    type_keys(cx, "<esc>v");
    assert_eq!(mode(&editor, cx), "VISUAL");
    type_keys(cx, "<esc>V");
    assert_eq!(mode(&editor, cx), "V-LINE");
    type_keys(cx, "<esc>i");
    assert_eq!(mode(&editor, cx), "INSERT");
    type_keys(cx, "<esc>qa");
    assert_eq!(mode(&editor, cx), "NORMAL recording @a");
    type_keys(cx, "q");
    assert_eq!(mode(&editor, cx), "NORMAL");
    type_keys(cx, ":");
    assert_eq!(mode(&editor, cx), "COMMAND");
    assert_eq!(
        editor.read_with(cx, |e, _| e.vim.as_ref().unwrap().cmdline_for_test()),
        Some(":".to_string())
    );
    type_keys(cx, "<esc>");
    // v with a motion draws its caret on the last selected char
    type_keys(cx, "vl");
    assert_eq!(editor.read_with(cx, |e, _| e.vim_carets()), Some(vec![1]));
}

#[gpui::test]
fn multi_cursor_editing_with_vim(cx: &mut TestAppContext) {
    let (editor, cx) = setup("foo foo foo", config(true), cx);
    // cmd-d selects the word and the next occurrence, vim sees a visual selection
    press(cx, "cmd-d");
    press(cx, "cmd-d");
    assert_eq!(editor.read_with(cx, |e, _| e.selections.len()), 2);
    type_keys(cx, "c");
    type_keys(cx, "x<esc>");
    assert_eq!(text(&editor, cx), "x x foo");
    assert_eq!(editor.read_with(cx, |e, _| e.selections.len()), 2);
    // escape with several cursors collapses them
    type_keys(cx, "<esc>");
    assert_eq!(editor.read_with(cx, |e, _| e.selections.len()), 1);
}

#[gpui::test]
fn search_highlights_follow_the_pattern(cx: &mut TestAppContext) {
    let (editor, cx) = setup("foo bar foo", config(true), cx);
    type_keys(cx, "/foo<cr>");
    cx.draw(
        gpui::point(gpui::px(0.), gpui::px(0.)),
        gpui::size(gpui::px(600.), gpui::px(300.)),
        |_, _| editor.clone(),
    );
    let hits = editor.read_with(cx, |e, _| {
        e.vim_matches.as_ref().map(|m| m.matches.ranges.clone())
    });
    assert_eq!(hits, Some(vec![0..3, 8..11]));
    type_keys(cx, ":noh<cr>");
    cx.draw(
        gpui::point(gpui::px(0.), gpui::px(0.)),
        gpui::size(gpui::px(600.), gpui::px(300.)),
        |_, _| editor.clone(),
    );
    assert!(editor.read_with(cx, |e, _| e.vim_matches.is_none()));
}

#[gpui::test]
fn arrows_and_keys_not_owned_by_vim_still_work(cx: &mut TestAppContext) {
    let (editor, cx) = setup("abc\ndef", config(true), cx);
    press(cx, "right");
    assert_eq!(shown(&editor, cx), "a|bc\ndef");
    press(cx, "down");
    assert_eq!(shown(&editor, cx), "abc\nd|ef");
    // insert mode leaves arrows and enter to the editor
    type_keys(cx, "i");
    press(cx, "enter");
    assert_eq!(text(&editor, cx), "abc\nd\nef");
    press(cx, "backspace");
    assert_eq!(text(&editor, cx), "abc\ndef");
}

#[gpui::test]
fn ctrl_keys_unknown_to_vim_reach_the_app(cx: &mut TestAppContext) {
    use std::{cell::Cell, rc::Rc};
    let (editor, cx) = setup("abc", config(true), cx);
    let hit = Rc::new(Cell::new(0));
    cx.update(|_, cx| {
        let hit = hit.clone();
        cx.on_action(move |_: &crate::actions::SelectAll, _| hit.set(hit.get() + 1));
    });
    // ctrl-z is not a vim key in normal mode and has no binding, nothing happens
    type_keys(cx, "<c-z>");
    assert_eq!(text(&editor, cx), "abc");
    // cmd-a is bound, it reaches the editor in normal mode
    press(cx, "cmd-a");
    assert_eq!(
        editor.read_with(cx, |e, _| e.selections.primary().range()),
        0..3
    );
}
