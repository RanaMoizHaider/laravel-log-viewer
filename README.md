# Laravel Log Viewer

A fast, clean log viewer for [Laravel Rust](https://laravel.com/rust/docs) applications. Search, filter, and read the files your `daily` log channel writes, from the browser.

- Browse every log file in your logs directory
- Search entries, with matches highlighted
- Filter by level (`error`, `warning`, `info`, `debug`, `trace`), with live counts
- Expand an entry to see its target, request id, and span context, and copy it
- Newest-first or oldest-first, with pagination
- Optional entry numbers (`#169`) on every row, handy for pointing a teammate at an entry. The setting is remembered in your browser
- Download or delete a log file
- Reads both the `text` and `json` log formats
- A collapsible files sidebar, for more room when you're reading long entries. The setting is remembered in your browser
- Light and dark themes, keyboard friendly (`/` focuses search, `[` toggles the sidebar), works on mobile
- One binary: the UI is embedded, with no Node build and nothing to publish

> **Status:** early. It is built against `laravel-rust 0.3`, which is itself new, so expect the API to move with the framework.

## Requirements

- Rust 1.99 or newer (the framework's own requirement)
- `laravel-rust = "^0.3"`
- A `daily` log channel, so there are files to read (see [Logging](#logging))

## Quick start

**1. Add the crate**

```sh
cargo add laravel-log-viewer
```

**2. Register it.** One line on your application builder:

```rust,ignore
use std::process::ExitCode;

use laravel::Application;
use laravel_log_viewer::LogViewerExt;

fn main() -> ExitCode {
    Application::configure()
        .with_log_viewer()
        .run()
}
```

**3. Write logs to files.** In your `.env`, along with the `APP_ENV` and `APP_KEY` the framework already uses:

```env
APP_ENV=local
LOG_CHANNEL=daily,stderr
```

Start the app and open **`/log-viewer`**. If anything is missing, the page tells you what, so an empty viewer is never a mystery.

The viewer's routes use the framework's `web` middleware group, so your application needs an `APP_KEY`. If you don't have one yet, run `cargo run -- key:generate`.

## Logging

The viewer reads files, so send your logs to one. The `daily` channel writes `storage/logs/laravel.YYYY-MM-DD.log`:

```env
LOG_CHANNEL=daily,stderr
```

or in code:

```rust,ignore
use laravel::config::logging::LogChannel;

.with_config(|config, _| {
    config.logging.channels = vec![LogChannel::stderr(), LogChannel::daily()];
})
```

Both `LOG_FORMAT=text` (the default) and `LOG_FORMAT=json` are understood. A text entry that spans several lines, such as a message containing a newline, is kept together as one entry.

## Access control

By default only the **`local`** environment can open the viewer. Every other environment gets a `403`, so installing the package can never expose your logs by accident.

To allow people in other environments, give the viewer a gate. It runs on every request to the page and the API, and receives the request and the application's config. Use `with_log_viewer_config` *instead of* `with_log_viewer`:

```rust,ignore
use laravel_log_viewer::LogViewerExt;

Application::configure()
    .with_log_viewer_config(|viewer| {
        viewer.gate = |request, app| {
            app.env.is_local() || request.header("x-admin-token") == Some("s3cret")
        };
    })
    .run()
```

Replace the example check with whatever identifies your administrators. Anything you can read from the request works.

The same closure can change any other setting, such as `viewer.path = "/admin/logs".into()`. Fields you don't touch keep their defaults and the `LOG_VIEWER_*` variables below.

## Configuration

| Field            | Environment variable         | Default              | Description                                            |
| ---------------- | ---------------------------- | -------------------- | ------------------------------------------------------ |
| `enabled`        | `LOG_VIEWER_ENABLED`         | `true`               | Set to `false` to register no routes at all.           |
| `path`           | `LOG_VIEWER_PATH`            | `/log-viewer`        | The URL prefix of the page and its API.                |
| `directory`      | `LOG_VIEWER_DIRECTORY`       | the logging `path`   | Where the log files are. Relative paths resolve against the application's base path. |
| `max_file_bytes` | `LOG_VIEWER_MAX_FILE_BYTES`  | `52428800` (50 MB)   | A larger file is read from its end, and the page says so. |
| `allow_delete`   | `LOG_VIEWER_ALLOW_DELETE`    | `true`               | Set to `false` to remove the delete button and refuse deletes. |
| `gate`           | none                         | `local` only         | Who may use the viewer. See [Access control](#access-control). |

## JSON API

The page is a thin client over a small JSON API, under the viewer's path. It sits behind the same gate.

| Method   | Path                          | Description |
| -------- | ----------------------------- | ----------- |
| `GET`    | `/api/files`                  | The log files, newest first, with their size and modified time. |
| `GET`    | `/api/files/{name}`           | Entries of one file. |
| `GET`    | `/api/files/{name}/download`  | The raw file, as a download. |
| `DELETE` | `/api/files/{name}`           | Delete the file. A file written to in the last day is emptied instead, because the application is still logging to it. Needs the CSRF token, like any other write. |

`GET /api/files/{name}` takes these query parameters:

| Parameter   | Default | Description |
| ----------- | ------- | ----------- |
| `search`    | none    | Case-insensitive text to find anywhere in an entry. |
| `levels`    | all     | Comma-separated levels, such as `error,warning`. |
| `direction` | `desc`  | `desc` for newest first, `asc` for oldest first. |
| `page`      | `1`     | The page number. |
| `per_page`  | `25`    | Entries per page, from 1 to 200. |

It answers with the matching entries and the numbers the page needs:

```json
{
  "file": "laravel.2026-11-30.log",
  "total": 10,
  "page": 1,
  "per_page": 25,
  "last_page": 1,
  "truncated": false,
  "levels": { "trace": 0, "debug": 0, "info": 0, "warning": 0, "error": 10 },
  "entries": [
    {
      "index": 80,
      "timestamp": "2026-11-30T18:47:09.577116Z",
      "level": "error",
      "target": "my_app",
      "message": "something broke code=500",
      "context": "request{id=525a… method=GET path=/log route=\"/log\"}",
      "request_id": "525a…",
      "text": "2026-11-30T18:47:09.577116Z ERROR request{…}: my_app: something broke code=500"
    }
  ]
}
```

`levels` counts entries matching the search, ignoring the level filter, so each filter button can show what it would find.

## Security

- **Closed by default.** Outside the `local` environment every route returns `403` until you set a gate.
- **No path traversal.** A file name must be a plain name ending in `.log`, with no directory part. Anything else, such as `../secrets.log`, returns `404`.
- **Log text is never HTML.** The page inserts log content as text only, so a request that logs `<script>` cannot run code in the viewer.
- **Writes are CSRF-protected.** Deleting uses the framework's CSRF check. The page sends the `XSRF-TOKEN` cookie back in the `X-XSRF-TOKEN` header for you.

Logs often contain personal data. Gate the viewer the way you would gate any admin tool, and consider `allow_delete = false` where people should read logs but not remove them.

## Limitations

- It reads the framework's own log lines only. It doesn't parse Nginx, Apache, Horizon, Postgres, or other log types.
- It reads and parses the whole file on every request, with no index. That is fine for normal daily files, but searching a file near the 50 MB limit is slower than it would be with an index.
- The viewer's own requests are logged like any other request, so on a quiet app they can fill the list. Filter by level, or search for what you need.
- Search is a plain substring match, not a regular expression.

## Development

```sh
cargo test
```

The parser has unit tests for the text and JSON formats and for multi-line entries. The UI is a single file at `resources/ui/index.html`, compiled into the crate, so rebuild after changing it.

## License

Released under the [MIT License](https://github.com/RanaMoizHaider/laravel-log-viewer/blob/main/LICENSE).
