//! Run only via experiments/ipc-transport.ps1, one WebView2 process group per case.
use super::*;
use std::{io, sync::Arc, time::Duration};
use tauri::{
    Manager, WebviewWindowBuilder,
    http::Response,
    utils::{acl::ExecutionContext, config::Csp},
    webview::PageLoadEvent,
};

#[derive(Clone, Copy, PartialEq)]
enum Route {
    Raw,
    Json,
    Fallback,
    ByteFallback,
    Override,
}

fn barrier(name: &str) {
    println!("A21_{name}");
    let mut line = String::new();
    io::stdin().read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "continue");
}

#[test]
#[ignore = "requires the bounded Windows A21 runner"]
fn measure_ingress() {
    static FILTER: core::DriverLogFilter = core::DriverLogFilter(None);
    FILTER.install().unwrap();
    let route = match std::env::var("OXIDEX_ROUTE").unwrap().as_str() {
        "raw" => Route::Raw,
        "json" => Route::Json,
        "fallback" => Route::Fallback,
        "bytes" => Route::ByteFallback,
        "override" => Route::Override,
        _ => panic!("unknown test route"),
    };
    let bytes: usize = std::env::var("OXIDEX_BYTES").unwrap().parse().unwrap();
    let count: usize = std::env::var("OXIDEX_COUNT").unwrap().parse().unwrap();
    assert!(matches!(
        bytes,
        262144 | 262145 | 1048576 | 4194304 | 16777216
    ));
    assert!(count == 1 || (count == 4 && bytes == 1048576));
    assert!(route != Route::ByteFallback || (bytes == 262144 && count == 1));
    let directory = std::path::PathBuf::from(std::env::var_os("OXIDEX_PROFILE").unwrap());
    assert!(directory.is_absolute() && directory.read_dir().unwrap().next().is_none());

    let mut context = tauri::generate_context!();
    for name in ["sample", "complete"] {
        context
            .runtime_authority_mut()
            .__allow_command(name.into(), ExecutionContext::Local);
    }
    let fallback = matches!(route, Route::Fallback | Route::ByteFallback);
    if !fallback {
        let Some(Csp::Policy(csp)) = &mut context.config_mut().app.security.csp else {
            panic!()
        };
        *csp = csp.replace("connect-src 'none'", "connect-src http://ipc.localhost");
    }

    let seen = Arc::new(AtomicUsize::new(0));
    let mut builder = tauri::Builder::default()
        .any_thread()
        .manage(Ingress::default());
    if route == Route::Override {
        let posts = seen.clone();
        // Deliberately omit CORS on the POST. The stock sender retries via WebMessage.
        builder = builder.register_uri_scheme_protocol("ipc", move |_, request| {
            if request.method() == "OPTIONS" {
                return Response::builder()
                    .header("Access-Control-Allow-Origin", "http://tauri.localhost")
                    .header("Access-Control-Allow-Methods", "POST")
                    .header("Access-Control-Allow-Headers", "*")
                    .body(Vec::<u8>::new())
                    .unwrap();
            }
            if request.method() == "POST" && request.body().len() == bytes {
                posts.fetch_add(1, Ordering::Relaxed);
            }
            Response::builder().status(413).body(Vec::new()).unwrap()
        });
    }

    let script = format!(
        r#"
        (async () => {{
            const invoke = window.__TAURI_INTERNALS__.invoke;
            const size = {bytes};
            function send() {{
                const payload = {payload};
                return invoke('sample', payload).then(() => 'accepted', error => error);
            }}
            const results = await Promise.all(Array.from({{ length: {count} }}, send));
            await invoke('complete', results.every(result => result === '{expected}'));
        }})()
    "#,
        payload = match route {
            Route::Raw => r#"new TextEncoder().encode('{"close":{"sessionId":"2"}}'.padEnd(size))"#,
            Route::ByteFallback => "new Uint8Array(size)",
            _ => "'x'.repeat(size - 2)",
        },
        expected = match route {
            Route::Raw if bytes == preflight::MESSAGE => "accepted",
            Route::Raw => "limitExceeded",
            _ => "rawRequired",
        }
    );
    let app = builder
        .invoke_handler(move |invoke| {
            let view = invoke.message.webview();
            let body = invoke.message.payload();
            if invoke.message.command() == "complete" {
                let expected = count + usize::from(route == Route::Override);
                if !matches!(body, InvokeBody::Json(Json::Bool(true)))
                    || seen.load(Ordering::Relaxed) != expected
                {
                    view.app_handle().exit(2);
                    return true;
                }
                let handle = view.app_handle().clone();
                invoke.resolver.resolve(());
                std::thread::spawn(move || {
                    barrier("DONE");
                    handle.exit(42);
                });
                return true;
            }
            let through_fetch = invoke.message.headers().contains_key("content-type");
            let correct = match body {
                InvokeBody::Raw(data) => {
                    route == Route::Raw && through_fetch && data.len() == bytes
                }
                InvokeBody::Json(Json::String(data)) => {
                    data.len() == bytes - 2
                        && match route {
                            Route::Json => through_fetch,
                            Route::Fallback | Route::Override => !through_fetch,
                            _ => false,
                        }
                }
                InvokeBody::Json(Json::Array(values)) => {
                    route == Route::ByteFallback && !through_fetch && values.len() == bytes
                }
                _ => false,
            };
            if !correct || invoke.message.command() != "sample" {
                view.app_handle().exit(3);
                return true;
            }
            seen.fetch_add(1, Ordering::Relaxed);
            let url = view.url().unwrap();
            let window = view.window();
            let caller = Caller {
                window: window.label(),
                webview: view.label(),
                origin: &url,
                document: id(1),
                acl_allowed: invoke.acl.is_some(),
            };
            match view
                .state::<Ingress>()
                .inspect(&caller, Some(&session()), body)
            {
                Ok(()) => invoke.resolver.resolve(()),
                Err(error) => invoke.resolver.reject(error),
            }
            true
        })
        .setup(move |app| {
            let started = std::sync::atomic::AtomicBool::new(false);
            WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .visible(false)
                .data_directory(directory)
                .on_page_load(move |view, page| {
                    if page.event() == PageLoadEvent::Finished
                        && !started.swap(true, Ordering::Relaxed)
                    {
                        let script = script.clone();
                        std::thread::spawn(move || {
                            barrier("READY");
                            view.eval(script).unwrap();
                        });
                    }
                })
                .build()?;
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(30));
                handle.exit(4);
            });
            Ok(())
        })
        .build(context)
        .unwrap();
    assert_eq!(app.run_return(|_, _| {}), 42);
}
