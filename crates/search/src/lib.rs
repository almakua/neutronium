mod files;
mod fuzzy;
mod grep;
mod location;
mod replace;

pub use files::{FileEntry, FileHit, FileIndex, match_files};
pub use fuzzy::{Ranked, rank_strings};
pub use grep::{FileMatches, LineMatch, MAX_MATCHES, Query, Summary, build_regex, search};
pub use location::{Location, parse_goto, parse_location};
pub use replace::{Edit, Replacer, char_edits};
