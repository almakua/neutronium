use std::ops::Range;

use ropey::Rope;

// a selection as the editor keeps it: half open, head is where the caret is
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sel {
    pub anchor: usize,
    pub head: usize,
}

impl Sel {
    pub fn cursor(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scroll {
    // lines the view moves by, negative scrolls up
    By(isize),
    // put the cursor line in the middle, at the top or at the bottom
    Center,
    Top,
    Bottom,
}

// things that happen outside the text: the host maps them to actions and requests
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostCmd {
    Save,
    SaveAll,
    // close the tab, discarding changes when forced
    Close { force: bool },
    QuitAll,
    Open(String),
    SplitRight,
    SplitDown,
    NextTab,
    PrevTab,
    Definition,
    Declaration,
    Hover,
    NavBack,
    NavForward,
    // `h j k l` of ctrl-w
    FocusPane(char),
    SetWrap(bool),
    // format the range with the language server
    Format(Range<usize>),
    // a palette action by registered name
    Action(String),
    // stop the completion popup and snippet tab stops
    DismissPopups,
    // cheat sheet and similar help text
    Message(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InsertAction {
    Backspace,
    DeleteWordBack,
    DeleteLineBack,
    Newline,
    Indent,
    Outdent,
}

// the editor side of the engine
pub trait Host {
    fn text(&self) -> Rope;
    fn version(&self) -> u64;
    fn selections(&self) -> (Vec<Sel>, usize);
    fn set_selections(&mut self, sels: Vec<Sel>, primary: usize);
    // one transaction, sorted non overlapping edits, `after` in post edit coordinates
    fn edit(&mut self, edits: Vec<(Range<usize>, String)>, after: Vec<Sel>, primary: usize);
    // typed text at every cursor, with the editor's auto pairs when asked, and the edits it made
    fn insert_text(&mut self, text: &str, pairs: bool) -> Vec<(Range<usize>, String)>;
    fn insert_action(&mut self, action: InsertAction) -> Vec<(Range<usize>, String)>;
    // edits made until `end_group` are one undo step
    fn begin_group(&mut self);
    fn end_group(&mut self);
    fn undo(&mut self) -> bool;
    fn redo(&mut self) -> bool;
    fn clipboard(&mut self) -> Option<String>;
    fn set_clipboard(&mut self, text: &str);
    // first and last line fully shown
    fn viewport(&self) -> (usize, usize);
    fn scroll(&mut self, how: Scroll);
    // soft wrap aware vertical move: the new offset and goal column
    fn move_rows(&mut self, from: usize, goal: Option<usize>, rows: isize) -> (usize, usize);
    fn command(&mut self, cmd: HostCmd) -> bool;
    // highlight every match of the regex, none to clear
    fn set_search(&mut self, regex: Option<String>);
    fn set_labels(&mut self, labels: Vec<(usize, String)>);
    // true while a completion popup is open, escape then closes it first
    fn popup_open(&self) -> bool {
        false
    }
    fn working_dir(&self) -> Option<std::path::PathBuf>;
    fn file_name(&self) -> Option<String>;
    fn tab_width(&self) -> usize {
        4
    }
}
