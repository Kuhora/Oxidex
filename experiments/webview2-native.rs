//! Windows-only A21 experiment. No commands or session state. Run via webview2-native.ps1.
use oxidex_desktop::ipc::PublicError;
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::RefCell,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
};
use tauri::{
    WebviewUrl, WebviewWindowBuilder,
    webview::{NewWindowResponse, PageLoadEvent},
};
use webview2_com::{
    Microsoft::Web::WebView2::Win32::*, WebMessageReceivedEventHandler,
    WebResourceRequestedEventHandler, take_pwstr,
};
use windows::{
    Win32::{System::Threading::GetCurrentProcess, UI::Shell::SHCreateMemStream},
    core::{BOOL, Interface, PWSTR, Result, w},
};

#[path = "../src-tauri/src/ipc/preflight.rs"]
mod preflight;
use preflight::MESSAGE;

const PAGE: &str = "https://a21.invalid/";
const SAMPLE: &[u8] = br#"{"probe":true}"#;
static MAX: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);
static READY: AtomicBool = AtomicBool::new(false);

struct Count;
#[global_allocator]
static ALLOC: Count = Count;

// The default realloc and alloc_zeroed both pass through alloc. Native COM does not.
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        MAX.fetch_max(layout.size(), SeqCst);
        TOTAL.fetch_add(layout.size(), SeqCst);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

// PROCESS_MEMORY_COUNTERS. The locked windows features omit System::ProcessStatus.
#[repr(C)]
#[derive(Default)]
struct Memory {
    size: u32,
    faults: u32,
    peak_ws: usize,
    ws: usize,
    pool: [usize; 4],
    commit: usize,
    peak_commit: usize,
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn K32GetProcessMemoryInfo(
        handle: windows::Win32::Foundation::HANDLE,
        data: *mut Memory,
        size: u32,
    ) -> BOOL;
}

fn memory(at: &str) -> Result<()> {
    let mut m = Memory {
        size: size_of::<Memory>() as u32,
        ..Default::default()
    };
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m, m.size).ok()? };
    println!(
        "{at} ws={} peak_ws={} commit={} peak_commit={}",
        m.ws, m.peak_ws, m.commit, m.peak_commit
    );
    Ok(())
}

const JS: &str = r#"
(async () => {
  const post = async (path, body, expected = 204) => {
    const res = await fetch(path, {method:'POST',body});
    if (res.status !== expected) throw Error('unexpected response');
  };
  const attempt = send => {
    try { send(); return 'returned'; } catch { return 'threw'; }
  };
  const direct = attempt(() => window.chrome.webview.postMessage('{}'));
  const wrapper = attempt(() => window.ipc.postMessage('{}'));
  await post('/messages?'+direct+'-'+wrapper);
  const sample = n => new TextEncoder().encode('{"probe":true}'.padEnd(n));
  if (!sessionStorage.reloaded) {
    await post('/small', sample(0));
    await post('/limit', sample(262144));
    await post('/over', sample(262145), 413);
    await post('/arm');
    await post('/large', new Uint8Array(16777216), 413);
    await post('/observed');
    await Promise.all(Array.from({length:4}, () => post('/burst', sample(262144))));
    sessionStorage.reloaded = 'yes';
    location.reload();
  } else {
    await post('/again', sample(0));
    await post('/stop');
    await post('/late', sample(262144), 503);
    await post('/done');
  }
})().catch(() => fetch('/failure'));
"#;

fn response(
    env: &ICoreWebView2Environment,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    status: i32,
) -> Result<()> {
    unsafe {
        let stream = if status == 200 {
            SHCreateMemStream(Some(b"<!doctype html><title>Probe</title>"))
        } else {
            None
        };
        let response = env.CreateWebResourceResponse(stream.as_ref(), status, w!("Probe"),
            w!("Content-Type: text/html\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'none'; connect-src 'self'; base-uri 'none'; form-action 'none'"))?;
        args.SetResponse(&response)
    }
}

fn read(request: &ICoreWebView2WebResourceRequest, large: bool) -> Result<Vec<u8>> {
    let stream = unsafe { request.Content()? };
    if large {
        memory("content")?;
    }
    let mut buf = vec![0u8; MESSAGE + 1];
    let mut len = 0;
    while len < buf.len() {
        let remaining = &mut buf[len..];
        let mut n = 0;
        unsafe {
            stream
                .Read(
                    remaining.as_mut_ptr().cast(),
                    remaining.len() as u32,
                    Some(&mut n),
                )
                .ok()?
        };
        if n == 0 {
            break;
        }
        len = len
            .checked_add(n as usize)
            .filter(|&x| x <= buf.len())
            .ok_or_else(windows::core::Error::empty)?;
    }
    buf.truncate(len);
    Ok(buf)
}

const STEPS: &[&str] = &[
    "", "messages", "small", "limit", "over", "arm", "large", "observed", "burst", "burst",
    "burst", "burst", "", "messages", "again", "stop", "late", "done",
];

#[derive(Default)]
struct Probe {
    step: usize,
    pending: Vec<(
        ICoreWebView2WebResourceRequestedEventArgs,
        ICoreWebView2Deferral,
    )>,
    stopped: bool,
}

impl Probe {
    fn handle(
        &mut self,
        env: &ICoreWebView2Environment,
        args: ICoreWebView2WebResourceRequestedEventArgs,
        app: &tauri::AppHandle,
    ) -> Result<()> {
        // The STA serializes callbacks. A deferred request keeps its slot until Complete.
        if self.pending.len() >= 4 {
            return response(env, &args, 429);
        }
        let expected = STEPS
            .get(self.step)
            .ok_or_else(windows::core::Error::empty)?;
        if *expected == "large" {
            memory("callback")?;
        }
        let request = unsafe { args.Request()? };
        let mut uri = PWSTR::null();
        unsafe {
            request.Uri(&mut uri)?;
        }
        let url = take_pwstr(uri);
        let route = url
            .strip_prefix(PAGE)
            .ok_or_else(windows::core::Error::empty)?;
        if route == "favicon.ico" {
            return response(env, &args, 404);
        }
        if *expected == "messages" {
            let outcome = match route {
                "messages?returned-returned" => "returned/returned",
                "messages?returned-threw" => "returned/threw",
                "messages?threw-returned" => "threw/returned",
                "messages?threw-threw" => "threw/threw",
                _ => return Err(windows::Win32::Foundation::E_FAIL.into()),
            };
            self.step += 1;
            println!("direct/wrapper={outcome}");
            return response(env, &args, 204);
        }
        if route != *expected {
            eprintln!(
                "unexpected request at step {}, JS failure={}",
                self.step,
                route == "failure"
            );
            return Err(windows::core::Error::empty());
        }
        self.step += 1;
        match route {
            "" => return response(env, &args, 200),
            "arm" => {
                memory("before")?;
                MAX.store(0, SeqCst);
                TOTAL.store(0, SeqCst);
            }
            "observed" => {
                let total = TOTAL.load(SeqCst);
                println!("rust_max={} rust_total={total}", MAX.load(SeqCst));
                memory("after")?;
                if total >= 16 * 1024 * 1024 {
                    return Err(windows::core::Error::empty());
                }
            }
            "stop" => {
                self.stopped = true;
                READY.store(false, SeqCst);
            }
            "done" if self.stopped => {
                response(env, &args, 204)?;
                println!("reload and late request verified");
                app.exit(42);
                return Ok(());
            }
            _ if self.stopped => {
                println!("stopped read=0");
                return response(env, &args, 503);
            }
            _ => {
                let data = read(&request, route == "large")?;
                let n = data.len();
                println!("{route} read={n} capacity={}", data.capacity());
                if route == "large" {
                    memory("read")?;
                }
                let size = match route {
                    "limit" | "burst" => MESSAGE,
                    "over" | "large" => MESSAGE + 1,
                    _ => SAMPLE.len(),
                };
                if n != size {
                    return Err(windows::core::Error::empty());
                }
                if n > MESSAGE {
                    return response(env, &args, 413);
                }
                if preflight::check(&data).is_err() || data.trim_ascii() != SAMPLE {
                    return Err(windows::core::Error::empty());
                }
                if route == "burst" {
                    let deferral = unsafe { args.GetDeferral()? };
                    self.pending.push((args, deferral));
                    if self.pending.len() == 4 {
                        println!("outstanding=4");
                        for (event, deferral) in self.pending.drain(..) {
                            response(env, &event, 204)?;
                            unsafe {
                                deferral.Complete()?;
                            }
                        }
                    }
                    return Ok(());
                }
            }
        }
        response(env, &args, 204)
    }
}

fn install(platform: tauri::webview::PlatformWebview, app: tauri::AppHandle) -> Result<()> {
    // All COM references stay on the webview STA for the controller's lifetime.
    unsafe {
        let web = platform.controller().CoreWebView2()?;
        let env = platform.environment();
        let settings = web.Settings()?;
        settings.SetIsWebMessageEnabled(false)?;
        let mut enabled = BOOL::default();
        settings.IsWebMessageEnabled(&mut enabled)?;
        if enabled.as_bool() {
            return Err(windows::core::Error::empty());
        }
        let filters = web.cast::<ICoreWebView2_22>()?;
        let contexts = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
        let sources = COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL;
        for prefix in [w!("http://ipc.*"), w!("http://tauri.*")] {
            filters.RemoveWebResourceRequestedFilterWithRequestSourceKinds(
                prefix, contexts, sources,
            )?;
        }
        filters.AddWebResourceRequestedFilterWithRequestSourceKinds(
            w!("https://a21.invalid/*"),
            contexts,
            sources,
        )?;
        let mut token = 0;
        let failure = app.clone();
        web.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(move |_, _| {
                failure.exit(3);
                Ok(())
            })),
            &mut token,
        )?;
        let state = RefCell::new(Probe::default());
        web.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let result = state
                    .try_borrow_mut()
                    .map_err(|_| windows::core::Error::empty())
                    .and_then(|mut probe| {
                        probe.handle(&env, args.ok_or_else(windows::core::Error::empty)?, &app)
                    });
                if let Err(e) = result {
                    eprintln!("probe failure {e:?}");
                    app.exit(2);
                }
                Ok(())
            })),
            &mut token,
        )?;
        READY.store(true, SeqCst);
        web.Navigate(w!("https://a21.invalid/"))
    }
}

fn main() {
    static FILTER: oxidex_core::execution::DriverLogFilter =
        oxidex_core::execution::DriverLogFilter(None);
    FILTER.install().unwrap();
    let app = tauri::Builder::default()
        .setup(|app| {
            let handle = app.handle().clone();
            let window = WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::External("about:blank".parse()?),
            )
            .visible(false)
            .data_directory(
                std::env::var_os("OXIDEX_PROBE_DIR")
                    .expect("run via PowerShell")
                    .into(),
            )
            .on_navigation(|url| {
                url.as_str() == "about:blank" || (READY.load(SeqCst) && url.as_str() == PAGE)
            })
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .on_page_load(|view, event| {
                if event.event() == PageLoadEvent::Finished
                    && event.url().as_str() == PAGE
                    && READY.load(SeqCst)
                {
                    view.eval(JS).unwrap();
                }
            })
            .build()?;
            window.with_webview(move |p| {
                if let Err(e) = install(p, handle.clone()) {
                    eprintln!("setup failed {e:?}");
                    handle.exit(1);
                }
            })?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .unwrap();
    assert_eq!(app.run_return(|_, _| {}), 42);
}
