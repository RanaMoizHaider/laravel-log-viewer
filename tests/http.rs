//! The viewer through real requests: who gets in, what each route returns, and what a file name
//! can and can't reach.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use laravel::Application;
use laravel::config::Env;
use laravel::testing::{MakesHttpRequests, TestResponse};
use laravel_log_viewer::{LogViewerConfig, LogViewerExt};
use serde_json::Value;

/// A throwaway key, so the web middleware can encrypt cookies.
const KEY: &str = "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

const LINES: &str = "\
2026-11-30T18:41:33.177Z  INFO app: first started
2026-11-30T18:41:34.177Z  WARN app: second looks odd
2026-11-30T18:41:35.177Z ERROR app: third broke
continued on a second line
2026-11-30T18:41:36.177Z  INFO app: fourth recovered
";

/// A fresh logs directory with a `laravel.log` file in it.
fn logs() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "log-viewer-http-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("laravel.log"), LINES).unwrap();
    dir
}

fn env(environment: &str, dir: &Path, delete: bool) -> Env {
    Env::from_iter([
        ("APP_ENV", environment),
        ("APP_KEY", KEY),
        ("LOG_VIEWER_DIRECTORY", dir.to_str().unwrap()),
        (
            "LOG_VIEWER_ALLOW_DELETE",
            if delete { "true" } else { "false" },
        ),
    ])
}

fn app(environment: &str, dir: &Path, delete: bool) -> Application {
    Application::configure()
        .replace_env(env(environment, dir, delete))
        .with_log_viewer()
        .create()
}

async fn get(app: &Application, uri: &str) -> TestResponse {
    app.get(uri).header("accept", "application/json").await
}

async fn delete(app: &Application, uri: &str) -> TestResponse {
    app.delete(uri).header("accept", "application/json").await
}

fn old(path: &Path) {
    let long_ago = SystemTime::now() - Duration::from_secs(3 * 24 * 60 * 60);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
}

// ---------------------------------------------------------------------------- the gate

#[tokio::test]
async fn outside_the_local_environment_every_route_is_forbidden() {
    let dir = logs();
    let app = app("production", &dir, true);

    for uri in [
        "/log-viewer",
        "/log-viewer/api/files",
        "/log-viewer/api/files/laravel.log",
        "/log-viewer/api/files/laravel.log/download",
    ] {
        get(&app, uri).await.assert_status(403);
    }
    delete(&app, "/log-viewer/api/files/laravel.log")
        .await
        .assert_status(403);

    assert_eq!(
        fs::read_to_string(dir.join("laravel.log")).unwrap(),
        LINES,
        "a forbidden delete changes nothing"
    );
}

#[tokio::test]
async fn the_local_environment_is_let_in() {
    let app = app("local", &logs(), true);

    get(&app, "/log-viewer").await.assert_ok();
    get(&app, "/log-viewer/api/files").await.assert_ok();
}

#[tokio::test]
async fn a_custom_gate_replaces_the_default() {
    let dir = logs();
    let app = Application::configure()
        .replace_env(env("production", &dir, true))
        .with_log_viewer_config(|viewer: &mut LogViewerConfig| {
            viewer.gate = |request, _app| request.header("x-admin") == Some("yes");
        })
        .create();

    get(&app, "/log-viewer/api/files").await.assert_status(403);
    app.get("/log-viewer/api/files")
        .header("x-admin", "yes")
        .await
        .assert_ok();
    app.get("/log-viewer/api/files")
        .header("x-admin", "no")
        .await
        .assert_status(403);
}

#[tokio::test]
async fn a_disabled_viewer_registers_nothing() {
    let dir = logs();
    let env = Env::from_iter([
        ("APP_ENV", "local"),
        ("APP_KEY", KEY),
        ("LOG_VIEWER_DIRECTORY", dir.to_str().unwrap()),
        ("LOG_VIEWER_ENABLED", "false"),
    ]);
    let app = Application::configure()
        .replace_env(env)
        .with_log_viewer()
        .create();

    get(&app, "/log-viewer/api/files").await.assert_status(404);
}

#[tokio::test]
async fn the_path_can_be_changed() {
    let dir = logs();
    let env = Env::from_iter([
        ("APP_ENV", "local"),
        ("APP_KEY", KEY),
        ("LOG_VIEWER_DIRECTORY", dir.to_str().unwrap()),
        ("LOG_VIEWER_PATH", "/admin/logs"),
    ]);
    let app = Application::configure()
        .replace_env(env)
        .with_log_viewer()
        .create();

    get(&app, "/admin/logs/api/files").await.assert_ok();
    get(&app, "/log-viewer/api/files").await.assert_status(404);
    app.get("/admin/logs").await.assert_see("/admin/logs");
}

// ---------------------------------------------------------------------------- reading

#[tokio::test]
async fn lists_the_log_files() {
    let dir = logs();
    fs::write(dir.join("notes.txt"), "not a log").unwrap();
    fs::write(dir.join(".hidden.log"), "hidden").unwrap();
    let response = get(&app("local", &dir, true), "/log-viewer/api/files").await;

    response.assert_ok();
    let body = response.json();
    let names: Vec<_> = body["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["laravel.log"]);
    assert_eq!(body["can_delete"], true);
}

#[tokio::test]
async fn shows_entries_newest_first_with_counts() {
    let response = get(
        &app("local", &logs(), true),
        "/log-viewer/api/files/laravel.log",
    )
    .await;

    response.assert_ok();
    let body = response.json();
    assert_eq!(body["total"], 4);
    assert_eq!(body["levels"]["info"], 2);
    assert_eq!(body["levels"]["warning"], 1);
    assert_eq!(body["levels"]["error"], 1);
    assert_eq!(body["entries"][0]["message"], "fourth recovered");
    assert!(
        body["entries"][1]["message"]
            .as_str()
            .unwrap()
            .contains("continued on a second line")
    );
}

#[tokio::test]
async fn searches_filters_and_pages() {
    let app = app("local", &logs(), true);

    let search = get(&app, "/log-viewer/api/files/laravel.log?search=ODD")
        .await
        .json();
    assert_eq!(search["total"], 1, "search ignores case");
    assert_eq!(search["entries"][0]["level"], "warning");

    let levels = get(&app, "/log-viewer/api/files/laravel.log?levels=error,bogus")
        .await
        .json();
    assert_eq!(levels["total"], 1);
    assert_eq!(
        levels["levels"]["info"], 2,
        "counts ignore the level filter"
    );

    let ascending = get(
        &app,
        "/log-viewer/api/files/laravel.log?direction=asc&per_page=2&page=2",
    )
    .await
    .json();
    assert_eq!(ascending["last_page"], 2);
    assert!(
        ascending["entries"][0]["message"]
            .as_str()
            .unwrap()
            .starts_with("third broke")
    );

    let past_the_end = get(&app, "/log-viewer/api/files/laravel.log?per_page=2&page=99")
        .await
        .json();
    assert_eq!(
        past_the_end["page"], 2,
        "a page past the end is the last page"
    );
}

#[tokio::test]
async fn a_changed_file_shows_its_new_entries() {
    let dir = logs();
    let app = app("local", &dir, true);
    assert_eq!(
        get(&app, "/log-viewer/api/files/laravel.log").await.json()["total"],
        4
    );

    let mut more = LINES.to_owned();
    more.push_str("2026-11-30T18:41:37.177Z  INFO app: fifth\n");
    fs::write(dir.join("laravel.log"), more).unwrap();

    assert_eq!(
        get(&app, "/log-viewer/api/files/laravel.log").await.json()["total"],
        5
    );
}

#[tokio::test]
async fn a_big_file_is_read_from_its_end() {
    let dir = logs();
    let env = Env::from_iter([
        ("APP_ENV", "local"),
        ("APP_KEY", KEY),
        ("LOG_VIEWER_DIRECTORY", dir.to_str().unwrap()),
        ("LOG_VIEWER_MAX_FILE_BYTES", "120"),
    ]);
    let app = Application::configure()
        .replace_env(env)
        .with_log_viewer()
        .create();
    let body: Value = get(&app, "/log-viewer/api/files/laravel.log").await.json();

    assert_eq!(body["truncated"], true);
    assert_eq!(body["entries"][0]["message"], "fourth recovered");
    assert!(body["total"].as_u64().unwrap() < 4);
}

#[tokio::test]
async fn downloads_a_file() {
    let response = get(
        &app("local", &logs(), true),
        "/log-viewer/api/files/laravel.log/download",
    )
    .await;

    response.assert_ok();
    response.assert_download("laravel.log");
    assert_eq!(response.text(), LINES);
}

// ---------------------------------------------------------------------------- names

#[tokio::test]
async fn only_log_files_in_the_directory_can_be_named() {
    let dir = logs();
    let outside = dir.parent().unwrap().join(format!(
        "{}-outside.log",
        dir.file_name().unwrap().to_string_lossy()
    ));
    fs::write(&outside, "secret").unwrap();
    fs::write(dir.join("notes.txt"), "not a log").unwrap();
    let app = app("local", &dir, true);

    for name in [
        "missing.log",
        "notes.txt",
        "..%2Fsecret.log",
        "%2e%2e%2f%2e%2e%2fetc%2fpasswd.log",
        "..%5Csecret.log",
        "%2E%2Elog",
        ".hidden.log",
        "sub%2Fother.log",
    ] {
        for suffix in ["", "/download"] {
            let status = get(&app, &format!("/log-viewer/api/files/{name}{suffix}"))
                .await
                .status();
            assert!(
                status == 404 || status == 400,
                "{name}{suffix} gave {status}"
            );
        }
    }
    assert!(outside.exists());
    assert!(dir.join("notes.txt").exists());
    let _ = fs::remove_file(outside);
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_to_another_log_cannot_be_read_or_deleted() {
    let dir = logs();
    let outside_dir = logs();
    fs::write(
        outside_dir.join("secret.log"),
        "2026-11-30T18:41:33.177Z  INFO app: secret\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(outside_dir.join("secret.log"), dir.join("linked.log")).unwrap();
    let app = app("local", &dir, true);

    get(&app, "/log-viewer/api/files/linked.log")
        .await
        .assert_status(404);
    get(&app, "/log-viewer/api/files/linked.log/download")
        .await
        .assert_status(404);
    delete(&app, "/log-viewer/api/files/linked.log")
        .await
        .assert_status(404);
    assert!(outside_dir.join("secret.log").exists());

    let listed = get(&app, "/log-viewer/api/files").await.json();
    let names: Vec<_> = listed["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["laravel.log"]);
}

// ---------------------------------------------------------------------------- deleting

#[tokio::test]
async fn deleting_can_be_turned_off() {
    let dir = logs();
    let app = app("local", &dir, false);

    delete(&app, "/log-viewer/api/files/laravel.log")
        .await
        .assert_status(403);
    assert_eq!(fs::read_to_string(dir.join("laravel.log")).unwrap(), LINES);
    assert_eq!(
        get(&app, "/log-viewer/api/files").await.json()["can_delete"],
        false
    );
}

#[tokio::test]
async fn an_old_file_is_deleted() {
    let dir = logs();
    old(&dir.join("laravel.log"));
    let response = delete(
        &app("local", &dir, true),
        "/log-viewer/api/files/laravel.log",
    )
    .await;

    response.assert_ok();
    assert_eq!(response.json()["cleared"], false);
    assert!(!dir.join("laravel.log").exists());
}

#[tokio::test]
async fn a_file_still_being_written_to_is_emptied_not_removed() {
    let dir = logs();
    let response = delete(
        &app("local", &dir, true),
        "/log-viewer/api/files/laravel.log",
    )
    .await;

    response.assert_ok();
    assert_eq!(response.json()["cleared"], true);
    assert!(
        dir.join("laravel.log").exists(),
        "the writer still has this file open"
    );
    assert_eq!(fs::metadata(dir.join("laravel.log")).unwrap().len(), 0);
}

#[tokio::test]
async fn deleting_a_missing_file_is_a_404() {
    delete(
        &app("local", &logs(), true),
        "/log-viewer/api/files/missing.log",
    )
    .await
    .assert_status(404);
}
