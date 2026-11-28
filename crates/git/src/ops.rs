use std::path::Path;

use crate::cli::{run, run_streaming};

type Done = Result<(), String>;

fn unit(result: Result<String, String>) -> Done {
    result.map(|_| ())
}

pub fn stage(workdir: &Path, paths: &[String]) -> Done {
    if paths.is_empty() {
        return Ok(());
    }
    let mut args = vec!["add", "-A", "--"];
    args.extend(paths.iter().map(String::as_str));
    unit(run(workdir, &args, None))
}

pub fn unstage(workdir: &Path, paths: &[String]) -> Done {
    if paths.is_empty() {
        return Ok(());
    }
    let mut args = vec!["reset", "-q", "--"];
    args.extend(paths.iter().map(String::as_str));
    unit(run(workdir, &args, None))
}

pub fn stage_all(workdir: &Path) -> Done {
    unit(run(workdir, &["add", "-A"], None))
}

pub fn unstage_all(workdir: &Path) -> Done {
    unit(run(workdir, &["reset", "-q"], None))
}

// throws away working tree changes of a file, untracked files are deleted
pub fn discard(workdir: &Path, path: &str, untracked: bool) -> Done {
    if untracked {
        unit(run(workdir, &["clean", "-f", "-d", "--", path], None))
    } else {
        unit(run(workdir, &["checkout", "--", path], None))
    }
}

// the message goes through stdin so hooks and signing behave as in a terminal
pub fn commit(workdir: &Path, message: &str, amend: bool) -> Result<String, String> {
    let mut args = vec!["commit", "-F", "-"];
    if amend {
        args.push("--amend");
    }
    run(workdir, &args, Some(message))
}

// the message of HEAD, for amending
pub fn last_message(workdir: &Path) -> Option<String> {
    run(workdir, &["log", "-1", "--format=%B"], None)
        .ok()
        .map(|text| text.trim_end().to_string())
}

// applies a patch of zero context hunks to the index, the working tree, or reverses it
pub fn apply_patch(workdir: &Path, patch: &str, cached: bool, reverse: bool) -> Done {
    let mut args = vec!["apply", "--unidiff-zero", "--whitespace=nowarn"];
    if cached {
        args.push("--cached");
    }
    if reverse {
        args.push("--reverse");
    }
    args.push("-");
    unit(run(workdir, &args, Some(patch)))
}

pub fn checkout(workdir: &Path, branch: &str, remote: bool) -> Done {
    if remote {
        unit(run(workdir, &["checkout", "--track", branch], None))
    } else {
        unit(run(workdir, &["checkout", branch], None))
    }
}

pub fn create_branch(workdir: &Path, name: &str) -> Done {
    unit(run(workdir, &["checkout", "-b", name], None))
}

pub fn rename_branch(workdir: &Path, old: &str, new: &str) -> Done {
    unit(run(workdir, &["branch", "-m", old, new], None))
}

pub fn delete_branch(workdir: &Path, name: &str, force: bool) -> Done {
    let flag = if force { "-D" } else { "-d" };
    unit(run(workdir, &["branch", flag, name], None))
}

pub fn fetch(workdir: &Path, progress: impl FnMut(&str)) -> Done {
    unit(run_streaming(
        workdir,
        &["fetch", "--all", "--prune"],
        progress,
    ))
}

pub fn pull(workdir: &Path, progress: impl FnMut(&str)) -> Done {
    unit(run_streaming(workdir, &["pull"], progress))
}

// a branch without an upstream is published to origin and tracked
pub fn push(workdir: &Path, branch: &str, has_upstream: bool, progress: impl FnMut(&str)) -> Done {
    let args: Vec<&str> = if has_upstream {
        vec!["push", "--progress"]
    } else {
        vec!["push", "--progress", "-u", "origin", branch]
    };
    unit(run_streaming(workdir, &args, progress))
}
