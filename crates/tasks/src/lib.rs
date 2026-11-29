mod case;
mod command;
mod detect;
mod failures;
mod matcher;
mod results;
mod task;
mod vars;

#[cfg(test)]
mod fixture;

pub use case::{CaseKind, Lang, TestCase};
pub use command::{
    Framework, RustLoc, RustTarget, Scope, TestRun, build, js_framework, line, locate_rust,
};
pub use detect::{all, all_with, detect_with, is_manifest, load_user, node_runner, parse_user};
pub use failures::{Failure, Report, parse_report};
pub use matcher::{Level, LineLink, Problem, line_links, resolve, scan};
pub use results::{Outcome, Placed, TestResult, parse, place, strip_ansi, target_label};
pub use task::{Matcher, Source, Task, quote};
pub use vars::{VarContext, expand, expand_task};
