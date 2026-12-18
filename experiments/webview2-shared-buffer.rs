//! Isolated API contract probe. It never starts the engine or grants IPC commands.
use std::{cell::Cell, rc::Rc, time::Duration};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, webview::NewWindowResponse};
use webview2_com::{
    ExecuteScriptCompletedHandler, Microsoft::Web::WebView2::Win32::*,
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    WebMessageReceivedEventHandler, take_pwstr,
};
use windows::core::{BOOL, Error, Interface, PCWSTR, PWSTR, Result, w};

const LIMIT: usize = oxidex_desktop::ipc::MAX_REQUEST;
const HEADER: usize = 4;
const PAGE: PCWSTR = w!(r#"<!doctype html>
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; connect-src 'none'">
<script>
globalThis.fixture = {received:false, outbound:false};
chrome.webview.addEventListener('sharedbufferreceived', event => {
    const buffer = event.getBuffer();
    const bytes = new Uint8Array(buffer);
    const length = bytes.length - 4;
    bytes.fill(32, 4);
    bytes.set(new TextEncoder().encode('{"close":{"sessionId":"2"}}'), 4);
    new DataView(buffer).setUint32(0, length, true);
    fixture.buffer = buffer;
    fixture.received = true;
});
try {
    chrome.webview.postMessage('fixture-control');
    fixture.outbound = true;
} catch {}
</script>"#);

// The fixture reads process counters only. The pinned Windows binding does not
// enable PSAPI for this binary.
#[repr(C)]
#[derive(Default)]
struct Memory {
    size: u32,
    faults: u32,
    peak_working_set: usize,
    working_set: usize,
    pool: [usize; 4],
    pagefile: usize,
    peak_pagefile: usize,
    private_commit: usize,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn K32GetProcessMemoryInfo(
        process: windows::Win32::Foundation::HANDLE,
        counters: *mut Memory,
        size: u32,
    ) -> BOOL;
}

fn memory(phase: &str) {
    let mut counters = Memory {
        size: size_of::<Memory>() as u32,
        ..Default::default()
    };
    if unsafe {
        K32GetProcessMemoryInfo(
            windows::Win32::System::Threading::GetCurrentProcess(),
            &mut counters,
            size_of::<Memory>() as u32,
        )
    }
    .as_bool()
    {
        println!(
            "host_memory phase={phase} working_set={} private_commit={}",
            counters.working_set, counters.private_commit
        );
    }
}

// Never borrow the mapping as a Rust slice. Only validate a fixed process-owned copy.
fn snapshot(buffer: &ICoreWebView2SharedBuffer) -> Result<Vec<u8>> {
    let mut bytes = vec![0; HEADER + LIMIT];
    let mut count = 0;
    unsafe {
        buffer
            .OpenStream()?
            .Read(
                bytes.as_mut_ptr().cast(),
                bytes.len() as u32,
                Some(&mut count),
            )
            .ok()?;
    }
    if count as usize != bytes.len() {
        return Err(Error::empty());
    }
    Ok(bytes)
}

fn record(bytes: &[u8]) -> Option<&[u8]> {
    let length = u32::from_le_bytes(bytes.get(..HEADER)?.try_into().ok()?) as usize;
    if !(1..=LIMIT).contains(&length) {
        return None;
    }
    bytes.get(HEADER..HEADER + length)
}

fn eval(
    web: &ICoreWebView2,
    script: PCWSTR,
    done: impl FnOnce(String) -> Result<()> + 'static,
) -> Result<()> {
    unsafe {
        web.ExecuteScript(
            script,
            &ExecuteScriptCompletedHandler::create(Box::new(move |status, result| {
                if let Err(error) = status.and_then(|()| done(result)) {
                    eprintln!("Fixture script check failed: {error:?}");
                    std::process::exit(2);
                }
                Ok(())
            })),
        )
    }
}

#[derive(Default)]
struct Document {
    navigation: Cell<u64>,
    reply: Cell<Option<u64>>,
    messages: Cell<u32>,
}

struct Credit {
    buffer: ICoreWebView2SharedBuffer,
    document: Rc<Document>,
    navigation: u64,
}

fn observe(window: WebviewWindow, credit: Credit, enabled: bool, posted: bool) {
    // A barrier on the existing STA is scheduled by the fixture. No renderer
    // notification, timeout or COM wait blocks the message loop.
    thread_local! {
        static BUFFER: std::cell::RefCell<Option<Credit>> =
            const { std::cell::RefCell::new(None) };
    }
    BUFFER.with(|slot| slot.replace(Some(credit)));
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        let callback_window = window.clone();
        window.with_webview(move |platform| {
            let result = (|| {
                let Credit { buffer, document, navigation } = BUFFER.with(|slot| slot.take()).ok_or_else(Error::empty)?;
                let web = unsafe { platform.controller().CoreWebView2()? };
                let callback_web = web.clone();
                eval(&web, w!("[fixture.received,fixture.outbound]"), move |flags| {
                    if navigation != document.navigation.get() {
                        unsafe { buffer.Close()? };
                        return Err(Error::empty());
                    }
                    let bytes = snapshot(&buffer)?;
                    let accepted = record(&bytes).is_some_and(|body| oxidex_desktop::ipc::validate_probe(body).is_ok());
                    memory("after-owned-snapshot");
                    println!("messages_enabled={enabled} post_ok={posted} renderer={flags} inbound={} exact_record={accepted}", document.messages.get());
                    if document.messages.get() != u32::from(enabled)
                        || (enabled && (flags != "[true,true]" || !posted || !accepted))
                        || accepted != flags.starts_with("[true,")
                    {
                        return Err(Error::empty());
                    }
                    if !accepted {
                        unsafe { buffer.Close()? };
                        callback_window.app_handle().exit(42);
                        return Ok(());
                    }
                    let next_web = callback_web.clone();
                    eval(&callback_web, w!("new DataView(fixture.buffer).setUint32(0, fixture.buffer.byteLength - 3, true); true"), move |_| {
                        let oversized = snapshot(&buffer)?;
                        if record(&oversized).is_some() {
                            return Err(Error::empty());
                        }
                        println!("over_limit_rejected=true");
                        unsafe { buffer.Close()? };
                        if snapshot(&buffer).is_ok() {
                            return Err(Error::empty());
                        }
                        memory("after-host-close");
                        let replacement = next_web.clone();
                        eval(&next_web, w!("(() => {const byte = new Uint8Array(fixture.buffer)[4]; chrome.webview.releaseBuffer(fixture.buffer); return [byte, fixture.buffer.byteLength];})()"), move |value| {
                            if value != "[123,0]" {
                                return Err(Error::empty());
                            }
                            println!("renderer_mapping_readable_after_host_close=true released_buffer_detached=true");
                            // A result stamped for this native navigation is still pending
                            // when the fixture replaces the document with the same URL.
                            document.reply.set(Some(navigation));
                            unsafe { replacement.NavigateToString(PAGE) }
                        })
                    })
                })
            })();
            if let Err(error) = result {
                eprintln!("Observation failed: {error:?}");
                window_failure(&platform);
            }
        }).unwrap();
    });
}

fn window_failure(platform: &tauri::webview::PlatformWebview) {
    let _ = unsafe { platform.controller().Close() };
    std::process::exit(2);
}

fn install(
    platform: &tauri::webview::PlatformWebview,
    window: WebviewWindow,
    enabled: bool,
) -> Result<()> {
    unsafe {
        let web = platform.controller().CoreWebView2()?;
        let environment = platform.environment();
        let mut version = PWSTR::null();
        environment.BrowserVersionString(&mut version)?;
        println!("WebView2 {}", take_pwstr(version));
        let settings = web.Settings()?;
        settings.SetIsWebMessageEnabled(enabled)?;
        let mut actual = BOOL::default();
        settings.IsWebMessageEnabled(&mut actual)?;
        if actual.as_bool() != enabled {
            return Err(Error::empty());
        }
        let filters = web.cast::<ICoreWebView2_22>()?;
        for prefix in [w!("http://ipc.*"), w!("http://tauri.*")] {
            filters.RemoveWebResourceRequestedFilterWithRequestSourceKinds(
                prefix,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        }
        println!("stock_resource_filters_removed=true");
        let document = Rc::new(Document::default());
        web.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new({
                let document = document.clone();
                move |_, args| {
                    let mut navigation = 0;
                    args.ok_or_else(Error::empty)?
                        .NavigationId(&mut navigation)?;
                    document.navigation.set(navigation);
                    Ok(())
                }
            })),
            &mut 0,
        )?;
        web.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new({
                let document = document.clone();
                move |_, _| {
                    document.messages.set(document.messages.get() + 1);
                    Ok(())
                }
            })),
            &mut 0,
        )?;
        let ready = Rc::new(Cell::new(false));
        web.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |web, args| {
                let web = web.ok_or_else(Error::empty)?;
                let args = args.ok_or_else(Error::empty)?;
                let mut success = BOOL::default();
                args.IsSuccess(&mut success)?;
                if !success.as_bool() {
                    eprintln!("Fixture navigation did not complete successfully.");
                    return Err(Error::empty());
                }
                let mut navigation = 0;
                args.NavigationId(&mut navigation)?;
                if let Some(previous) = document.reply.take() {
                    if previous == navigation || navigation != document.navigation.get() {
                        return Err(Error::empty());
                    }
                    println!("replacement_navigation_distinct=true stale_reply_discarded=true");
                    window.app_handle().exit(42);
                    return Ok(());
                }
                let probe_web = web.clone();
                let environment = environment.clone();
                let ready = ready.clone();
                let document = document.clone();
                let window = window.clone();
                eval(&web, w!("typeof fixture === 'object'"), move |loaded| {
                    if loaded != "true"
                        || navigation != document.navigation.get()
                        || ready.replace(true)
                    {
                        return Ok(());
                    }
                    memory("before-buffer");
                    let buffer = environment
                        .cast::<ICoreWebView2Environment12>()?
                        .CreateSharedBuffer((HEADER + LIMIT) as u64)?;
                    let posted = probe_web
                        .cast::<ICoreWebView2_17>()?
                        .PostSharedBufferToScript(
                            &buffer,
                            COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_WRITE,
                            PCWSTR::null(),
                        );
                    if let Err(ref error) = posted {
                        println!("post_hresult=0x{:08x}", error.code().0 as u32);
                    }
                    observe(
                        window,
                        Credit {
                            buffer,
                            document,
                            navigation,
                        },
                        enabled,
                        posted.is_ok(),
                    );
                    Ok(())
                })
            })),
            &mut 0,
        )?;
        web.NavigateToString(PAGE)
    }
}

fn main() {
    let enabled = std::env::args().nth(1).as_deref() == Some("enabled");
    let app = tauri::Builder::default()
        .setup(move |app| {
            let window = WebviewWindowBuilder::new(
                app,
                "shared-buffer-fixture",
                WebviewUrl::External("about:blank".parse()?),
            )
            .data_directory(
                std::env::var_os("OXIDEX_SHARED_FIXTURE_DIR")
                    .expect("run with the fixture runner")
                    .into(),
            )
            .visible(false)
            // NavigateToString may present a data URL to the Wry navigation hook.
            .on_navigation(|url| url.as_str() == "about:blank" || url.scheme() == "data")
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .build()?;
            let callback_window = window.clone();
            window.with_webview(move |platform| {
                if let Err(error) = install(&platform, callback_window, enabled) {
                    eprintln!("Setup failed: {error:?}");
                    window_failure(&platform);
                }
            })?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .unwrap();
    assert_eq!(app.run_return(|_, _| {}), 42);
}
