//! Finds and reads the log files in the logs directory.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::parser::{self, Entry};

#[derive(Debug, Clone, Serialize)]
pub struct FileInfo {
    pub name: String,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub modified: u64,
}

/// Every `.log` file in `dir`, most recently modified first. A missing directory has no files.
pub fn list(dir: &Path) -> io::Result<Vec<FileInfo>> {
    let reader = match fs::read_dir(dir) {
        Ok(reader) => reader,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };

    let mut files = Vec::new();

    for item in reader {
        let item = item?;
        let metadata = item.metadata()?;
        let name = item.file_name().to_string_lossy().into_owned();

        if !metadata.is_file() || !is_log_name(&name) {
            continue;
        }

        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |time| time.as_secs());

        files.push(FileInfo {
            name,
            size: metadata.len(),
            modified,
        });
    }

    files.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| b.name.cmp(&a.name))
    });

    Ok(files)
}

/// A plain file name ending in `.log`, with no directory part, so a request can't leave the logs directory.
fn is_log_name(name: &str) -> bool {
    !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
        && Path::new(name)
            .extension()
            .is_some_and(|extension| extension == "log")
}

/// The path of the named log file, or `None` when the name isn't a log file in `dir`.
///
/// A symbolic link is never a log file here, even one that points at a real `.log` file, so a link
/// in the logs directory can't be used to read a file from somewhere else. [`list`] skips links
/// for the same reason.
#[must_use]
pub fn resolve(dir: &Path, name: &str) -> Option<PathBuf> {
    if !is_log_name(name) {
        return None;
    }

    let path = dir.join(name);
    // `symlink_metadata` doesn't follow links, unlike `is_file`.
    fs::symlink_metadata(&path)
        .ok()
        .is_some_and(|metadata| metadata.is_file())
        .then_some(path)
}

/// A file written to within this long is treated as the one the application is still logging to.
const ACTIVE_WITHIN: Duration = Duration::from_secs(24 * 60 * 60);

/// What [`remove`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    /// The file was deleted.
    Deleted,
    /// The file was emptied but kept, because the application is probably still logging to it.
    Cleared,
}

/// Deletes a log file, or empties it when it was written to in the last day.
///
/// The framework's writer keeps today's file open. Deleting it would unlink a file that is still
/// being written to, so new entries would go to a file nobody can see until the log rotates.
/// Truncating keeps the same file, and a writer that appends carries on into it.
pub fn remove(path: &Path) -> io::Result<Removal> {
    let active = fs::metadata(path)?
        .modified()
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_none_or(|age| age < ACTIVE_WITHIN);

    if active {
        fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path)?;
        Ok(Removal::Cleared)
    } else {
        fs::remove_file(path)?;
        Ok(Removal::Deleted)
    }
}

/// A parsed file, with each entry's text lower-cased once so a search doesn't have to.
pub struct Parsed {
    pub entries: Vec<Entry>,
    pub lowercase: Vec<String>,
    pub truncated: bool,
}

/// Which version of which file the cache holds.
#[derive(PartialEq, Eq)]
struct Stamp {
    path: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
    max_bytes: u64,
}

static CACHE: Mutex<Option<(Stamp, Arc<Parsed>)>> = Mutex::new(None);

/// Reads and parses a file, reusing the last result while the file's size and modified time are
/// unchanged. Paging and searching a big file asks for it again on every request, and reading and
/// parsing it is the expensive part.
pub fn load(path: &Path, max_bytes: u64) -> io::Result<Arc<Parsed>> {
    let metadata = fs::metadata(path)?;
    let stamp = Stamp {
        path: path.to_owned(),
        size: metadata.len(),
        modified: metadata.modified().ok(),
        max_bytes,
    };

    if let Some((cached, parsed)) = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        && *cached == stamp
    {
        return Ok(Arc::clone(parsed));
    }

    let (entries, truncated) = read(path, max_bytes)?;
    let lowercase = entries
        .iter()
        .map(|entry| entry.text.to_lowercase())
        .collect();
    let parsed = Arc::new(Parsed {
        entries,
        lowercase,
        truncated,
    });

    *CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((stamp, Arc::clone(&parsed)));

    Ok(parsed)
}

/// Read and parse a log file. A file bigger than `max_bytes` is read from its end, and the second value says so.
pub fn read(path: &Path, max_bytes: u64) -> io::Result<(Vec<Entry>, bool)> {
    let mut file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    let truncated = size > max_bytes;

    if truncated {
        file.seek(SeekFrom::Start(size - max_bytes))?;
    }

    let mut bytes = Vec::new();
    file.take(max_bytes).read_to_end(&mut bytes)?;
    let mut contents = String::from_utf8_lossy(&bytes).into_owned();

    if truncated {
        // The cut almost always lands mid-line, so start at the next whole line.
        if let Some(newline) = contents.find('\n') {
            contents.drain(..=newline);
        }
    }

    Ok((parser::parse(&contents), truncated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_log_names_are_accepted() {
        assert!(is_log_name("laravel.2026-11-30.log"));
        assert!(!is_log_name("../secrets.log"));
        assert!(!is_log_name("a/b.log"));
        assert!(!is_log_name(".hidden.log"));
        assert!(!is_log_name("notes.txt"));
        assert!(!is_log_name("..\\x.log"));
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("log-viewer-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_not_a_log_file() {
        let dir = scratch("symlink");
        let outside = scratch("outside");
        fs::write(
            outside.join("secret.log"),
            "2026-11-30T18:41:33.177Z  INFO a: secret\n",
        )
        .unwrap();
        fs::write(dir.join("real.log"), "x").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.log"), dir.join("linked.log")).unwrap();

        assert!(resolve(&dir, "real.log").is_some());
        assert!(resolve(&dir, "linked.log").is_none());
        assert_eq!(
            list(&dir)
                .unwrap()
                .iter()
                .map(|file| file.name.as_str())
                .collect::<Vec<_>>(),
            ["real.log"]
        );
    }

    #[test]
    fn a_recent_file_is_emptied_and_an_old_one_is_deleted() {
        let dir = scratch("remove");
        let recent = dir.join("today.log");
        let old = dir.join("old.log");
        fs::write(&recent, "entry").unwrap();
        fs::write(&old, "entry").unwrap();
        let long_ago = SystemTime::now() - Duration::from_secs(3 * 24 * 60 * 60);
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();

        assert_eq!(remove(&recent).unwrap(), Removal::Cleared);
        assert!(recent.exists());
        assert_eq!(fs::metadata(&recent).unwrap().len(), 0);

        assert_eq!(remove(&old).unwrap(), Removal::Deleted);
        assert!(!old.exists());
    }

    #[test]
    fn a_changed_file_is_read_again() {
        let dir = scratch("cache");
        let path = dir.join("app.log");
        fs::write(&path, "2026-11-30T18:41:33.177Z  INFO a: one\n").unwrap();
        let first = load(&path, 1 << 20).unwrap();
        assert!(
            Arc::ptr_eq(&first, &load(&path, 1 << 20).unwrap()),
            "unchanged: the same parse is reused"
        );

        fs::write(
            &path,
            "2026-11-30T18:41:33.177Z  INFO a: one\n2026-11-30T18:41:34.177Z  INFO a: two\n",
        )
        .unwrap();
        assert_eq!(load(&path, 1 << 20).unwrap().entries.len(), 2);
    }
}
