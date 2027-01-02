//! Which repository this is: its remote address and its place on disk.

use super::Repository;

impl Repository {
    /// The configured remote address without credentials, preferring `origin`.
    ///
    /// Read from the config file instead of asking `git`: this runs on every commit.
    /// Remotes that only exist through an `include` are therefore not seen.
    pub fn remote_url(&self) -> Option<String> {
        let bytes = std::fs::read(self.common_dir.join("config")).ok()?;
        let remotes = remotes_in(&String::from_utf8_lossy(&bytes));
        remotes
            .iter()
            .find(|(name, _)| name == "origin")
            .or_else(|| remotes.first())
            .map(|(_, url)| without_credentials(url))
    }

    /// The shared git directory, spelled the same way from wherever it is opened:
    /// a subfolder, a linked worktree, a link, or another letter case on Windows.
    pub fn location(&self) -> String {
        self.common_dir
            .canonicalize()
            .unwrap_or_else(|_| self.common_dir.clone())
            .to_string_lossy()
            .to_string()
    }
}

/// Drop `user:token@`: an address may carry a password, and this one gets stored.
fn without_credentials(url: &str) -> String {
    let (scheme, rest) = match url.find("://") {
        Some(at) => url.split_at(at + 3),
        None => ("", url),
    };
    // Only up to the path, which may contain an `@` of its own. Without a scheme the
    // host ends at a colon, and so does the user name of `user:token@host`.
    let host_end = rest.find('/').unwrap_or(rest.len());
    match rest[..host_end].rfind('@') {
        Some(at) => format!("{scheme}{}", &rest[at + 1..]),
        None => url.to_string(),
    }
}

/// Every `[remote "name"]` with its first address, in file order.
fn remotes_in(config: &str) -> Vec<(String, String)> {
    let mut remotes: Vec<(String, String)> = Vec::new();
    let mut current: Option<String> = None;
    for line in config.lines() {
        let line = line.trim();
        if let Some(header) = line.strip_prefix('[') {
            current = remote_name(header);
        } else if let (Some(name), Some((key, value))) = (&current, line.split_once('=')) {
            let known = remotes.iter().any(|(existing, _)| existing == name);
            let url = config_value(value);
            if key.trim().eq_ignore_ascii_case("url") && !known && !url.is_empty() {
                remotes.push((name.clone(), url));
            }
        }
    }
    remotes
}

/// The name in `remote "name"]`, if that is the section.
fn remote_name(header: &str) -> Option<String> {
    let (section, rest) = header.split_once('"')?;
    let (name, _) = rest.rsplit_once('"')?;
    section
        .trim()
        .eq_ignore_ascii_case("remote")
        .then(|| name.replace("\\\"", "\"").replace("\\\\", "\\"))
}

/// A config value without its quotes, escapes and trailing comment.
fn config_value(raw: &str) -> String {
    let mut value = String::new();
    let mut quoted = false;
    let mut chars = raw.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' => value.extend(chars.next()),
            '#' | ';' if !quoted => break,
            _ => value.push(c),
        }
    }
    value.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_never_leave_the_config_file() {
        for (raw, clean) in [
            (
                "https://me:s3cret@github.com/o/r.git",
                "https://github.com/o/r.git",
            ),
            ("https://s3cret@github.com/o/r", "https://github.com/o/r"),
            (
                "https://me:s3@cret@github.com/o/r",
                "https://github.com/o/r",
            ),
            ("me:s3cret@github.com:o/r", "github.com:o/r"),
            ("git@github.com:o/r.git", "github.com:o/r.git"),
            ("ssh://git@host:22/o/a@b.git", "ssh://host:22/o/a@b.git"),
            ("https://github.com/o/r", "https://github.com/o/r"),
            ("../other", "../other"),
        ] {
            assert_eq!(without_credentials(raw), clean);
        }
    }

    #[test]
    fn remotes_are_read_the_way_git_writes_them() {
        let config = "[core]\n\turl = no\n[remote \"up\"]\n\turl = https://a/b # note\n\tfetch = x\n\
                      [branch \"main\"]\n\tremote = up\n[Remote \"origin\"]\n  URL=\"C:\\\\x;y\"\n\turl = second\n";
        assert_eq!(
            remotes_in(config),
            vec![
                ("up".to_string(), "https://a/b".to_string()),
                ("origin".to_string(), "C:\\x;y".to_string()),
            ]
        );
    }
}
