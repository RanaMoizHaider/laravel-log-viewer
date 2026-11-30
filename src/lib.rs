//! A log viewer for Laravel for Rust applications.
//!
//! Add the provider and open `/log-viewer`:
//!
//! ```ignore
//! Application::configure()
//!     .with_providers(|providers| { providers.add(laravel_log_viewer::LogViewerServiceProvider); })
//!     .run()
//! ```
//!
//! It reads the files the `daily` log channel writes, in either the `text` or the `json` format.

mod files;
mod http;
pub mod parser;

use laravel::config::app::App;
use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::http::Request;

pub use parser::Entry;

/// Decides who may open the viewer. It runs on every request to the viewer's page and API.
pub type Gate = fn(&Request, &App) -> bool;

/// The viewer's settings. Environment variables set the defaults, and a config file can replace the section.
///
/// | Field | Variable | Default |
/// | --- | --- | --- |
/// | `enabled` | `LOG_VIEWER_ENABLED` | `true` |
/// | `path` | `LOG_VIEWER_PATH` | `/log-viewer` |
/// | `directory` | `LOG_VIEWER_DIRECTORY` | the logging config's `path` |
/// | `max_file_bytes` | `LOG_VIEWER_MAX_FILE_BYTES` | 50 MB |
/// | `allow_delete` | `LOG_VIEWER_ALLOW_DELETE` | `true` |
pub struct LogViewerConfig {
    pub enabled: bool,
    /// The URL prefix of the page and its API.
    pub path: String,
    /// Where the log files are. `None` uses the logging config's directory.
    pub directory: Option<std::path::PathBuf>,
    /// A larger file is read from its end.
    pub max_file_bytes: u64,
    pub allow_delete: bool,
    /// Who may use the viewer. The default allows the `local` environment only.
    pub gate: Gate,
}

impl LogViewerConfig {
    /// Allow only the `local` environment.
    #[must_use]
    pub fn local_only(_: &Request, app: &App) -> bool {
        app.env.is_local()
    }
}

impl Default for LogViewerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            path: "/log-viewer".to_owned(),
            directory: None,
            max_file_bytes: 50 * 1024 * 1024,
            allow_delete: true,
            gate: Self::local_only,
        }
    }
}

/// Registers the viewer's routes.
pub struct LogViewerServiceProvider;

impl ServiceProvider for LogViewerServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        let defaults = LogViewerConfig::default();

        config.set(LogViewerConfig {
            enabled: env.get("LOG_VIEWER_ENABLED").unwrap_or(defaults.enabled),
            path: env.get("LOG_VIEWER_PATH").unwrap_or(defaults.path),
            directory: env.get::<String>("LOG_VIEWER_DIRECTORY").map(Into::into),
            max_file_bytes: env.get("LOG_VIEWER_MAX_FILE_BYTES").unwrap_or(defaults.max_file_bytes),
            allow_delete: env.get("LOG_VIEWER_ALLOW_DELETE").unwrap_or(defaults.allow_delete),
            gate: defaults.gate,
        });
    }

    fn register(&self, app: &mut Registrar) {
        let config = app.config().section::<LogViewerConfig>();
        if !config.enabled {
            return;
        }

        let base = format!("/{}", config.path.trim_matches('/'));
        app.routing().web(move |route| http::routes(route, &base));
    }
}
