mod cli;
mod diff;
mod graph;
mod log;
mod ops;
mod repo;
mod status;
#[cfg(test)]
mod tests;

pub use cli::{run, run_streaming};
pub use diff::{
    DiffLine, Hunk, Item, LineKind, Row, RowKind, diff_texts, hunk_patch, hunk_positions, layout,
    side_by_side, split_lines, unified, word_diff,
};
pub use git2::Oid;
pub use graph::{GraphBuilder, GraphRow, Lane};
pub use log::{CommitInfo, LogOptions, LogReader, Page, format_time, relative_time};
pub use ops::*;
pub use repo::{
    BranchInfo, CommitDetail, DiffMode, FileChange, FileDiff, HeadInfo, RefKind, RefLabel, Repo,
};
pub use status::{Change, RepoStatus, Status, StatusEntry, find_repo_root, read_status};
