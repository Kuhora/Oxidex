#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use oxidex_core::execution::DriverLogFilter;
use oxidex_desktop::{desktop, supervisor::Engine};

static DRIVER_LOG_FILTER: DriverLogFilter = DriverLogFilter(None);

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

    desktop::builder(engine)
        .setup(desktop::setup_interactive)
        .build(tauri::generate_context!())
        .expect("Could not initialize Oxidex")
        .run(desktop::run_event);
}
