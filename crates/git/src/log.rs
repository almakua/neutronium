use std::{
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, Sender, channel},
    thread,
};

use git2::{Oid, Repository, Sort};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitInfo {
    pub oid: Oid,
    pub summary: String,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub parents: Vec<Oid>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogOptions {
    // every branch and tag instead of the commits reachable from HEAD
    pub all: bool,
    // only commits touching this path, relative to the workdir
    pub path: Option<String>,
    // matches message, author or the start of the hash
    pub query: String,
}

impl LogOptions {
    // true when commits are skipped, so a lane graph would not connect
    pub fn filtered(&self) -> bool {
        self.path.is_some() || !self.query.trim().is_empty()
    }
}

pub struct Page {
    pub commits: Vec<CommitInfo>,
    // nothing left after these
    pub done: bool,
}

struct Request {
    count: usize,
    reply: Sender<Page>,
}

// walks the history on its own thread, pages are pulled on demand
pub struct LogReader {
    requests: Sender<Request>,
}

impl LogReader {
    pub fn spawn(workdir: PathBuf, options: LogOptions) -> Self {
        let (requests, incoming) = channel::<Request>();
        thread::spawn(move || worker(&workdir, &options, incoming));
        Self { requests }
    }

    // the next `count` matching commits arrive on the receiver
    pub fn request(&self, count: usize) -> Receiver<Page> {
        let (reply, receiver) = channel();
        let _ = self.requests.send(Request { count, reply });
        receiver
    }
}

fn touches(repo: &Repository, commit: &git2::Commit, path: &str) -> bool {
    let mut options = git2::DiffOptions::new();
    options.pathspec(path);
    let Ok(tree) = commit.tree() else {
        return false;
    };
    let changed = |parent: Option<&git2::Tree>, options: &mut git2::DiffOptions| {
        repo.diff_tree_to_tree(parent, Some(&tree), Some(options))
            .map(|d| d.deltas().len() > 0)
            .unwrap_or(false)
    };
    if commit.parent_count() == 0 {
        return changed(None, &mut options);
    }
    // a merge counts only when the path differs from every parent
    commit
        .parents()
        .all(|p| changed(p.tree().ok().as_ref(), &mut options))
}

fn matches(commit: &git2::Commit, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let author = commit.author();
    commit.id().to_string().starts_with(query)
        || commit
            .message()
            .unwrap_or_default()
            .to_lowercase()
            .contains(query)
        || author
            .name()
            .unwrap_or_default()
            .to_lowercase()
            .contains(query)
        || author
            .email()
            .unwrap_or_default()
            .to_lowercase()
            .contains(query)
}

fn worker(workdir: &Path, options: &LogOptions, incoming: Receiver<Request>) {
    let Ok(repo) = Repository::open(workdir) else {
        for request in incoming {
            let _ = request.reply.send(Page {
                commits: Vec::new(),
                done: true,
            });
        }
        return;
    };
    let mut walk = repo.revwalk().ok();
    if let Some(walk) = walk.as_mut() {
        let _ = walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME);
        let _ = walk.push_head();
        if options.all {
            let _ = walk.push_glob("refs/heads/*");
            let _ = walk.push_glob("refs/remotes/*");
            let _ = walk.push_glob("refs/tags/*");
        }
    }
    let query = options.query.trim().to_lowercase();
    let mut finished = walk.is_none();
    for request in incoming {
        let mut commits = Vec::with_capacity(request.count);
        while !finished && commits.len() < request.count {
            let Some(oid) = walk.as_mut().and_then(|w| w.next()) else {
                finished = true;
                break;
            };
            let Ok(oid) = oid else { continue };
            let Ok(commit) = repo.find_commit(oid) else {
                continue;
            };
            if !matches(&commit, &query) {
                continue;
            }
            if let Some(path) = &options.path
                && !touches(&repo, &commit, path)
            {
                continue;
            }
            let author = commit.author();
            commits.push(CommitInfo {
                oid,
                summary: commit.summary().unwrap_or_default().to_string(),
                author: author.name().unwrap_or_default().to_string(),
                email: author.email().unwrap_or_default().to_string(),
                time: author.when().seconds(),
                parents: commit.parent_ids().collect(),
            });
        }
        let _ = request.reply.send(Page {
            commits,
            done: finished,
        });
    }
}

// `2024-03-09 14:05 +0100` for a unix time and the offset it was written in
pub fn format_time(time: i64, offset_minutes: i32) -> String {
    let local = time + i64::from(offset_minutes) * 60;
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    // civil date from days since 1970 (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let sign = if offset_minutes < 0 { '-' } else { '+' };
    let abs = offset_minutes.abs();
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} {sign}{:02}{:02}",
        secs / 3600,
        secs % 3600 / 60,
        abs / 60,
        abs % 60
    )
}

// a short relative date like "3 days ago"
pub fn relative_time(time: i64, now: i64) -> String {
    let delta = (now - time).max(0);
    let (value, unit) = match delta {
        0..=59 => return "just now".into(),
        60..=3599 => (delta / 60, "minute"),
        3600..=86_399 => (delta / 3600, "hour"),
        86_400..=2_591_999 => (delta / 86_400, "day"),
        2_592_000..=31_535_999 => (delta / 2_592_000, "month"),
        _ => (delta / 31_536_000, "year"),
    };
    format!("{value} {unit}{} ago", if value == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_times() {
        assert_eq!(format_time(0, 0), "1970-01-01 00:00 +0000");
        assert_eq!(format_time(1_709_993_100, 60), "2024-03-09 15:05 +0100");
        assert_eq!(format_time(951_782_400, -330), "2000-02-28 18:30 -0530");
        // a leap day
        assert_eq!(format_time(951_782_400, 0), "2000-02-29 00:00 +0000");
    }

    #[test]
    fn relative_times() {
        assert_eq!(relative_time(100, 110), "just now");
        assert_eq!(relative_time(0, 60), "1 minute ago");
        assert_eq!(relative_time(0, 7200), "2 hours ago");
        assert_eq!(relative_time(0, 86_400 * 3), "3 days ago");
        assert_eq!(relative_time(0, 2_592_000 * 2), "2 months ago");
        assert_eq!(relative_time(0, 31_536_000), "1 year ago");
        assert_eq!(relative_time(500, 100), "just now");
    }
}
