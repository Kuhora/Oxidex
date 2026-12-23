use crate::{
    protocol::{Control, Reply},
    supervisor::Engine,
};
use std::{sync::OnceLock, time::Instant};
use tauri::{
    App, AppHandle, Builder, Manager, RunEvent, WebviewWindowBuilder, WindowEvent, Wry,
    webview::NewWindowResponse,
};

#[path = "csv_transfer.rs"]
mod csv_transfer;
#[path = "mapped_assets.rs"]
mod mapped_assets;
#[path = "profile_prompt.rs"]
mod profile_prompt;
#[path = "profile_ui.rs"]
mod profile_ui;
#[path = "query_history.rs"]
mod query_history;
#[path = "renderer.rs"]
mod renderer;
#[path = "storage/mod.rs"]
pub mod storage;
#[cfg(feature = "profile-review")]
pub use profile_prompt::DialogFixture;
pub use renderer::RendererGrant;
#[cfg(feature = "profile-review")]
pub use storage::review::SavedProbe;
#[cfg(feature = "profile-review")]
pub struct StopBeforeController;

struct DocumentConfirmation(tokio::sync::watch::Sender<u64>);

pub(super) struct InteractiveProfile(std::sync::Mutex<Option<profile_prompt::DialogFixture>>);

#[derive(Default)]
struct Shutdown {
    started: OnceLock<Instant>,
    exit_code: OnceLock<i32>,
}

impl Shutdown {
    fn begin(&self) -> bool {
        self.started.set(Instant::now()).is_ok()
    }

    fn permits_exit(&self, code: Option<i32>) -> bool {
        self.exit_code
            .get()
            .is_some_and(|&final_code| code == Some(final_code))
    }
}

pub fn builder(engine: Engine) -> Builder<Wry> {
    Builder::default()
        .manage(engine)
        .manage(Shutdown::default())
        .manage(crate::ipc::Ingress::default())
}

fn is_shutting_down(app: &AppHandle) -> bool {
    app.state::<Shutdown>().started.get().is_some()
}

fn request_shutdown(app: &AppHandle, requested: i32) -> bool {
    let gate = app.state::<Shutdown>();
    if !gate.begin() {
        return false;
    }
    let start = *gate.started.get().unwrap();
    app.state::<Engine>().close_admission();
    let deadline = start + mapped_assets::EXIT_BUDGET;
    let storage = app.try_state::<storage::Storage>().map(|store| {
        let worker = store.stop(deadline);
        tauri::async_runtime::spawn_blocking(move || {
            worker.is_some_and(|worker| storage::confirm(worker, deadline))
        })
    });
    if let Some(grant) = app.try_state::<RendererGrant>() {
        grant.revoke();
    }
    let webview = app.try_state::<mapped_assets::BrowserLifetime>().map(|_| {
        mapped_assets::trace(start, std::time::Instant::now(), "admission closed");
        mapped_assets::close(app, start);
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            app.state::<mapped_assets::BrowserLifetime>().confirm(start)
        })
    });
    let app = app.clone();
    let engine_app = app.clone();
    let engine =
        tauri::async_runtime::spawn_blocking(move || engine_app.state::<Engine>().shutdown());
    tauri::async_runtime::spawn(async move {
        let engine_confirmed = matches!(engine.await, Ok(true));
        let browser_confirmed = match webview {
            Some(wait) => matches!(wait.await, Ok(true)),
            None => true,
        };
        let storage_confirmed = match storage {
            Some(wait) => matches!(wait.await, Ok(true)),
            None => true,
        };
        let confirmed = engine_confirmed && browser_confirmed && storage_confirmed;
        if !confirmed {
            eprintln!(
                "Cleanup is unconfirmed (engine: {engine_confirmed}, browser: {browser_confirmed}, storage: {storage_confirmed})."
            );
        }
        let mut code = if confirmed { requested } else { 1 };
        if app.try_state::<mapped_assets::BrowserLifetime>().is_some() {
            let exit = app.clone();
            if app
                .run_on_main_thread(move || {
                    mapped_assets::release_exit_subscription();
                    #[cfg(feature = "profile-review")]
                    if confirmed {
                        mapped_assets::release_probe_lease(&exit);
                    }
                    mapped_assets::trace(
                        start,
                        std::time::Instant::now(),
                        "environment COM reference released",
                    );
                    let _ = exit.state::<Shutdown>().exit_code.set(code);
                    exit.exit(code);
                })
                .is_ok()
            {
                return;
            }
            eprintln!("Could not schedule release of the WebView2 environment on the STA.");
            code = 1;
        }
        let _ = app.state::<Shutdown>().exit_code.set(code);
        app.exit(code);
    });
    true
}

pub fn run_event(app: &AppHandle, event: RunEvent) {
    let requested = match event {
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } if label == "main" => {
            api.prevent_close();
            0
        }
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::Destroyed,
            ..
        } if label == "main" => {
            if app.try_state::<mapped_assets::BrowserLifetime>().is_some()
                && let Some(&start) = app.state::<Shutdown>().started.get()
            {
                mapped_assets::trace(start, Instant::now(), "window destroyed");
            }
            0
        }
        RunEvent::ExitRequested { code, api, .. } => {
            if app.state::<Shutdown>().permits_exit(code) {
                return;
            }
            api.prevent_exit();
            code.unwrap_or(0)
        }
        _ => return,
    };
    request_shutdown(app, requested);
}

pub fn setup(app: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "profile-review")]
    let store = match app.try_state::<SavedProbe>() {
        Some(probe) => probe.start(),
        None => storage::Storage::start(),
    };
    #[cfg(not(feature = "profile-review"))]
    let store = storage::Storage::start();
    match store {
        Ok(store) => {
            app.manage(store);
        }
        Err(_) => eprintln!("Local storage unavailable. Only temporary connections are available."),
    }
    let (documents, mut changes) = tokio::sync::watch::channel(0u64);
    let (confirmed, _) = tokio::sync::watch::channel(0u64);
    app.manage(DocumentConfirmation(confirmed.clone()));
    if tauri::is_dev() {
        let origin = app
            .config()
            .build
            .dev_url
            .as_ref()
            .expect("Missing dev URL")
            .origin();
        WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
            .on_navigation(move |url| {
                url.origin() == origin
                    && documents.send_if_modified(|epoch| {
                        let Some(next) = epoch.checked_add(1) else {
                            return false;
                        };
                        *epoch = next;
                        true
                    })
            })
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .build()?;
    } else {
        mapped_assets::open(app, documents)?;
    }
    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_millis(250));
        loop {
            let gate = handle.state::<Shutdown>();
            if gate.started.get().is_some() {
                break;
            }
            let failed = tokio::select! {
                _ = tick.tick() => !handle.state::<Engine>().running(),
                change = changes.changed() => {
                    if change.is_err() { break; }
                    let epoch = *changes.borrow_and_update();
                    let app = handle.clone();
                    let accepted = matches!(tauri::async_runtime::spawn_blocking(move || {
                        app.state::<Engine>().control(Control::Document(epoch))
                    }).await, Ok(Ok(Reply::Ok)));
                    if accepted && !is_shutting_down(&handle) {
                        confirmed.send_replace(epoch);
                    }
                    !accepted
                }
            };
            if failed {
                // ExitRequested elects shutdown on the same thread as controller startup.
                eprintln!("Database engine or document synchronization failed.");
                handle.exit(1);
                break;
            }
        }
    });
    Ok(())
}

pub fn setup_interactive(app: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    app.manage(InteractiveProfile(std::sync::Mutex::new(None)));
    setup(app)
}

#[cfg(feature = "profile-review")]
pub fn setup_interactive_fixture(
    app: &mut App,
    fixture: DialogFixture,
) -> Result<(), Box<dyn std::error::Error>> {
    app.manage(InteractiveProfile(std::sync::Mutex::new(Some(fixture))));
    setup(app)
}

#[cfg(feature = "profile-review")]
pub fn fixture_credential_result(
    fixture: &DialogFixture,
) -> Result<Option<RendererGrant>, crate::ipc::PublicError> {
    profile_prompt::fixture_credential_result(fixture)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_coordinator_can_release_the_exit_code() {
        let gate = Shutdown::default();
        assert!(gate.begin());
        assert!(!gate.begin());
        assert!(!gate.permits_exit(None));
        assert!(!gate.permits_exit(Some(23)));
        gate.exit_code.set(1).unwrap();
        assert!(!gate.permits_exit(Some(23)));
        assert!(gate.permits_exit(Some(1)));
    }
}
