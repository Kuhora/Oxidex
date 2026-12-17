#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::atomic::{AtomicBool, Ordering};

use oxidex_core::{SessionManager, execution::DriverLogFilter};
use tauri::{Manager, RunEvent, WebviewWindowBuilder, WindowEvent, webview::NewWindowResponse};

static DRIVER_LOG_FILTER: DriverLogFilter = DriverLogFilter(None);

#[derive(Default)]
struct AppState {
    sessions: SessionManager,
    shutting_down: AtomicBool,
}

impl AppState {
    fn begin_shutdown(&self) -> bool {
        !self.shutting_down.swap(true, Ordering::Relaxed)
    }
}

fn main() {
    DRIVER_LOG_FILTER
        .install()
        .expect("Could not install the database driver log filter");

    tauri::Builder::default()
        .manage(AppState::default())
        .setup(|app| {
            let app_url = if tauri::is_dev() {
                app.config().build.dev_url.clone().expect("Missing dev URL")
            } else {
                "http://tauri.localhost".parse()?
            };
            let origin = app_url.origin();
            WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .on_navigation(move |url| url.origin() == origin)
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .build()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("Could not initialize Oxidex")
        .run(|app, event| {
            match event {
                RunEvent::WindowEvent {
                    label,
                    event: WindowEvent::CloseRequested { api, .. },
                    ..
                } if label == "main" => api.prevent_close(),
                // The shutdown task requests the final exit with an explicit code.
                RunEvent::ExitRequested {
                    code: None, api, ..
                } => api.prevent_exit(),
                _ => return,
            }

            if app.state::<AppState>().begin_shutdown() {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let result = app.state::<AppState>().sessions.shutdown().await;
                    if result.is_err() {
                        eprintln!("Session shutdown failed or timed out. Cleanup is unconfirmed.");
                    }
                    app.exit(i32::from(result.is_err()));
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxidex_core::{ProfileId, SessionError};

    #[test]
    fn shutdown_starts_once_and_closes_admission_without_a_database() {
        let state = AppState::default();
        let profile = ProfileId::new();
        state.sessions.create_session(profile).unwrap();

        assert!(state.begin_shutdown());
        assert!(!state.begin_shutdown());
        tauri::async_runtime::block_on(state.sessions.shutdown()).unwrap();
        assert!(matches!(
            state.sessions.create_session(profile),
            Err(SessionError::ShuttingDown)
        ));
        assert!(!state.begin_shutdown());
    }
}
