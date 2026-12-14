# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project follows
[Semantic Versioning](https://semver.org/).

## [0.2.0] - 2026-12-14

### Added

- Tests for the gate, every route, file names and symlinks, and deleting.

### Changed

- Requires `laravel-rust` 0.3.
- Reading, parsing and searching a log file no longer runs on the threads that serve requests, and
  the parsed file is reused until its size or modified time changes.
- Deleting a file that was written to in the last day empties it instead, so the application's open
  log file isn't unlinked and new entries aren't lost. The response says `"cleared": true`.

### Fixed

- A symbolic link in the logs directory can no longer be read, downloaded or deleted. The list
  already skipped links, but the file routes followed them.

## [0.1.2]

- Requires `laravel-rust` 0.1.1.
