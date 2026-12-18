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
    ConsumerLoss,
    RendererLoss,
    DesktopLoss,
    #[cfg(feature = "profile-review")]
    Dialog(bool),
    #[cfg(feature = "profile-review")]
    DialogCodec(bool),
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
    let app = desktop::builder(engine)
        .any_thread()
        .setup(move |app| {
            #[cfg(feature = "profile-review")]
            let credentials = |with_ca: bool| desktop::DialogFixture {
                endpoint: format!("oxidex_probe@127.0.0.1:{}/oxidex_probe", fixture.port),
                password: fixture.password.clone(),
                private_ca: with_ca.then(|| fixture.ca.clone()),
            };
            #[cfg(feature = "profile-review")]
            if let Exit::DialogCodec(with_ca) = exit {
                app.manage(
                    desktop::fixture_credential_result(&credentials(with_ca))
                        .expect("credential conversion accepted")
                        .expect("native grant issued"),
                );
            }
            if !tauri::is_dev()
                && matches!(
                    exit,
                    Exit::Renderer
                        | Exit::ConsumerLoss
                        | Exit::RendererLoss
                        | Exit::DesktopLoss
                        | Exit::EngineLoss
                )
            {
                app.manage(
                    desktop::RendererGrant::new(fixture.config(1, &fixture.password))
                        .expect("valid native TLS profile"),
                );
            }
            #[cfg(feature = "profile-review")]
            let test_dialog = if let Exit::Dialog(_) = exit {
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
    receiver
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
        .join()
        .unwrap()
        .unwrap();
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
    let engine = app.state::<Engine>();
    wait_for_document(&engine, 1);
    let view = app.get_webview_window("main").unwrap();
    assert_eq!(view.label(), "main");
    if tauri::is_dev() {
        checked_renderer_denial(&view, "before");
    } else {
        check_mapped_renderer(&view);
    }
    if matches!(exit, Exit::Renderer) {
        check_renderer_postgres(&view, &engine);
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
          (await wait(() => button('Open session'))).click();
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
          location.hash = text('db-batch').includes('"bool":true') ? 'dialog-verified-tls' : 'dialog-tls-unconfirmed';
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
    view.eval(include_str!("renderer-check.js")).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    let mut sampled = std::collections::BTreeSet::new();
    loop {
        let url = view.url().unwrap();
        let marker = url.fragment().unwrap_or_default();
        if let Some(scenario) = marker.strip_prefix("renderer-sample-")
            && matches!(scenario, "pressure" | "paused" | "concurrent")
            && sampled.insert(scenario.to_owned())
        {
            load::memory(scenario, engine);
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
