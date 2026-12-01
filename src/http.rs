//! The viewer's page and JSON API.

use std::path::PathBuf;

use laravel::config::Section;
use laravel::config::app::App;
use laravel::config::logging::{Destination, Logging};
use laravel::http::{File, Json, Next, Request, Response, middleware};
use laravel::routing::{Params, Router};
use laravel::view::Html;
use serde_json::{Value, json};

use crate::LogViewerConfig;
use crate::files;
use crate::parser::LEVELS;

const PAGE: &str = include_str!("../resources/ui/index.html");

pub fn routes(route: &mut Router, base: &str) {
    route.prefix(base).middleware(authorize).group(|route| {
        route.get("/", page);
        route.get("/api/files", list_files);
        route.get("/api/files/{name}", show_file);
        route.get("/api/files/{name}/download", download);
        route.delete("/api/files/{name}", delete);
    });
}

#[middleware]
async fn authorize(
    config: Section<LogViewerConfig>,
    app: Section<App>,
    request: Request,
    next: Next,
) -> laravel::Result<Response> {
    laravel::abort_unless((config.gate)(&request, &app), 403)?;

    Ok(next.run(request).await)
}

fn directory(config: &LogViewerConfig, app: &App, logging: &Logging) -> PathBuf {
    let directory = config
        .directory
        .clone()
        .unwrap_or_else(|| logging.path.clone());

    if directory.is_relative() {
        app.base_path.join(directory)
    } else {
        directory
    }
}

async fn page(config: Section<LogViewerConfig>) -> Html {
    let base = format!("/{}", config.path.trim_matches('/'));

    Html::raw(PAGE.replace("__BASE__", &base))
}

async fn list_files(
    config: Section<LogViewerConfig>,
    app: Section<App>,
    logging: Section<Logging>,
) -> laravel::Result<Json<Value>> {
    let directory = directory(&config, &app, &logging);
    let files = files::list(&directory)?;
    let daily_channel = logging
        .channels
        .iter()
        .any(|channel| channel.destination == Destination::Daily);

    Ok(Json(json!({
        "files": files,
        "can_delete": config.allow_delete,
        "daily_channel": daily_channel,
        "directory": directory.canonicalize().unwrap_or(directory).display().to_string(),
    })))
}

fn param(request: &Request, key: &str) -> Option<String> {
    url::form_urlencoded::parse(request.uri().query()?.as_bytes())
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

async fn show_file(
    Params(name): Params<String>,
    config: Section<LogViewerConfig>,
    app: Section<App>,
    logging: Section<Logging>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    let path = files::resolve(&directory(&config, &app, &logging), &name)
        .ok_or_else(|| laravel::abort_with(404, "No such log file"))?;
    let max_bytes = config.max_file_bytes;

    let query = Query {
        search: param(&request, "search").unwrap_or_default().to_lowercase(),
        levels: param(&request, "levels")
            .unwrap_or_default()
            .split(',')
            .filter(|level| LEVELS.contains(level))
            .map(str::to_owned)
            .collect(),
        newest_first: param(&request, "direction").as_deref() != Some("asc"),
        per_page: param(&request, "per_page")
            .and_then(|value| value.parse().ok())
            .unwrap_or(25)
            .clamp(1, 200),
        page: param(&request, "page")
            .and_then(|value| value.parse().ok())
            .unwrap_or(1)
            .max(1),
    };

    // Reading, parsing and searching a big file is blocking work, so it must not run on the
    // threads that serve every other request.
    let body = laravel::task::spawn_blocking(move || -> laravel::Result<Value> {
        let parsed = files::load(&path, max_bytes)?;

        Ok(query.run(&name, &parsed))
    })
    .await??;

    Ok(Json(body))
}

/// What the page asked for.
struct Query {
    /// Lower-cased.
    search: String,
    levels: Vec<String>,
    newest_first: bool,
    per_page: usize,
    page: usize,
}

impl Query {
    fn run(&self, name: &str, parsed: &files::Parsed) -> Value {
        // Counts ignore the level filter, so the level buttons show what each would find.
        let searched: Vec<_> = parsed
            .entries
            .iter()
            .zip(&parsed.lowercase)
            .filter(|(_, lowercase)| self.search.is_empty() || lowercase.contains(&self.search))
            .map(|(entry, _)| entry)
            .collect();

        let mut counts = serde_json::Map::new();
        for level in LEVELS {
            counts.insert(
                level.to_owned(),
                json!(searched.iter().filter(|entry| entry.level == level).count()),
            );
        }

        let mut matching: Vec<_> = searched
            .into_iter()
            .filter(|entry| self.levels.is_empty() || self.levels.contains(&entry.level))
            .collect();

        if self.newest_first {
            matching.reverse();
        }

        let total = matching.len();
        let last_page = total.div_ceil(self.per_page).max(1);
        let page = self.page.min(last_page);
        let shown: Vec<_> = matching
            .into_iter()
            .skip((page - 1) * self.per_page)
            .take(self.per_page)
            .collect();

        json!({
            "file": name,
            "total": total,
            "page": page,
            "per_page": self.per_page,
            "last_page": last_page,
            "truncated": parsed.truncated,
            "levels": counts,
            "entries": shown,
        })
    }
}

async fn download(
    Params(name): Params<String>,
    config: Section<LogViewerConfig>,
    app: Section<App>,
    logging: Section<Logging>,
) -> laravel::Result<File> {
    let path = files::resolve(&directory(&config, &app, &logging), &name)
        .ok_or_else(|| laravel::abort_with(404, "No such log file"))?;

    Ok(File::download(path).name(name))
}

async fn delete(
    Params(name): Params<String>,
    config: Section<LogViewerConfig>,
    app: Section<App>,
    logging: Section<Logging>,
) -> laravel::Result<Json<Value>> {
    laravel::abort_unless(config.allow_delete, 403)?;

    let path = files::resolve(&directory(&config, &app, &logging), &name)
        .ok_or_else(|| laravel::abort_with(404, "No such log file"))?;
    let removal = laravel::task::spawn_blocking(move || files::remove(&path)).await??;

    // `deleted` stays for older pages. `cleared` says the file was kept, because it is still in use.
    Ok(Json(json!({
        "deleted": name,
        "cleared": removal == files::Removal::Cleared,
    })))
}
