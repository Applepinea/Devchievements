//! Replace a file so that a reader sees the old content or the new, never half.

use std::io::Write;
use std::path::Path;

/// Write `contents` beside `path`, then rename it into place.
pub(crate) fn write_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    // Two processes may write at once; each needs its own staging file.
    name.push(format!(".{}.tmp", std::process::id()));
    let staged = path.with_file_name(name);

    let written = std::fs::File::create(&staged)
        .and_then(|mut file| {
            file.write_all(contents)?;
            // Without this a power cut can leave the new name on an empty file.
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&staged, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_write_keeps_the_old_file_and_leaves_no_staging_file() {
        let dir = std::env::temp_dir().join(format!("devch-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("a.json");
        write_atomic(&path, b"one").expect("write");
        write_atomic(&path, b"two").expect("replace");
        assert_eq!(std::fs::read(&path).expect("read"), b"two");

        // A directory cannot be replaced by a file, so the rename fails.
        let taken = dir.join("taken");
        std::fs::create_dir_all(taken.join("x")).expect("dir");
        assert!(write_atomic(&taken, b"three").is_err());
        assert_eq!(std::fs::read_dir(&dir).expect("list").count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
