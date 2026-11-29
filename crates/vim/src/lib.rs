// vim style modal editing, free of any ui: the engine drives a `Host` that owns the text
mod cheatsheet;
mod cmdline;
mod doc;
mod engine;
mod ex;
mod host;
mod insert;
mod key;
mod labels;
mod mapping;
mod motion;
mod normal;
mod object;
mod ops;
mod parse;
mod register;
mod search;
mod surround;

#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;

pub use cheatsheet::CHEAT_SHEET;
pub use doc::Doc;
pub use engine::{Cur, Mode, Options, Outcome, Shared, VKind, View, Vim};
pub use ex::command_names;
pub use host::{Host, HostCmd, InsertAction, Scroll, Sel};
pub use key::{Code, Key, Step, parse_keys, parse_steps, to_notation};
pub use mapping::{MapMode, Mappings, Table};
pub use register::{RegKind, Register, Registers};
pub use search::{CaseOpts, all_matches, compile as compile_pattern, highlight_source};
