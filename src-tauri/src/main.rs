#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::atomic::{AtomicBool, Ordering};

use oxidex_core::execution::DriverLogFilter;
use oxidex_desktop::{
    protocol::{Control, Reply},
    supervisor::Engine,
};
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
            let (documents, mut changes) = tokio::sync::watch::channel(0u64);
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
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_millis(250));
                loop {
                    let gate = handle.state::<Shutdown>();
                    if gate.0.load(Ordering::Relaxed) {
                        break;
                    }
                    let failed = tokio::select! {
                        _ = tick.tick() => !handle.state::<Engine>().running(),
                        change = changes.changed() => {
                            if change.is_err() { break; }
                            let epoch = *changes.borrow_and_update();
                            let app = handle.clone();
                            !matches!(tauri::async_runtime::spawn_blocking(move || {
                                app.state::<Engine>().control(Control::Document(epoch))
                            }).await, Ok(Ok(Reply::Ok)))
                        }
                    };
                    if failed && gate.begin_shutdown() {
                        handle.state::<Engine>().close_admission();
                        eprintln!("Database engine or document synchronization failed.");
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
                RunEvent::WindowEvent {
                    label,
                    event: WindowEvent::Destroyed,
                    ..
                } if label == "main" => {}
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
