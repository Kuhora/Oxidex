#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::atomic::{AtomicBool, Ordering};

use oxidex_core::execution::DriverLogFilter;
use oxidex_desktop::supervisor::Engine;
use tauri::{Manager, RunEvent, WebviewWindowBuilder, WindowEvent, webview::NewWindowResponse};

static DRIVER_LOG_FILTER: DriverLogFilter = DriverLogFilter(None);

#[derive(Default)]
struct Shutdown(AtomicBool);

impl Shutdown {
    fn begin_shutdown(&self) -> bool {
        !self.0.swap(true, Ordering::Relaxed)
    }
}

fn main() {
    DRIVER_LOG_FILTER
        .install()
        .expect("Could not install the database driver log filter");

    let path = std::env::current_exe()
        .expect("Desktop location unavailable")
        .with_file_name("oxidex-engine.exe");
    let Ok(engine) = Engine::launch(&path) else {
        eprintln!("Database engine startup failed.");
        std::process::exit(1);
    };

    tauri::Builder::default()
        .manage(engine)
        .manage(Shutdown::default())
        .manage(oxidex_desktop::ipc::Ingress::default())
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
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    let gate = handle.state::<Shutdown>();
                    if gate.0.load(Ordering::Relaxed) {
                        break;
                    }
                    if !handle.state::<Engine>().running() && gate.begin_shutdown() {
                        handle.state::<Engine>().close_admission();
                        eprintln!("Database engine lost. Cleanup is unconfirmed.");
                        tauri::async_runtime::spawn_blocking(move || {
                            handle.state::<Engine>().shutdown();
                            handle.exit(1);
                        });
                        break;
                    }
                }
            });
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

            if app.state::<Shutdown>().begin_shutdown() {
                app.state::<Engine>().close_admission();
                let app = app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let confirmed = app.state::<Engine>().shutdown();
                    if !confirmed {
                        eprintln!("Session shutdown failed or timed out. Cleanup is unconfirmed.");
                    }
                    app.exit(i32::from(!confirmed));
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_shutdown_task_wins() {
        let gate = Shutdown::default();
        assert!(gate.begin_shutdown());
        assert!(!gate.begin_shutdown());
    }
}
