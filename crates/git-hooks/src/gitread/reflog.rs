//! What the last Git command did to HEAD, and whether a rebase is under way.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use super::Repository;

/// The last entry of HEAD's reflog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadMove {
    /// HEAD before.
    pub old: String,
    /// HEAD after.
    pub new: String,
    /// What moved it, without the commit subject: `commit`, `commit (amend)`,
    /// `rebase (pick)`.
    pub action: String,
}

/// Longer than any line Git writes: two ids, a name, a date and a subject.
const TAIL_BYTES: u64 = 16 * 1024;

impl Repository {
    /// The last HEAD move, or `None` when the reflog is off or unreadable.
    pub fn last_head_move(&self) -> Option<HeadMove> {
        let mut file = File::open(self.git_dir.join("logs").join("HEAD")).ok()?;
        let length = file.metadata().ok()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(TAIL_BYTES)))
            .ok()?;
        let mut tail = Vec::new();
        file.take(TAIL_BYTES).read_to_end(&mut tail).ok()?;
        parse_line(String::from_utf8_lossy(&tail).lines().last()?)
    }

    /// Whether the commit HEAD points at was made by a rebase still in progress.
    pub fn is_rebasing(&self) -> bool {
        ["rebase-merge", "rebase-apply"]
            .iter()
            .any(|name| self.git_dir.join(name).is_dir())
    }
}

/// `<old> <new> <name> <email> <time> <zone>\t<action>: <subject>`
fn parse_line(line: &str) -> Option<HeadMove> {
    let (who, message) = line.split_once('\t')?;
    let mut fields = who.split(' ');
    let (old, new) = (fields.next()?, fields.next()?);
    if !super::is_oid(old) || !super::is_oid(new) {
        return None;
    }
    Some(HeadMove {
        old: old.to_string(),
        new: new.to_string(),
        action: message
            .split_once(": ")
            .map_or(message, |(action, _)| action)
            .to_string(),
    })
}

/// The `<old> <new>` lines Git gives `post-rewrite`.
pub fn parse_rewrites(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let mut ids = line.split_whitespace();
            let (old, new) = (ids.next()?, ids.next()?);
            (old != new && super::is_oid(old) && super::is_oid(new))
                .then(|| (old.to_string(), new.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reflog_line_gives_ids_and_action_without_the_subject() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let line = format!("{a} {b} A B <a@b> 1700000000 +0800\tcommit (amend): fix: parser");
        let moved = parse_line(&line).expect("parses");
        assert_eq!((moved.old, moved.new), (a, b));
        assert_eq!(moved.action, "commit (amend)");
        assert_eq!(parse_line("garbage"), None);
    }

    #[test]
    fn rewrite_lines_that_are_damaged_or_change_nothing_are_ignored() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let text = format!("{a} {b}\n{a} {a}\nshort {b}\n\n{b} {a} extra\n");
        assert_eq!(parse_rewrites(&text), vec![(a.clone(), b.clone()), (b, a)]);
    }
}
