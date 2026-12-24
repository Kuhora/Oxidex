use super::*;
use oxidex_core::{SessionState, execution::DriverLogFilter};
use oxidex_desktop::{
    desktop,
    protocol::{SessionOp, SessionReply},
};
use tauri::{AppHandle, Manager, WebviewWindow};

#[path = "load.rs"]
mod load;
#[path = "reusable.rs"]
mod reusable;

#[derive(Clone, Copy)]
enum Exit {
    Explicit,
    Close,
    EngineLoss,
    BrowserLoss,
    Renderer,
    Mysql,
    Mongo,
    Catalog(bool),
    CatalogCycles,
    Narrator,
    ReadOnly,
    ConsumerLoss,
    RendererLoss,
    DesktopLoss,
    #[cfg(feature = "profile-review")]
    Dialog(bool),
    #[cfg(feature = "profile-review")]
    DialogCodec(bool),
    #[cfg(feature = "profile-review")]
    Saved,
    #[cfg(feature = "profile-review")]
    StopBeforeController,
    Load,
}

#[cfg(feature = "profile-review")]
#[test]
#[ignore = "operator enters only the disposable fixture credentials into Windows Credential UI"]
fn postgres_17_native_dialog_allow() {
    run(Exit::Dialog(true), 23);
}

#[cfg(feature = "profile-review")]
#[test]
#[ignore = "operator cancels Windows Credential UI"]
fn postgres_17_native_dialog_cancel() {
    run(Exit::Dialog(false), 23);
}

#[cfg(feature = "profile-review")]
#[test]
#[ignore = "operator submits an invalid connection name in Windows Credential UI"]
fn postgres_17_native_dialog_invalid() {
    run(Exit::Dialog(false), 23);
}

#[cfg(feature = "profile-review")]
#[test]
#[ignore = "disposable TLS fixture; exercises native dialog conversion without user interaction"]
fn postgres_17_native_dialog_codec_tls() {
    run(Exit::DialogCodec(true), 23);
}

#[cfg(feature = "profile-review")]
#[test]
#[ignore = "disposable TLS fixture; verifies the fixture CA is required"]
fn postgres_17_native_dialog_codec_without_ca() {
    run(Exit::DialogCodec(false), 23);
}

#[cfg(feature = "profile-review")]
#[test]
#[ignore = "isolated native saved profile, disposable Windows credential and PostgreSQL TLS"]
fn postgres_17_native_saved_profile_tls() {
    run(Exit::Saved, 23);
}

#[cfg(feature = "profile-review")]
#[test]
#[ignore = "requires the production WebView2 event loop"]
fn native_shutdown_before_controller() {
    run(Exit::StopBeforeController, 1);
}

#[test]
#[ignore = "requires a release build, WebView2 and the disposable PostgreSQL 17 TLS fixture"]
fn postgres_17_desktop_load() {
    let release = !cfg!(debug_assertions);
    assert!(release, "release build required");
    run(Exit::Load, 0);
}

#[test]
#[ignore = "requires WebView2 and the disposable PostgreSQL 17 TLS fixture"]
fn postgres_17_desktop_explicit_exit() {
    run(Exit::Explicit, 23);
}

#[test]
#[ignore = "requires WebView2 and the disposable PostgreSQL 17 TLS fixture"]
fn postgres_17_desktop_window_close() {
    run(Exit::Close, 0);
}

#[test]
#[ignore = "requires WebView2 and the disposable PostgreSQL 17 TLS fixture"]
fn postgres_17_desktop_engine_loss() {
    run(Exit::EngineLoss, 1);
}

#[test]
#[ignore = "requires the exclusive production WebView2 and disposable PostgreSQL 17 TLS fixture"]
fn postgres_17_desktop_browser_loss() {
    assert!(!tauri::is_dev());
    run(Exit::BrowserLoss, 1);
}

#[test]
#[ignore = "requires mapped production assets, WebView2 and disposable PostgreSQL 17 with TLS"]
fn postgres_17_desktop_renderer() {
    assert!(!tauri::is_dev());
    run(Exit::Renderer, 23);
}

#[test]
#[ignore = "requires mapped WebView2 and the disposable MySQL 8.4 TLS fixture"]
fn mysql_84_desktop() {
    assert!(!tauri::is_dev());
    run(Exit::Mysql, 23);
}

#[test]
#[ignore = "requires mapped WebView2 and the disposable MongoDB TLS fixture"]
fn mongodb_desktop() {
    assert!(!tauri::is_dev());
    run(Exit::Mongo, 23);
}

#[test]
#[ignore = "requires mapped WebView2 and a disposable PostgreSQL 17 catalog with TLS"]
fn postgres_17_desktop_catalog() {
    assert!(!tauri::is_dev());
    run(Exit::Catalog(false), 23);
}

#[test]
#[ignore = "ten release catalog cycles with disposable PostgreSQL"]
fn postgres_17_desktop_catalog_cycles() {
    assert!(!tauri::is_dev());
    run(Exit::CatalogCycles, 23);
}

#[test]
#[ignore = "requires mapped WebView2 and the disposable restricted catalog role with TLS"]
fn postgres_17_desktop_catalog_restricted() {
    assert!(!tauri::is_dev());
    run(Exit::Catalog(true), 23);
}

#[test]
#[ignore = "requires operator listening with Windows Narrator in the mapped TLS workspace"]
fn postgres_17_desktop_narrator() {
    assert!(!tauri::is_dev());
    run(Exit::Narrator, 0);
}

#[test]
#[ignore = "requires mapped WebView2 and a disposable PostgreSQL 17 restricted login with TLS"]
fn postgres_17_desktop_read_only() {
    assert!(!tauri::is_dev());
    run(Exit::ReadOnly, 23);
}

#[test]
#[ignore = "requires mapped production assets, WebView2 and disposable PostgreSQL 17 with TLS"]
fn postgres_17_desktop_consumer_loss() {
    run(Exit::ConsumerLoss, 1);
}

#[test]
#[ignore = "requires mapped production assets, WebView2 and disposable PostgreSQL 17 with TLS"]
fn postgres_17_desktop_renderer_loss() {
    run(Exit::RendererLoss, 1);
}

#[test]
#[ignore = "isolated child desktop with PostgreSQL 17 and a real renderer"]
fn postgres_17_desktop_parent_loss() {
    if std::env::var_os("OXIDEX_DESKTOP_LOSS_CHILD").is_some() {
        run(Exit::DesktopLoss, 1);
        return;
    }
    let fixture = PostgresFixture::read();
    let mut child = Raw(Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "desktop::postgres_17_desktop_parent_loss",
            "--nocapture",
        ])
        .env("OXIDEX_DESKTOP_LOSS_CHILD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap());
    {
        let mut stdin = child.0.stdin.take().unwrap();
        writeln!(
            stdin,
            "{}\n{}\n{}",
            fixture.port, fixture.ca_path, *fixture.password
        )
        .unwrap();
    }
    let stdout = child.0.stdout.take().unwrap();
    let (send, read) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let found = BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
            .find_map(|line| {
                let (engine, browser) = line
                    .strip_prefix("OXIDEX_DESKTOP_ACTIVE ")?
                    .split_once(' ')?;
                Some((engine.parse::<u32>().ok()?, browser.parse::<u32>().ok()?))
            });
        let _ = send.send(found);
    });
    let (engine, browser) = read.recv_timeout(Duration::from_secs(12)).unwrap().unwrap();
    let engine = watch(engine, 0);
    let browser = watch(browser, 0);
    let start = std::time::Instant::now();
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    assert_eq!(
        unsafe { WaitForSingleObject(engine.as_raw_handle(), 5000) },
        WAIT_OBJECT_0,
        "engine process survived the abrupt-loss deadline"
    );
    println!(
        "Abrupt desktop loss, engine signaled at {} ms",
        start.elapsed().as_millis()
    );
    // The killed host cannot close its controller. Observe the exclusive browser independently.
    let remaining = Duration::from_secs(10).saturating_sub(start.elapsed());
    assert_eq!(
        unsafe { WaitForSingleObject(browser.as_raw_handle(), remaining.as_millis() as u32) },
        WAIT_OBJECT_0,
        "browser process survived the abrupt-loss deadline"
    );
    println!(
        "Abrupt desktop loss, original browser signaled at {} ms",
        start.elapsed().as_millis()
    );
}

fn run(exit: Exit, expected: i32) {
    static FILTER: DriverLogFilter = DriverLogFilter(None);
    FILTER.install().unwrap();
    let fixture = PostgresFixture::read();
    let engine = Engine::launch(Path::new(EXE)).unwrap();
    let engine_process = watch(engine.id(), PROCESS_TERMINATE);
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    #[cfg(feature = "profile-review")]
    let probe = matches!(exit, Exit::Saved)
        .then(|| desktop::SavedProbe::isolated(fixture.password.clone()));
    #[cfg(feature = "profile-review")]
    let saved = probe.clone();
    let app = desktop::builder(engine)
        .any_thread()
        .setup(move |app| {
            #[cfg(feature = "profile-review")]
            let credentials = |with_ca: bool| desktop::DialogFixture {
                endpoint: format!("oxidex_probe@127.0.0.1:{}/oxidex_probe", fixture.port),
                password: fixture.password.clone(),
                private_ca: with_ca.then(|| fixture.ca_path.clone().into()),
            };
            #[cfg(feature = "profile-review")]
            if let Exit::DialogCodec(with_ca) = exit {
                app.manage(
                    desktop::fixture_credential_result(&credentials(with_ca))
                        .expect("credential conversion accepted")
                        .expect("native grant issued"),
                );
            }
            if matches!(exit, Exit::Mysql) {
                let config = zeroize::Zeroizing::new(format!(
                    r#"{{"connect":{{"profileId":"1","config":{{"host":"127.0.0.1","port":{},"database":"probe","username":"probe","password":"{}","tls":"verifyFull","privateCaHex":"{}","timeoutMs":5000,"frameBytes":1048576,"mysql":true}}}}}}"#,
                    fixture.port, *fixture.password, fixture.ca
                ).into_bytes());
                app.manage(desktop::RendererGrant::new(config).expect("valid native MySQL profile"));
            }
            if matches!(exit, Exit::Mongo) {
                let mut config = zeroize::Zeroizing::new(Vec::with_capacity(1024 + fixture.ca.len()));
                serde_json::to_writer(&mut *config, &serde_json::json!({
                    "host": "127.0.0.1", "port": fixture.port, "authDatabase": "admin",
                    "username": "fixture_read", "password": &*fixture.password, "privateCaHex": fixture.ca,
                })).unwrap();
                app.manage(desktop::RendererGrant::new_mongo(config).expect("valid native MongoDB profile"));
            }
            if !tauri::is_dev()
                && matches!(
                    exit,
                    Exit::Renderer
                        | Exit::Catalog(_)
                        | Exit::CatalogCycles
                        | Exit::Narrator
                        | Exit::ReadOnly
                        | Exit::ConsumerLoss
                        | Exit::RendererLoss
                        | Exit::DesktopLoss
                        | Exit::EngineLoss
                )
            {
                let read_only = matches!(exit, Exit::ReadOnly);
                let username = if matches!(exit, Exit::Catalog(true)) {
                    "oxidex_catalog_reader"
                } else if read_only {
                    "oxidex_reader"
                } else {
                    "oxidex_probe"
                };
                app.manage(
                    desktop::RendererGrant::new(fixture.config_for(
                        1,
                        &fixture.password,
                        username,
                        read_only,
                    ))
                    .expect("valid native TLS profile")
                    .for_production(matches!(
                        exit,
                        Exit::Renderer | Exit::ReadOnly | Exit::Narrator
                    )),
                );
            }
            #[cfg(feature = "profile-review")]
            if matches!(exit, Exit::StopBeforeController) {
                app.manage(desktop::StopBeforeController);
            }
            #[cfg(feature = "profile-review")]
            if let Some(probe) = saved {
                app.manage(probe);
            }
            #[cfg(feature = "profile-review")]
            let test_dialog = if matches!(exit, Exit::Dialog(_) | Exit::Saved) {
                desktop::setup_interactive_fixture(app, credentials(true))?;
                true
            } else {
                false
            };
            #[cfg(not(feature = "profile-review"))]
            let test_dialog = false;
            if !test_dialog {
                desktop::setup(app)?;
            }
            let handle = app.handle().clone();
            let worker = std::thread::spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    exercise(&handle, &fixture, exit);
                }));
                if result.is_err() {
                    handle.exit(101);
                }
                result
            });
            sender.send(worker).unwrap();
            Ok(())
        })
        .build(tauri::generate_context!())
        .unwrap();
    let code = app.run_return(desktop::run_event);
    let result = receiver
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
        .join();
    #[cfg(feature = "profile-review")]
    if let Some(probe) = probe {
        probe.finish();
    }
    result.unwrap().unwrap();
    assert_eq!(code, expected);
    assert_eq!(
        unsafe { WaitForSingleObject(engine_process.as_raw_handle(), 0) },
        WAIT_OBJECT_0
    );
    println!(
        "{} WebView2: exit {code}, engine process gone",
        if tauri::is_dev() {
            "Development"
        } else {
            "Production"
        }
    );
}

fn exercise(app: &AppHandle, fixture: &PostgresFixture, exit: Exit) {
    #[cfg(feature = "profile-review")]
    if matches!(exit, Exit::StopBeforeController) {
        return;
    }
    let engine = app.state::<Engine>();
    wait_for_document(&engine, 1);
    let view = app.get_webview_window("main").unwrap();
    assert_eq!(view.label(), "main");
    if tauri::is_dev() {
        checked_renderer_denial(&view, "before");
    } else {
        check_mapped_renderer(&view);
    }
    if matches!(exit, Exit::Narrator) {
        println!(
            "Narrator workspace ready. Listen to the mapped workspace and then close its window."
        );
        return;
    }
    if matches!(exit, Exit::Mysql) {
        view.eval(include_str!("renderer-mysql.js")).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(25);
        loop {
            let url = view.url().unwrap();
            if let Some(marker) = url.fragment() {
                assert!(!marker.starts_with("mysql-failed-"), "{marker}");
                if marker == "mysql-passed" {
                    break;
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "MySQL WebView2 fixture did not report"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
        app.exit(23);
        return;
    }
    if matches!(exit, Exit::Mongo) {
        view.eval(include_str!("renderer-mongo.js")).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(25);
        loop {
            if let Some(marker) = view.url().unwrap().fragment() {
                assert!(!marker.starts_with("mongo-failed-"), "{marker}");
                if marker == "mongo-passed" {
                    break;
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "MongoDB WebView2 fixture did not report"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
        app.exit(23);
        return;
    }
    if matches!(exit, Exit::Renderer) {
        check_renderer_postgres(&view, &engine);
        app.exit(23);
        return;
    }
    if matches!(exit, Exit::Catalog(_) | Exit::CatalogCycles) {
        check_catalog(&view, &engine, fixture, exit);
        app.exit(23);
        return;
    }
    if matches!(exit, Exit::ReadOnly) {
        check_read_only(&view, &engine, fixture);
        app.exit(23);
        return;
    }
    #[cfg(feature = "profile-review")]
    if matches!(exit, Exit::Saved) {
        check_dialog_tls(&view, true);
        check_saved_history(&view);
        app.exit(23);
        return;
    }
    #[cfg(feature = "profile-review")]
    if let Exit::DialogCodec(with_ca) = exit {
        check_dialog_tls(&view, with_ca);
        app.exit(23);
        return;
    }
    #[cfg(feature = "profile-review")]
    if let Exit::Dialog(allowed) = exit {
        assert_eq!(
            app.try_state::<desktop::RendererGrant>().is_some(),
            allowed,
            "native credential decision differed from the expected dialog case"
        );
        if allowed {
            check_dialog_tls(&view, true);
        } else {
            view.eval(r#"
                if (document.body.textContent.includes("Database access from this window is disabled")
                    && !document.getElementById("db-state")) location.hash = "dialog-denied";
            "#).unwrap();
            wait_marker(&view, "dialog-denied", Duration::from_secs(3));
        }
        app.exit(23);
        return;
    }
    if !tauri::is_dev()
        && matches!(
            exit,
            Exit::ConsumerLoss | Exit::RendererLoss | Exit::DesktopLoss | Exit::EngineLoss
        )
    {
        let observer = fixture.open(&engine, 1, 2, &fixture.password);
        assert_eq!(
            wait_for_session(&engine, 1, observer),
            SessionReply::State(SessionState::Connected)
        );
        view.eval(include_str!("renderer-loss-check.js")).unwrap();
        wait_marker(&view, "loss-active", Duration::from_secs(8));
        wait_for_sleep(
            &engine,
            1,
            observer,
            "SELECT pg_sleep(35) /* renderer loss */",
        );
        if matches!(exit, Exit::ConsumerLoss) {
            view.eval("window.detachFixtureTransport()").unwrap();
            wait_marker(&view, "loss-unknown", Duration::from_secs(6));
        } else if matches!(exit, Exit::EngineLoss) {
            let process = watch(engine.id(), PROCESS_TERMINATE);
            assert_ne!(unsafe { TerminateProcess(process.as_raw_handle(), 4) }, 0);
        } else if matches!(exit, Exit::DesktopLoss) {
            println!(
                "OXIDEX_DESKTOP_ACTIVE {} {}",
                engine.id(),
                browser_pid(&view)
            );
            std::io::stdout().flush().unwrap();
            std::thread::sleep(Duration::from_secs(6));
            panic!("parent fixture did not stop the test desktop");
        } else {
            view.with_webview(|platform| unsafe {
                platform
                    .controller()
                    .CoreWebView2()
                    .unwrap()
                    .CallDevToolsProtocolMethod(
                        windows::core::w!("Page.crash"),
                        windows::core::w!("{}"),
                        &webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(
                            Box::new(|_, _| Ok(())),
                        ),
                    )
                    .unwrap();
            })
            .unwrap();
        }
        return;
    }
    if matches!(exit, Exit::Load) {
        load::measure(&engine, fixture);
        view.close().unwrap();
        return;
    }
    if matches!(exit, Exit::Explicit) && !tauri::is_dev() {
        let mut competitor = Raw(Command::new(env!("CARGO_BIN_EXE_oxidex")).spawn().unwrap());
        assert_eq!(competitor.exit(15_000), 1);
        println!("Second process could not open the exclusive production profile");
        reusable::check(&view);
    }
    let (session, query) = start_active_query(&engine, fixture, 1);
    if matches!(exit, Exit::Explicit) {
        if !tauri::is_dev() {
            view.eval("setTimeout(() => location.hash = 'reload-refused', 250); location.reload()")
                .unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while view.url().unwrap().fragment() != Some("reload-refused") {
                assert!(
                    std::time::Instant::now() < deadline,
                    "reload replaced the mapped document"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(engine.control(Control::Open(2)), Ok(Reply::Denied));
            assert_eq!(
                engine
                    .session(1, SessionOp::Report { session, query })
                    .unwrap(),
                SessionReply::Pending
            );
            app.exit(23);
            return;
        }
        view.eval("location.reload()").unwrap();
        wait_for_document(&engine, 2);
        assert_eq!(
            engine
                .session(1, SessionOp::Report { session, query })
                .unwrap(),
            SessionReply::Error(PublicError::Unauthorized)
        );
        assert_eq!(
            engine
                .session(2, SessionOp::Poll { session, query })
                .unwrap(),
            SessionReply::Error(PublicError::Unauthorized)
        );
        checked_renderer_denial(&view, "after");
        start_active_query(&engine, fixture, 2);
        app.exit(23);
    } else if matches!(exit, Exit::Close) {
        view.close().unwrap();
    } else if matches!(exit, Exit::BrowserLoss) {
        let pid = browser_pid(&view);
        let browser = watch(pid, PROCESS_TERMINATE);
        assert_ne!(unsafe { TerminateProcess(browser.as_raw_handle(), 4) }, 0);
        assert_eq!(
            unsafe { WaitForSingleObject(browser.as_raw_handle(), 3000) },
            WAIT_OBJECT_0
        );
    } else {
        let process = watch(engine.id(), PROCESS_TERMINATE);
        assert_ne!(unsafe { TerminateProcess(process.as_raw_handle(), 4) }, 0);
    }
}

#[cfg(feature = "profile-review")]
fn check_saved_history(view: &WebviewWindow) {
    view.eval(include_str!("history-check.js")).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(25);
    loop {
        if let Some(marker) = view
            .url()
            .unwrap()
            .fragment()
            .filter(|s| s.starts_with("history-"))
        {
            assert_eq!(marker, "history-ok");
            println!(
                "History fixture verified default off, plaintext round trip, terminal outcome, restore and clear."
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "history fixture timed out"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(feature = "profile-review")]
fn check_dialog_tls(view: &WebviewWindow, with_ca: bool) {
    view.eval(r#"
      (async () => {
        const button = name => Array.from(document.querySelectorAll('button')).find(x => x.textContent === name && !x.disabled);
        const text = id => document.getElementById(id)?.textContent ?? '';
        const wait = async (f) => {
          const end = performance.now() + 8000;
          while (performance.now() < end) {
            const value = f();
            if (value) return value;
            await new Promise(resolve => setTimeout(resolve, 15));
          }
          throw new Error('timeout');
        };
        try {
          const open = await wait(() => button('Open session'));
          if (text('db-state') !== 'Disconnected') throw new Error('unexpected automatic open');
          open.click();
          const state = await wait(() => {
            const status = text('db-state');
            return status !== 'Connecting' && status !== 'Disconnected' && status;
          });
          if (state !== 'Connected') {
            location.hash = ['tls', 'authentication', 'transport', 'timeout'].includes(state)
              ? 'dialog-' + state : 'dialog-other';
            return;
          }
          const sql = document.getElementById('sql');
          Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(sql,
            'SELECT ssl FROM pg_catalog.pg_stat_ssl WHERE pid = pg_backend_pid()');
          sql.dispatchEvent(new Event('input', { bubbles: true }));
          await new Promise(resolve => setTimeout(resolve, 25));
          (await wait(() => button('Run query'))).click();
          await wait(() => text('db-terminal').includes('"succeeded"'));
          await wait(() => document.querySelector('#result-table tbody td'));
          location.hash = document.querySelector('#result-table tbody td').textContent === 'true' ? 'dialog-verified-tls' : 'dialog-tls-unconfirmed';
        } catch {
          location.hash = 'dialog-probe-timeout';
        }
      })();
    "#).unwrap();
    let expected = if with_ca {
        "dialog-verified-tls"
    } else {
        "dialog-tls"
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(marker) = view
            .url()
            .unwrap()
            .fragment()
            .filter(|marker| marker.starts_with("dialog-"))
        {
            assert_eq!(marker, expected);
            println!("Credential UI fixture result: {marker}.");
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "credential UI fixture did not report an outcome"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn browser_pid(view: &WebviewWindow) -> u32 {
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    view.with_webview(move |platform| {
        let mut pid = 0;
        unsafe {
            platform
                .controller()
                .CoreWebView2()
                .unwrap()
                .BrowserProcessId(&mut pid)
                .unwrap()
        };
        send.send(pid).unwrap();
    })
    .unwrap();
    receive.recv_timeout(Duration::from_secs(3)).unwrap()
}

fn wait_marker(view: &WebviewWindow, expected: &str, timeout: Duration) {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if view.url().unwrap().fragment() == Some(expected) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "missing marker {expected}"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn check_renderer_postgres(view: &WebviewWindow, engine: &Engine) {
    load::memory("renderer-baseline", engine);
    let captures = std::env::var_os("OXIDEX_WORKSPACE_CAPTURES").map(std::path::PathBuf::from);
    if captures.is_some() {
        view.eval("window.oxidexCaptureWorkspace = true").unwrap();
    }
    view.eval(include_str!("renderer-check.js")).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    let mut sampled = std::collections::BTreeSet::new();
    loop {
        let url = view.url().unwrap();
        let marker = url.fragment().unwrap_or_default();
        if marker == "workspace-capture"
            && let Some(directory) = &captures
        {
            capture_workspace(view, directory);
        }
        if let Some(scenario) = marker.strip_prefix("renderer-sample-")
            && matches!(
                scenario,
                "pressure" | "paused" | "concurrent" | "retained-tabs"
            )
            && sampled.insert(scenario.to_owned())
        {
            load::memory(scenario, engine);
        }
        if let Some((bytes, rows)) = marker
            .strip_prefix("renderer-retention-")
            .and_then(|values| values.split_once('-'))
            && sampled.insert("retention".into())
        {
            let bytes = bytes.parse::<usize>().unwrap();
            let rows = rows.parse::<usize>().unwrap();
            assert!(bytes > 0 && bytes <= 4 * 1024 * 1024 && rows == 11);
            println!("Renderer retained {bytes} encoded result bytes and {rows} rows.");
            load::memory("retention", engine);
        }
        assert!(!marker.starts_with("renderer-failed-"), "{marker}");
        if marker.starts_with("renderer-passed-") {
            load::memory("renderer-after-close", engine);
            println!("Mapped React PostgreSQL TLS: {marker}");
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "renderer timed out: {marker}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn check_design_policy(engine: &Engine, fixture: &PostgresFixture, read_only: bool) {
    let user = if read_only {
        "oxidex_reader"
    } else {
        "oxidex_probe"
    };
    let config = fixture.config_for(2, &fixture.password, user, read_only);
    let SessionReply::Opening(session) = fixture_session(
        engine,
        1,
        SessionOp::OpenCatalog {
            profile: 2,
            config: &config,
        },
    ) else {
        panic!("catalog admission")
    };
    assert_eq!(
        wait_for_session(engine, 1, session),
        SessionReply::State(SessionState::Connected)
    );
    let plan = br#"{"schema":"public","name":"probe","columns":[{"name":"id","kind":"integer","nullable":false,"primary":true}]}"#;
    let design = |apply, request: &[u8]| {
        fixture_session(
            engine,
            1,
            SessionOp::Design {
                session,
                apply,
                request,
            },
        )
    };
    let reject = SessionReply::Error(PublicError::Unauthorized);
    if read_only {
        assert_eq!(design(false, plan), reject);
        assert_eq!(design(true, plan), reject);
    } else {
        let invalid = SessionReply::Error(PublicError::InvalidInput);
        assert_eq!(design(true, plan), invalid);
        let columns: Vec<_> = (0..64).map(|i| serde_json::json!({
            "name": format!("{}{i:02}", "\"".repeat(61)), "kind":"text", "nullable":false, "primary":true
        })).collect();
        let mut wide = serde_json::json!({"schema":"public","name":"t","columns":columns});
        assert_eq!(design(false, wide.to_string().as_bytes()), invalid);
        for i in 32..64 {
            wide["columns"][i]["primary"] = false.into();
        }
        assert!(matches!(
            design(false, wide.to_string().as_bytes()),
            SessionReply::Preview(_)
        ));
        assert!(matches!(design(false, plan), SessionReply::Preview(_)));
        let changed = std::str::from_utf8(plan).unwrap().replace("probe", "other");
        assert_eq!(design(true, changed.as_bytes()), invalid);
        assert_eq!(design(true, plan), invalid);
    }
    assert_eq!(
        fixture_session(engine, 1, SessionOp::Close { session }),
        SessionReply::Closing
    );
    assert_eq!(
        wait_for_session(engine, 1, session),
        SessionReply::State(SessionState::Closed)
    );
}

fn check_catalog(view: &WebviewWindow, engine: &Engine, fixture: &PostgresFixture, exit: Exit) {
    let restricted = matches!(exit, Exit::Catalog(true));
    if !restricted {
        check_design_policy(engine, fixture, false);
        load::memory("catalog-baseline", engine);
    }
    let captures = std::env::var_os("OXIDEX_CATALOG_CAPTURES").map(std::path::PathBuf::from);
    if !restricted && captures.is_some() {
        view.eval("window.oxidexCaptureWorkspace = true").unwrap();
    }
    if restricted {
        view.eval("window.fixtureRestrictedCatalog = true").unwrap();
    }
    let cycles = matches!(exit, Exit::CatalogCycles);
    if cycles {
        view.eval("window.fixtureCatalogCycles = true").unwrap();
    }
    view.eval(include_str!("renderer-catalog.js")).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(if cycles { 240 } else { 60 });
    let mut handled = std::collections::BTreeSet::new();
    let mut holder = None;
    loop {
        let url = view.url().unwrap();
        let marker = url.fragment().unwrap_or_default();
        assert!(!marker.starts_with("catalog-failed-"), "{marker}");
        if marker == "catalog-passed" {
            println!("Catalog TLS fixture passed (restricted role: {restricted}).");
            return;
        }
        if handled.insert(marker.to_owned()) {
            if let Some(sample) = marker.strip_prefix("catalog-sample-")
                && ((cycles
                    && sample.len() <= 32
                    && sample
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-'))
                    || matches!(sample, "concurrent" | "disconnected")
                    || sample.strip_prefix("retained-").is_some_and(|count| {
                        count
                            .parse::<usize>()
                            .is_ok_and(|count| (450..=512).contains(&count))
                    }))
            {
                load::memory(marker, engine);
                view.eval(format!("window.fixtureCatalogSample = {sample:?}"))
                    .unwrap();
            }
            match marker {
                "catalog-edit-before-commit"
                | "catalog-edit-after-commit"
                | "catalog-edit-after-rollback"
                | "catalog-edit-concurrent"
                | "catalog-edit-after-conflict"
                | "catalog-edit-delete"
                | "catalog-edit-after-delete" => {
                    let session = holder.expect("second PostgreSQL session");
                    let current_note = match marker {
                        "catalog-edit-before-commit" => serde_json::json!({"text": "initial"}),
                        "catalog-edit-after-commit" | "catalog-edit-after-rollback" => {
                            serde_json::json!({"text": "committed ' value"})
                        }
                        "catalog-edit-delete" | "catalog-edit-after-delete" => {
                            serde_json::Value::Null
                        }
                        _ => serde_json::json!({"text": "concurrent"}),
                    };
                    let change = match marker {
                        "catalog-edit-concurrent" => Some(
                            "UPDATE \"Sales Ω\".editable_records SET note = 'concurrent' WHERE id = 1",
                        ),
                        "catalog-edit-delete" => {
                            Some("DELETE FROM \"Sales Ω\".editable_records WHERE id = 1")
                        }
                        _ => None,
                    };
                    if let Some(sql) = change {
                        let (_, terminal, _) =
                            execute_sql(engine, session, serde_json::json!({"script": sql}), 5000);
                        assert_eq!(terminal["outcome"], "succeeded");
                    }
                    let (row, terminal, _) = execute_sql(
                        engine,
                        session,
                        serde_json::json!({
                            "statement": {
                                "text": "SELECT (SELECT note FROM \"Sales Ω\".editable_records WHERE id = 1) IS NOT DISTINCT FROM $1::text",
                                "parameters": [current_note]
                            }
                        }),
                        5000,
                    );
                    assert_eq!(terminal["outcome"], "succeeded");
                    assert_eq!(row.unwrap()[0]["bool"], true);
                    if marker == "catalog-edit-after-delete" {
                        let (_, terminal, _) = execute_sql(
                            engine,
                            session,
                            serde_json::json!({
                                "script": "INSERT INTO \"Sales Ω\".editable_records VALUES (1, 'initial', 7)"
                            }),
                            5000,
                        );
                        assert_eq!(terminal["outcome"], "succeeded");
                    }
                    let step = marker.strip_prefix("catalog-edit-").unwrap();
                    view.eval(format!("window.fixtureEditStep = {step:?}"))
                        .unwrap();
                }
                "catalog-capture" => capture_workspace(view, captures.as_ref().unwrap()),
                "catalog-hold-connection" | "catalog-hold-edit-connection" => {
                    let session = fixture.open(engine, 1, 1, &fixture.password);
                    assert_eq!(
                        wait_for_session(engine, 1, session),
                        SessionReply::State(SessionState::Connected)
                    );
                    holder = Some(session);
                    view.eval("window.fixtureCatalogHeld = true").unwrap();
                }
                "catalog-release-connection" | "catalog-release-edit-connection" => {
                    let session = holder.take().unwrap();
                    assert_eq!(
                        engine.session(1, SessionOp::Close { session }).unwrap(),
                        SessionReply::Closing
                    );
                    let end = std::time::Instant::now() + Duration::from_secs(5);
                    loop {
                        match engine.session(1, SessionOp::State { session }).unwrap() {
                            SessionReply::State(SessionState::Closed) => break,
                            SessionReply::State(SessionState::Closing) => (),
                            other => panic!("unconfirmed quota fixture close: {other:?}"),
                        }
                        assert!(std::time::Instant::now() < end);
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    view.eval("window.fixtureCatalogHeld = false").unwrap();
                }
                "catalog-arm-revocation" => {
                    let session = fixture.open(engine, 1, 2, &fixture.password);
                    assert_eq!(
                        wait_for_session(engine, 1, session),
                        SessionReply::State(SessionState::Connected)
                    );
                    let (_, terminal, _) = execute_sql(
                        engine,
                        session,
                        serde_json::json!({
                            "script": "BEGIN; LOCK TABLE pg_catalog.pg_attribute IN ACCESS EXCLUSIVE MODE"
                        }),
                        2000,
                    );
                    assert_eq!(terminal["outcome"], "succeeded");
                    holder = Some(session);
                    view.eval("window.fixtureCatalogArmed = true").unwrap();
                }
                "catalog-revoke" => {
                    let session = holder.take().unwrap();
                    let end = std::time::Instant::now() + Duration::from_secs(4);
                    loop {
                        let (row, terminal, _) = execute_sql(
                            engine,
                            session,
                            serde_json::json!({
                                "statement": {"text": "SELECT EXISTS (SELECT FROM pg_stat_activity WHERE pid <> pg_backend_pid() AND query LIKE $1 AND wait_event_type = 'Lock')", "parameters": [{"text": "%FROM pg_catalog.pg_attribute AS a%"}]}
                            }),
                            1000,
                        );
                        assert_eq!(terminal["outcome"], "succeeded");
                        if row.unwrap()[0]["bool"] == true {
                            break;
                        }
                        assert!(
                            std::time::Instant::now() < end,
                            "metadata lookup did not block on the fixture lock"
                        );
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    assert_eq!(engine.control(Control::Document(2)), Ok(Reply::Ok));
                    println!(
                        "Document revoked while the catalog lookup was waiting on a PostgreSQL lock."
                    );
                }
                _ => (),
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "catalog fixture timed out at {marker}"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn check_read_only(view: &WebviewWindow, engine: &Engine, fixture: &PostgresFixture) {
    for (login, category) in [
        ("oxidex_probe", "elevated attributes"),
        (
            "oxidex_inherited",
            "write privileges through role membership",
        ),
        (
            "oxidex_owner",
            "relation ownership with ordinary grants revoked",
        ),
        ("oxidex_column_writer", "column-level write grant"),
        (
            "oxidex_definer",
            "executable data-changing SECURITY DEFINER function",
        ),
        (
            "oxidex_large_object",
            "built-in large-object creation grant",
        ),
        ("oxidex_enum_owner", "ENUM ownership"),
        ("oxidex_collation_owner", "collation ownership"),
        ("oxidex_parameter_setter", "configuration SET grant"),
        ("oxidex_foreign_user", "foreign server USAGE grant"),
    ] {
        let config = fixture.config_for(2, &fixture.password, login, true);
        let SessionReply::Opening(session) = engine
            .session(
                1,
                SessionOp::Open {
                    profile: 2,
                    config: &config,
                },
            )
            .unwrap()
        else {
            panic!("expected read-only admission attempt for {category}");
        };
        assert_eq!(
            wait_for_session(engine, 1, session),
            SessionReply::Error(PublicError::ReadOnlyRoleRequired),
            "{category}"
        );
        println!("Read-only admission rejected {category}.");
        assert_eq!(
            engine.session(1, SessionOp::State { session }).unwrap(),
            SessionReply::State(SessionState::Closed)
        );
    }
    check_design_policy(engine, fixture, true);
    view.eval(include_str!("renderer-read-only.js")).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(16);
    loop {
        let url = view.url().unwrap();
        let marker = url.fragment().unwrap_or_default();
        if marker == "read-only-passed" {
            break;
        }
        assert!(!marker.starts_with("read-only-failed-"), "{marker}");
        assert!(
            std::time::Instant::now() < deadline,
            "read-only fixture did not finish"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
    println!(
        "Read-only: elevated login rejected; PostgreSQL rejected writes under transaction policy and restricted credentials."
    );
}

fn capture_workspace(view: &WebviewWindow, directory: &std::path::Path) {
    use std::os::windows::ffi::OsStrExt;
    use webview2_com::{CapturePreviewCompletedHandler, Microsoft::Web::WebView2::Win32::*};
    use windows::{
        Win32::{
            System::Com::{IStream, STGC_DEFAULT, STGM_CREATE, STGM_SHARE_EXCLUSIVE, STGM_WRITE},
            UI::Shell::SHCreateStreamOnFileEx,
        },
        core::PCWSTR,
    };

    for (width, height, name, marker) in [
        (1280, 800, "sprint-04-desktop.png", "workspace-wide"),
        (
            360,
            320,
            "sprint-04-desktop-minimum.png",
            "workspace-minimum",
        ),
        (
            800,
            540,
            "sprint-04-desktop-compact.png",
            "workspace-compact",
        ),
    ] {
        view.set_size(tauri::LogicalSize::new(width, height))
            .unwrap();
        view.eval(format!(
            "setTimeout(() => {{
                const root = document.documentElement;
                location.hash = '{marker}-' + [innerWidth, innerHeight, root.scrollWidth, root.scrollHeight].join('-');
            }}, 150);"
        ))
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            let url = view.url().unwrap();
            if let Some(size) = url
                .fragment()
                .and_then(|part| part.strip_prefix(&format!("{marker}-")))
            {
                let expected = format!("{width}-{height}-{width}-{height}");
                assert_eq!(size, expected, "renderer viewport or document overflow");
                println!("Mapped production WebView2 fits {width} x {height}");
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "missing viewport marker {marker}"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
        let path = directory.join(name);
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        view.with_webview(move |platform| unsafe {
            let capture = || -> windows::core::Result<()> {
                let stream = SHCreateStreamOnFileEx(
                    PCWSTR(wide.as_ptr()),
                    (STGM_CREATE | STGM_SHARE_EXCLUSIVE | STGM_WRITE).0,
                    0,
                    true,
                    None::<&IStream>,
                )?;
                let output = stream.clone();
                let completed = send.clone();
                let callback = CapturePreviewCompletedHandler::create(Box::new(move |result| {
                    let _ = completed.send(result.and_then(|()| output.Commit(STGC_DEFAULT)));
                    Ok(())
                }));
                platform.controller().CoreWebView2()?.CapturePreview(
                    COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                    &stream,
                    &callback,
                )
            };
            if let Err(error) = capture() {
                let _ = send.send(Err(error));
            }
        })
        .unwrap();
        receive
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap();
        assert!(path.metadata().unwrap().len() > 1024);
        println!("Captured mapped production WebView2 at {width} x {height}: {name}");
    }
    view.eval("window.oxidexCaptureWorkspace = false").unwrap();
}

fn check_mapped_renderer(view: &WebviewWindow) {
    let deadline = std::time::Instant::now() + Duration::from_secs(6);
    loop {
        let url = view.url().unwrap();
        if matches!(
            url.fragment(),
            Some("mapped-policy-srcdoc" | "mapped-policy-no-srcdoc")
        ) {
            assert_eq!(url.origin().ascii_serialization(), "https://oxidex.invalid");
            println!("Mapped React policy probe: {}", url.fragment().unwrap());
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "compiled React and policy probe did not complete"
        );
        view.eval(
            r#"
            if (document.querySelector('h1')?.textContent === 'Oxidex' && !window.__mappedFixture) {
                window.__mappedFixture = true;
                const denied = new Set();
                const inlineFrame = document.createElement('iframe');
                inlineFrame.srcdoc = '<p id="inline-frame-marker">fixture</p>';
                document.body.append(inlineFrame);
                document.addEventListener('securitypolicyviolation', event => {
                    denied.add(event.effectiveDirective);
                    if (['connect-src','frame-src','worker-src'].every(key => denied.has(key))) {
                        setTimeout(() => { location.hash = inlineFrame.contentDocument?.getElementById('inline-frame-marker')
                            ? 'mapped-policy-srcdoc' : 'mapped-policy-no-srcdoc'; }, 200);
                    }
                });
                fetch('http://ipc.localhost/execute', {method:'POST',body:'{}'}).catch(() => {});
                const frame = document.createElement('iframe');
                frame.src = 'https://oxidex.invalid/index.html';
                document.body.append(frame);
                try { new Worker('https://oxidex.invalid/index.html'); } catch {}
            }
        "#,
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn wait_for_document(engine: &Engine, document: u64) {
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        match engine.control(Control::Open(document)) {
            Ok(Reply::Created(_)) => return,
            Ok(Reply::Denied) | Err(PublicError::Busy) => (),
            result => panic!("unexpected native document state {result:?}"),
        }
        assert!(
            std::time::Instant::now() < deadline,
            "document generation was never acknowledged"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn checked_renderer_denial(view: &WebviewWindow, marker: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    let hash = format!("denied-{marker}");
    let script = format!(
        r#"
        if (document.querySelector('h1')?.textContent === 'Oxidex' && !window.__denialFixture) {{
            window.__denialFixture = true;
            const invoke = window.__TAURI_INTERNALS__.invoke;
            Promise.all(['connect', 'execute', 'cancel', 'close'].map(command =>
                invoke(command, new Uint8Array([123, 125])).then(() => false, () => true)
            )).then(results => {{ if (results.every(Boolean)) location.hash = '{hash}'; }});
        }}
    "#
    );
    loop {
        let url = view.url().unwrap();
        if url.fragment() == Some(hash.as_str()) {
            let origin = if tauri::is_dev() {
                "http://127.0.0.1:5173"
            } else {
                "http://tauri.localhost"
            };
            assert_eq!(url.origin().ascii_serialization(), origin);
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "renderer deny checks did not complete"
        );
        view.eval(&script).unwrap();
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn start_active_query(engine: &Engine, fixture: &PostgresFixture, document: u64) -> (u64, u64) {
    let session = fixture.open(engine, document, 1, &fixture.password);
    let observer = fixture.open(engine, document, 2, &fixture.password);
    for id in [session, observer] {
        assert_eq!(
            wait_for_session(engine, document, id),
            SessionReply::State(SessionState::Connected)
        );
    }
    let sql = "SELECT pg_sleep(4) /* WebView2 lifecycle fixture */";
    let query = start_for(
        engine,
        document,
        session,
        serde_json::json!({"script":sql}),
        10_000,
    );
    wait_for_sleep(engine, document, observer, sql);
    (session, query)
}
