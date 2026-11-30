//! Finds and reads the log files in the logs directory.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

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

        files.push(FileInfo { name, size: metadata.len(), modified });
    }

    files.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.name.cmp(&a.name)));

    Ok(files)
}

/// A plain file name ending in `.log`, with no directory part, so a request can't leave the logs directory.
fn is_log_name(name: &str) -> bool {
    !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
        && Path::new(name).extension().is_some_and(|extension| extension == "log")
}

/// The path of the named log file, or `None` when the name isn't a log file in `dir`.
#[must_use]
pub fn resolve(dir: &Path, name: &str) -> Option<PathBuf> {
    if !is_log_name(name) {
        return None;
    }

    let path = dir.join(name);
    path.is_file().then_some(path)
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
}
