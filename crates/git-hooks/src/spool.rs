//! Append-only Spool (spec 10.3, 10.4, 10.5, 10.6).
//!
//! # What this is for
//!
//! When the Companion is not running, a Hook event must not be lost and must not
//! slow the commit down. Both constraints are satisfied by a single write to a
//! local file: predictable latency, no daemon, no retry loop inside the Hook.
//!
//! # Format and why each part exists
//!
//! ```text
//! <32-hex checksum> <json payload>\n
//! ```
//!
//! - **One line per record.** The reader needs no other framing.
//! - **Checksum on every record.** Spec 10.4 requires that one damaged record does
//!   not make the whole Spool unreadable. A record whose checksum fails is skipped
//!   and reported, and reading continues.
//! - **Newline terminator.** A record without a trailing newline is either still being
//!   written or was cut short by a crash; it is never silently parsed.
//!
//! # Why every record gets a file of its own
//!
//! Hooks write while the Companion reads, and neither may wait for the other. Records
//! used to be appended to a file that could be read and moved away at any moment, so
//! one that landed in between went away unread: 280 of 300 commits made during a drain
//! were lost. A file that is written once, by one writer, and never appended to again
//! has no such moment, and needs no lock that a stalled process could hold.
//!
//! Helpers installed by an older version still append to one file per process. Those
//! files are read the same way, and a file that grew after it was read stays queued.
//!
//! # What this deliberately does NOT do
//!
//! It never deletes records it has not confirmed were processed. Spec 10.5 forbids
//! clearing unconfirmed events, so consumption moves exactly the files that were read
//! into a `consumed` directory, where [`Spool::prune_consumed`] clears them days later.
//! Files with records nobody could use go to `damaged` instead and are kept.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Default cap on total Spool bytes (spec 10.5: must be bounded, never silently dropped).
pub const DEFAULT_MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Default cap on the number of pending records.
pub const DEFAULT_MAX_RECORDS: usize = 20_000;
/// A record longer than this is rejected as malformed.
pub const MAX_RECORD_BYTES: usize = 64 * 1024;
/// How long a processed file is kept for diagnosis (ADR-0007).
pub const CONSUMED_RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How long a file may look unfinished before that is believed.
///
/// A writer fills its file right after creating it, so a reader can catch the moment in
/// between. Only a file that has stayed that way was cut short by a crash.
const SETTLE_TIME: Duration = Duration::from_secs(10);

/// Why a Spool operation failed.
#[derive(Debug)]
pub enum SpoolError {
    /// A filesystem operation failed.
    Io {
        /// The path involved.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The Spool is at its configured limit.
    ///
    /// Spec 10.5: this must be surfaced to the user, not swallowed.
    Full {
        /// Bytes currently stored.
        bytes: u64,
        /// Records currently stored.
        records: usize,
    },
    /// The payload was too large to be a legitimate record.
    RecordTooLarge(usize),
}

impl std::fmt::Display for SpoolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpoolError::Io { path, source } => {
                write!(f, "spool io error at {}: {source}", path.display())
            }
            SpoolError::Full { bytes, records } => write!(
                f,
                "spool is full ({bytes} bytes, {records} records): events are being refused, not dropped"
            ),
            SpoolError::RecordTooLarge(n) => {
                write!(f, "spool record of {n} bytes exceeds the {MAX_RECORD_BYTES}-byte limit")
            }
        }
    }
}

impl std::error::Error for SpoolError {}

/// A record that survived reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The event id, which is also the idempotency key.
    pub event_id: String,
    /// The raw JSON payload.
    pub payload: String,
}

/// A record that did not survive reading, kept for diagnostics (spec 10.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DamagedRecord {
    /// One-based line number in the file.
    pub line: usize,
    /// Why it was rejected.
    pub reason: String,
    /// A bounded excerpt, for the diagnostics view.
    pub excerpt: String,
}

/// One pending file, exactly as it was when it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpoolFile {
    /// Records that parsed and verified.
    pub records: Vec<Record>,
    /// Records that were skipped, with reasons.
    pub damaged: Vec<DamagedRecord>,
    path: PathBuf,
    /// Bytes read. A longer file holds records nobody has looked at yet.
    len: u64,
    /// Whether the writer is known to be done with it.
    settled: bool,
}

/// The data directory the companion owns, derived the same way everywhere.
///
/// Returns None when LOCALAPPDATA is unset, which means the environment is not a
/// normal user session and the helper should stay quiet.
pub fn default_data_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .map(|base| base.join("devchievements"))
}

/// The Spool directory layout.
#[derive(Debug, Clone)]
pub struct Spool {
    dir: PathBuf,
    max_bytes: u64,
    max_records: usize,
}

impl Spool {
    /// Open (creating if needed) a Spool rooted at `dir`.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, SpoolError> {
        let dir = dir.into();
        fs::create_dir_all(&dir).map_err(|e| SpoolError::Io {
            path: dir.clone(),
            source: e,
        })?;
        let consumed = dir.join("consumed");
        fs::create_dir_all(&consumed).map_err(|e| SpoolError::Io {
            path: consumed.clone(),
            source: e,
        })?;
        Ok(Spool {
            dir,
            max_bytes: DEFAULT_MAX_BYTES,
            max_records: DEFAULT_MAX_RECORDS,
        })
    }

    /// Override the limits (tests use small values; the product uses the defaults).
    pub fn with_limits(mut self, max_bytes: u64, max_records: usize) -> Self {
        self.max_bytes = max_bytes;
        self.max_records = max_records;
        self
    }

    /// The directory holding pending records.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Add one record.
    ///
    /// Builds the line, checks the limits, then performs ONE write into a file only
    /// this call will ever write to.
    pub fn append(&self, event_id: &str, payload: &str) -> Result<(), SpoolError> {
        let line = encode_record(event_id, payload)?;

        let (bytes, records) = self.stats()?;
        if bytes + line.len() as u64 > self.max_bytes || records + 1 > self.max_records {
            return Err(SpoolError::Full { bytes, records });
        }

        let (path, mut file) = self.create_pending()?;
        if let Err(source) = file.write_all(line.as_bytes()) {
            // The caller is told, and half a record would only be reported as damage.
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(SpoolError::Io { path, source });
        }
        // Durability before returning: the Hook's job is to make the event survive,
        // and returning before the bytes are on disk would make that a guess.
        file.sync_all()
            .map_err(|source| SpoolError::Io { path, source })
    }

    /// Create a file no other writer has used or will use.
    ///
    /// The time comes first in the name so that a backlog replays in the order it was
    /// written, whichever processes wrote it.
    fn create_pending(&self) -> Result<(PathBuf, fs::File), SpoolError> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let millis = since_epoch().as_millis();
        loop {
            let n = SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let path = self.dir.join(format!(
                "pending-{millis:013}-{}-{n:06}.spool",
                std::process::id()
            ));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((path, file)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(source) => return Err(SpoolError::Io { path, source }),
            }
        }
    }

    /// Every pending spool file, sorted for deterministic replay order.
    pub fn pending_files(&self) -> Result<Vec<PathBuf>, SpoolError> {
        let mut out: Vec<PathBuf> = self
            .pending_entries()?
            .iter()
            .map(fs::DirEntry::path)
            .collect();
        out.sort();
        Ok(out)
    }

    fn pending_entries(&self) -> Result<Vec<fs::DirEntry>, SpoolError> {
        let entries = fs::read_dir(&self.dir).map_err(|e| SpoolError::Io {
            path: self.dir.clone(),
            source: e,
        })?;
        Ok(entries
            .flatten()
            .filter(|e| e.path().extension().and_then(|e| e.to_str()) == Some("spool"))
            .collect())
    }

    /// Read every pending file, separating damaged records.
    ///
    /// A file that cannot be opened right now (a virus scanner holding it, say) is left
    /// for the next pass, so it cannot hide the others.
    pub fn read_pending(&self) -> Result<Vec<SpoolFile>, SpoolError> {
        Ok(self
            .pending_files()?
            .into_iter()
            .filter_map(read_file)
            .collect())
    }

    /// Move a file whose records were all processed out of the queue.
    ///
    /// Returns `false` and leaves it queued when its writer may not be done with it.
    /// The records are then read again, which ingestion recognises as duplicates.
    ///
    /// Renames rather than truncating, so a crash midway leaves either the old file
    /// or the moved file, never a half-deleted one.
    pub fn consume(&self, file: &SpoolFile) -> Result<bool, SpoolError> {
        self.retire(file, "consumed")
    }

    /// Move a file with unusable records out of the queue, and keep it (spec 10.4).
    ///
    /// Same conditions as [`Self::consume`]; the difference is that nothing cleans up
    /// after it, because these records were never confirmed as processed.
    pub fn set_aside(&self, file: &SpoolFile) -> Result<bool, SpoolError> {
        self.retire(file, "damaged")
    }

    fn retire(&self, file: &SpoolFile, folder: &str) -> Result<bool, SpoolError> {
        let unchanged = fs::metadata(&file.path).is_ok_and(|meta| meta.len() == file.len);
        if !file.settled || !unchanged {
            return Ok(false);
        }
        let dir = self.dir.join(folder);
        fs::create_dir_all(&dir).map_err(|source| SpoolError::Io {
            path: dir.clone(),
            source,
        })?;
        let target = dir.join(format!(
            "{folder}-{}-{}.spool",
            std::process::id(),
            since_epoch().as_nanos()
        ));
        Ok(fs::rename(&file.path, target).is_ok())
    }

    /// Delete processed files that were moved away longer than `age` ago.
    ///
    /// Their events are in the database; what is left here is commit subjects and email
    /// addresses in plain text. The age comes from the name [`Self::consume`] gave the
    /// file, so anything it did not name is not touched.
    pub fn prune_consumed(&self, age: Duration) -> Result<usize, SpoolError> {
        let dir = self.dir.join("consumed");
        let entries = fs::read_dir(&dir).map_err(|source| SpoolError::Io {
            path: dir.clone(),
            source,
        })?;
        let oldest_kept = since_epoch().saturating_sub(age).as_nanos();
        let mut removed = 0;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let consumed_at = name
                .to_str()
                .and_then(|n| n.strip_prefix("consumed-"))
                .and_then(|n| n.strip_suffix(".spool"))
                .and_then(|n| n.rsplit('-').next())
                .and_then(|n| n.parse::<u128>().ok());
            if consumed_at.is_some_and(|at| at < oldest_kept)
                && fs::remove_file(entry.path()).is_ok()
            {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Current byte and record counts across pending files.
    ///
    /// Every Hook asks this before writing, while the Companion may be moving files away,
    /// so a file that has just gone counts as gone rather than as an error.
    pub fn stats(&self) -> Result<(u64, usize), SpoolError> {
        let mut bytes = 0u64;
        let mut records = 0usize;
        for entry in self.pending_entries()? {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            bytes += meta.len();
            let path = entry.path();
            // After months without the Companion there is a file per commit, and opening
            // each of them would make every further commit slower.
            records += if holds_one_record(&path) {
                1
            } else {
                count_records(&path).unwrap_or(0)
            };
        }
        Ok((bytes, records))
    }
}

/// Time since the Unix epoch, for file names and ages.
fn since_epoch() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// Whether the name says [`Spool::append`] wrote it, which puts one record in each file.
///
/// Older helpers named theirs `pending-<pid>.spool` and appended to it.
fn holds_one_record(path: &Path) -> bool {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(|stem| stem.strip_prefix("pending-"))
        .is_some_and(|rest| rest.contains('-'))
}

/// Read one pending file, or `None` when it cannot be read at the moment.
fn read_file(path: PathBuf) -> Option<SpoolFile> {
    let bytes = fs::read(&path).ok()?;
    let mut records = Vec::new();
    let mut damaged = Vec::new();

    for (index, line) in bytes.split(|b| *b == b'\n').enumerate() {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let decoded = std::str::from_utf8(line)
            .map_err(|_| "record is not valid UTF-8".to_string())
            .and_then(decode_record);
        match decoded {
            Ok(record) => records.push(record),
            Err(reason) => damaged.push(DamagedRecord {
                line: index + 1,
                reason,
                excerpt: String::from_utf8_lossy(line).chars().take(120).collect(),
            }),
        }
    }

    let complete = damaged.is_empty() && bytes.ends_with(b"\n");
    let settled = complete || is_older_than(&path, SETTLE_TIME);
    Some(SpoolFile {
        records,
        damaged,
        len: bytes.len() as u64,
        settled,
        path,
    })
}

/// Whether a file was last written longer than `age` ago.
fn is_older_than(path: &Path, age: Duration) -> bool {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|written| written.elapsed().ok())
        .is_some_and(|elapsed| elapsed >= age)
}

/// Count the records in a file that may hold many.
///
/// Fixed-size buffered reads, so a Hook does not allocate a String as large as the file
/// just to enforce the queue limits.
fn count_records(path: &Path) -> std::io::Result<usize> {
    let mut reader = BufReader::new(fs::File::open(path)?);
    let mut records = 0;
    let mut line_has_content = false;
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        for byte in chunk {
            if *byte == b'\n' {
                records += usize::from(line_has_content);
                line_has_content = false;
            } else if !byte.is_ascii_whitespace() {
                line_has_content = true;
            }
        }
        let read = chunk.len();
        reader.consume(read);
    }
    Ok(records + usize::from(line_has_content))
}

/// Encode a record into its on-disk line.
///
/// Exposed so tests and diagnostics can build a line without going through a file.
pub fn encode_record(event_id: &str, payload: &str) -> Result<String, SpoolError> {
    // The payload must already be JSON; validating here means a malformed event is
    // rejected at the source instead of becoming a damaged record later.
    let parsed: serde_json::Value =
        serde_json::from_str(payload).map_err(|_| SpoolError::RecordTooLarge(0))?;
    let event_id_from_payload = parsed
        .get("event_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !event_id_from_payload.is_empty() && event_id_from_payload != event_id {
        // A mismatch means the caller and the payload disagree about identity, which
        // would make deduplication unpredictable. Refuse rather than pick one.
        return Err(SpoolError::RecordTooLarge(0));
    }

    if payload.len() > MAX_RECORD_BYTES {
        return Err(SpoolError::RecordTooLarge(payload.len()));
    }

    let checksum = checksum_of(payload.as_bytes());
    Ok(format!("{checksum} {payload}\n"))
}

/// Parse and verify one line.
pub fn decode_record(line: &str) -> Result<Record, String> {
    let line = line.trim_end_matches(['\r', '\n']);
    let (checksum, payload) = line
        .split_once(' ')
        .ok_or_else(|| "record has no checksum separator".to_string())?;

    if checksum.len() != 32 || !checksum.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("record checksum is not 32 hex characters".to_string());
    }
    if checksum_of(payload.as_bytes()) != checksum {
        return Err("record checksum does not match its payload".to_string());
    }

    let value: serde_json::Value =
        serde_json::from_str(payload).map_err(|e| format!("payload is not JSON: {e}"))?;
    let event_id = value
        .get("event_id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "payload has no event_id".to_string())?;

    Ok(Record {
        event_id: event_id.to_string(),
        payload: payload.to_string(),
    })
}

/// A 128-bit checksum rendered as 32 hex characters.
///
/// Deliberately not a cryptographic hash: this detects torn writes and interleaved
/// appends, not tampering. Using a hash would invite the false impression that the
/// Spool is authenticated; it is a local file owned by the user.
fn checksum_of(bytes: &[u8]) -> String {
    // FNV-1a over two differently-seeded passes, concatenated. Cheap and adequate
    // for detecting corruption in a line we ourselves wrote.
    let mut a: u64 = 0xcbf2_9ce4_8422_2325;
    let mut b: u64 = 0x9e37_79b9_7f4a_7c15;
    for (i, byte) in bytes.iter().enumerate() {
        a ^= u64::from(*byte);
        a = a.wrapping_mul(0x0100_0000_01b3);
        b = b.rotate_left(7) ^ (u64::from(*byte).wrapping_add(i as u64));
        b = b.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{a:016x}{b:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_spool(name: &str) -> Spool {
        let dir = std::env::temp_dir().join(format!("devch-spool-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        Spool::open(&dir).expect("open spool")
    }

    fn payload(id: &str) -> String {
        format!("{{\"event_id\":\"{id}\"}}")
    }

    /// Everything pending, across files.
    fn read(spool: &Spool) -> (Vec<String>, Vec<DamagedRecord>) {
        let mut ids = Vec::new();
        let mut damaged = Vec::new();
        for file in spool.read_pending().expect("read") {
            ids.extend(file.records.into_iter().map(|r| r.event_id));
            damaged.extend(file.damaged);
        }
        (ids, damaged)
    }

    /// Pretend a file was last written a minute ago.
    fn age(path: &Path) {
        fs::File::options()
            .write(true)
            .open(path)
            .and_then(|f| f.set_modified(SystemTime::now() - Duration::from_secs(60)))
            .expect("set the time");
    }

    fn files_in(spool: &Spool, folder: &str) -> usize {
        fs::read_dir(spool.dir().join(folder)).map_or(0, |entries| entries.flatten().count())
    }

    #[test]
    fn a_record_round_trips_through_encode_and_decode() {
        let line = encode_record("evt-1", &payload("evt-1")).expect("encode");
        let record = decode_record(&line).expect("decode");
        assert_eq!(record.event_id, "evt-1");
        assert_eq!(record.payload, payload("evt-1"));
    }

    #[test]
    fn appending_then_reading_returns_the_record() {
        let spool = temp_spool("roundtrip");
        spool.append("evt-1", &payload("evt-1")).expect("append");

        let (ids, damaged) = read(&spool);
        assert_eq!(ids, ["evt-1"]);
        assert!(damaged.is_empty());

        std::fs::remove_dir_all(spool.dir()).ok();
    }

    #[test]
    fn a_backlog_is_read_in_the_order_it_was_written() {
        let spool = temp_spool("order");
        let ids: Vec<String> = (0..12).map(|i| format!("evt-{i}")).collect();
        for id in &ids {
            spool.append(id, &payload(id)).expect("append");
        }
        assert_eq!(read(&spool).0, ids);

        std::fs::remove_dir_all(spool.dir()).ok();
    }

    #[test]
    fn a_corrupted_record_does_not_hide_the_valid_ones() {
        // Spec 10.4: one bad record must not make the whole Spool unreadable.
        let spool = temp_spool("corrupt");
        spool.append("evt-1", &payload("evt-1")).expect("append");

        let path = spool.pending_files().expect("list")[0].clone();
        let mut text = std::fs::read_to_string(&path).expect("read");
        text.push_str("00000000000000000000000000000000 {\"event_id\":\"tampered\"}\n");
        std::fs::write(&path, text).expect("write");

        spool.append("evt-2", &payload("evt-2")).expect("append");

        let (ids, damaged) = read(&spool);
        assert_eq!(ids.len(), 2, "both good records survive");
        assert_eq!(damaged.len(), 1, "the bad line is isolated");
        assert!(damaged[0].reason.contains("checksum"));

        std::fs::remove_dir_all(spool.dir()).ok();
    }

    #[test]
    fn a_truncated_line_is_reported_not_parsed() {
        // A crash mid-write leaves a partial line; guessing at it would be worse.
        let spool = temp_spool("truncated");
        spool.append("evt-1", &payload("evt-1")).expect("append");
        let path = spool.pending_files().expect("list")[0].clone();

        let mut text = std::fs::read_to_string(&path).expect("read");
        text.push_str("deadbeef"); // no separator, no payload
        std::fs::write(&path, text).expect("write");

        let (ids, damaged) = read(&spool);
        assert_eq!(ids.len(), 1);
        assert_eq!(damaged.len(), 1);
        assert!(damaged[0].reason.contains("separator"));

        std::fs::remove_dir_all(spool.dir()).ok();
    }

    #[test]
    fn a_full_spool_refuses_rather_than_drops() {
        // Spec 10.5: reaching the limit must be an explicit error.
        let spool = temp_spool("full").with_limits(120, 100);
        spool
            .append("evt-1", &payload("evt-1"))
            .expect("first fits");

        let mut refused = 0;
        for i in 0..20 {
            let id = format!("evt-x{i}");
            if matches!(
                spool.append(&id, &payload(&id)),
                Err(SpoolError::Full { .. })
            ) {
                refused += 1;
            }
        }
        assert!(refused > 0, "the spool must start refusing once full");

        // Nothing was silently lost: every ACCEPTED record is readable.
        // The first append (evt-1) is not one of the 20 loop iterations, so the
        // expected count is 1 + accepted.
        let (ids, damaged) = read(&spool);
        assert!(
            damaged.is_empty(),
            "refused records must not corrupt the spool"
        );
        assert_eq!(
            ids.len(),
            1 + (20 - refused),
            "every accepted record must remain readable"
        );

        std::fs::remove_dir_all(spool.dir()).ok();
    }

    #[test]
    fn consumers_move_files_instead_of_truncating_them() {
        let spool = temp_spool("consume");
        spool.append("evt-1", &payload("evt-1")).expect("append");

        let files = spool.read_pending().expect("read");
        assert_eq!(files.len(), 1);
        assert!(spool.consume(&files[0]).expect("consume"));
        assert!(
            spool.pending_files().expect("list").is_empty(),
            "pending must be empty after consumption"
        );
        // The bytes still exist under consumed/, which is what makes cleanup safe.
        assert_eq!(files_in(&spool, "consumed"), 1);

        std::fs::remove_dir_all(spool.dir()).ok();
    }

    #[test]
    fn a_record_that_arrives_after_the_read_stays_queued() {
        let spool = temp_spool("late");
        spool.append("evt-1", &payload("evt-1")).expect("append");
        let files = spool.read_pending().expect("read");

        spool.append("evt-2", &payload("evt-2")).expect("append");
        for file in &files {
            assert!(spool.consume(file).expect("consume"));
        }
        assert_eq!(read(&spool).0, ["evt-2"]);

        std::fs::remove_dir_all(spool.dir()).ok();
    }

    #[test]
    fn a_file_an_older_helper_added_to_after_the_read_stays_queued() {
        // Helpers before 1.0 appended to one file per process id, and ids are reused.
        let spool = temp_spool("grew");
        let path = spool.dir().join("pending-4242.spool");
        let line = |id: &str| encode_record(id, &payload(id)).expect("encode");
        fs::write(&path, line("evt-1")).expect("write");
        let files = spool.read_pending().expect("read");

        fs::write(&path, line("evt-1") + &line("evt-2")).expect("grow");
        assert!(!spool.consume(&files[0]).expect("consume"));
        assert_eq!(read(&spool).0, ["evt-1", "evt-2"]);
        assert_eq!(spool.stats().expect("stats").1, 2);

        std::fs::remove_dir_all(spool.dir()).ok();
    }

    #[test]
    fn a_file_its_writer_has_not_filled_yet_is_left_alone() {
        let spool = temp_spool("unfilled");
        let path = spool.dir().join("pending-4242.spool");
        let line = encode_record("evt-1", &payload("evt-1")).expect("encode");

        for so_far in [&line[..0], &line[..20], &line[..line.len() - 1]] {
            fs::write(&path, so_far).expect("write");
            let files = spool.read_pending().expect("read");
            assert!(
                !spool.consume(&files[0]).expect("consume"),
                "{so_far:?} may still be on its way"
            );
        }
        fs::write(&path, &line).expect("finish");
        assert_eq!(read(&spool).0, ["evt-1"]);

        // A writer that died there never comes back, so the file must not stay forever.
        fs::write(&path, "").expect("empty");
        age(&path);
        let files = spool.read_pending().expect("read");
        assert!(spool.consume(&files[0]).expect("consume"));

        std::fs::remove_dir_all(spool.dir()).ok();
    }

    #[test]
    fn bytes_that_are_not_text_do_not_hide_the_other_records() {
        let spool = temp_spool("bytes");
        fs::write(spool.dir().join("pending-1.spool"), b"\xff\xfe\n").expect("write");
        spool.append("evt-1", &payload("evt-1")).expect("append");

        let (ids, damaged) = read(&spool);
        assert_eq!(ids, ["evt-1"]);
        assert_eq!(damaged.len(), 1);

        std::fs::remove_dir_all(spool.dir()).ok();
    }

    #[test]
    fn cleanup_removes_old_processed_files_and_nothing_else() {
        let spool = temp_spool("prune");
        let consumed = spool.dir().join("consumed");
        let days_ago = |days: u64| {
            let at = since_epoch() - Duration::from_secs(days * 24 * 60 * 60);
            consumed.join(format!("consumed-4242-{}.spool", at.as_nanos()))
        };
        for path in [
            days_ago(8),
            days_ago(6),
            consumed.join("notes.txt"),
            consumed.join("consumed-x.spool"),
        ] {
            fs::write(path, "x").expect("write");
        }
        // Damaged records were never confirmed as processed, however old they are.
        fs::write(spool.dir().join("pending-1.spool"), "broken\n").expect("write");
        age(&spool.dir().join("pending-1.spool"));
        let files = spool.read_pending().expect("read");
        assert!(spool.set_aside(&files[0]).expect("set aside"));
        // Nor is anything that is still waiting.
        spool.append("evt-1", &payload("evt-1")).expect("append");

        assert_eq!(spool.prune_consumed(CONSUMED_RETENTION).expect("prune"), 1);
        assert!(!days_ago(8).exists());
        assert_eq!(files_in(&spool, "consumed"), 3);
        assert_eq!(files_in(&spool, "damaged"), 1);
        assert_eq!(read(&spool).0, ["evt-1"]);

        std::fs::remove_dir_all(spool.dir()).ok();
    }

    #[test]
    fn hooks_can_write_while_files_are_being_moved_away() {
        // The limit check looks at every pending file, and one disappearing in the middle
        // of that used to fail the write -- which the Hook has nobody to report to.
        let spool = temp_spool("moving");
        let writers: Vec<_> = (0..4)
            .map(|t| {
                let spool = spool.clone();
                std::thread::spawn(move || {
                    for i in 0..100 {
                        let id = format!("t{t}-{i}");
                        spool.append(&id, &payload(&id)).expect("append");
                    }
                })
            })
            .collect();

        let mut seen = std::collections::BTreeSet::new();
        let mut take = |spool: &Spool| {
            for file in spool.read_pending().expect("read") {
                if spool.consume(&file).expect("consume") {
                    seen.extend(file.records.into_iter().map(|r| r.event_id));
                }
            }
        };
        while writers.iter().any(|w| !w.is_finished()) {
            take(&spool);
        }
        for writer in writers {
            writer.join().expect("every append must succeed");
        }
        take(&spool);
        assert_eq!(seen.len(), 400, "every record is read before it is moved");

        std::fs::remove_dir_all(spool.dir()).ok();
    }

    #[test]
    fn concurrent_appends_do_not_interleave() {
        // Spec 10.6. Real concurrency needs processes; threads sharing the spool
        // already exercise the append path and the line integrity.
        let spool = temp_spool("concurrent");
        let dir = spool.dir().to_path_buf();

        let handles: Vec<_> = (0..8)
            .map(|t| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    let spool = Spool::open(&dir).expect("open");
                    for i in 0..10 {
                        let id = format!("t{t}-{i}");
                        spool.append(&id, &payload(&id)).expect("append");
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().expect("thread");
        }

        let spool = Spool::open(&dir).expect("reopen");
        let (ids, damaged) = read(&spool);
        assert_eq!(damaged.len(), 0, "no interleaved or torn records");
        assert_eq!(ids.len(), 80, "every append survived");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_record_without_an_event_id_is_rejected() {
        assert!(decode_record(&format!("{} {{}}", "0".repeat(32))).is_err());
    }

    #[test]
    fn a_payload_disagreeing_with_its_event_id_is_refused() {
        // Otherwise deduplication would depend on which id won.
        let result = encode_record("evt-a", &payload("evt-b"));
        assert!(result.is_err());
    }

    #[test]
    fn an_oversized_payload_is_refused() {
        let big = format!(
            "{{\"event_id\":\"e\",\"pad\":\"{}\"}}",
            "x".repeat(MAX_RECORD_BYTES)
        );
        assert!(matches!(
            encode_record("e", &big),
            Err(SpoolError::RecordTooLarge(_))
        ));
    }

    #[test]
    fn non_json_payloads_are_refused_at_the_source() {
        assert!(encode_record("e", "not json").is_err());
    }
}
