#![doc = include_str!("../README.md")]

mod files;
mod http;
pub mod parser;

use laravel::config::app::App;
use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::{ApplicationBuilder, ServiceProvider};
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
#[derive(Clone)]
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
            max_file_bytes: env
                .get("LOG_VIEWER_MAX_FILE_BYTES")
                .unwrap_or(defaults.max_file_bytes),
            allow_delete: env
                .get("LOG_VIEWER_ALLOW_DELETE")
                .unwrap_or(defaults.allow_delete),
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

/// Adds the viewer to an application in one call.
///
/// ```ignore
/// use laravel_log_viewer::LogViewerExt;
///
/// laravel::Application::configure().with_log_viewer().run()
/// ```
pub trait LogViewerExt: Sized {
    /// Register the viewer with its default settings, which the `LOG_VIEWER_*` variables can change.
    #[must_use]
    fn with_log_viewer(self) -> Self;

    /// Register the viewer and adjust its settings. The `LOG_VIEWER_*` variables still apply to
    /// every field you don't change.
    ///
    /// Use this *instead of* [`with_log_viewer`](LogViewerExt::with_log_viewer), not as well.
    ///
    /// ```ignore
    /// use laravel_log_viewer::LogViewerExt;
    ///
    /// laravel::Application::configure()
    ///     .with_log_viewer_config(|viewer| {
    ///         viewer.path = "/admin/logs".into();
    ///         viewer.gate = |request, _app| request.header("x-admin-token") == Some("s3cret");
    ///     })
    ///     .run()
    /// ```
    #[must_use]
    fn with_log_viewer_config(self, configure: impl FnOnce(&mut LogViewerConfig) + 'static)
    -> Self;
}

impl LogViewerExt for ApplicationBuilder {
    fn with_log_viewer(self) -> Self {
        self.with_log_viewer_config(|_| {})
    }

    fn with_log_viewer_config(
        self,
        configure: impl FnOnce(&mut LogViewerConfig) + 'static,
    ) -> Self {
        self.with_providers(|providers| {
            providers.add(LogViewerServiceProvider);
        })
        .with_config(move |config, _| configure(config.section_mut::<LogViewerConfig>()))
    }
}
