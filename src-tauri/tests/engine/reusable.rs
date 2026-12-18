//! A fixed-pool handshake on the mapped React controller. No database dispatch.
use super::*;
use std::{cell::RefCell, sync::mpsc, time::Instant};
use webview2_com::{ExecuteScriptCompletedHandler, Microsoft::Web::WebView2::Win32::*};
use windows::{
    Win32::System::Com::STREAM_SEEK_SET,
    core::{Interface, w},
};

const CAP: usize = oxidex_desktop::ipc::MAX_REQUEST;
struct Bank(ICoreWebView2SharedBuffer);

impl Drop for Bank {
    fn drop(&mut self) {
        let _ = unsafe { self.0.Close() };
    }
}

impl Bank {
    fn read(&self, offset: i64, bytes: &mut [u8]) {
        let mut count = 0;
        unsafe {
            let stream = self.0.OpenStream().unwrap();
            stream.Seek(offset, STREAM_SEEK_SET, None).unwrap();
            stream
                .Read(
                    bytes.as_mut_ptr().cast(),
                    bytes.len() as u32,
                    Some(&mut count),
                )
                .ok()
                .unwrap();
        }
        assert_eq!(count as usize, bytes.len());
    }

    fn write_word(&self, offset: i64, value: u32) {
        let bytes = value.to_le_bytes();
        let mut count = 0;
        unsafe {
            let stream = self.0.OpenStream().unwrap();
            stream.Seek(offset, STREAM_SEEK_SET, None).unwrap();
            stream
                .Write(bytes.as_ptr().cast(), 4, Some(&mut count))
                .ok()
                .unwrap();
        }
        assert_eq!(count, 4);
    }
}

struct Pool {
    request: Bank,
    credit: Bank,
    next: u32,
    rejected: u32,
    duplicates: u32,
    oversized: u32,
}

impl Pool {
    fn poll(&mut self) -> bool {
        let mut header = [0; 8];
        self.request.read(0, &mut header);
        let sequence = u32::from_le_bytes(header[..4].try_into().unwrap());
        if sequence == 0 {
            return false;
        }
        if sequence < self.next {
            self.duplicates += 1;
            return false;
        }
        if sequence != self.next {
            self.rejected += 1;
            return false;
        }
        let length = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
        if !(1..=CAP).contains(&length) {
            self.oversized += 1;
            return false;
        }
        let mut data = vec![0; length];
        self.request.read(8, &mut data);
        let mut again = [0; 8];
        self.request.read(0, &mut again);
        if header != again {
            return false;
        }
        assert!(oxidex_desktop::ipc::validate_probe(&data).is_ok());
        if sequence == 1 {
            assert_eq!(data.len(), CAP);
        }
        self.next += 1;
        self.credit.write_word(4, sequence);
        self.credit.write_word(0, self.next);
        self.next == 34
    }
}

thread_local! {
    static POOL: RefCell<Option<Pool>> = const { RefCell::new(None) };
}

const INSTALL: windows::core::PCWSTR = w!(r#"
(() => {
    let request, credit, last = 0;
    const payload = new TextEncoder().encode('{"close":{"sessionId":"2"}}');
    const onBuffer = event => {
        const words = new Uint32Array(event.getBuffer());
        if (event.additionalData === 'request') request = words;
        if (event.additionalData === 'credit') credit = words;
    };
    chrome.webview.addEventListener('sharedbufferreceived', onBuffer);
    const timer = setInterval(() => {
        if (!request || !credit) return;
        const seq = Atomics.load(credit, 0);
        if (seq === 34 && last === 33 && Atomics.load(credit, 1) === 33) {
            clearInterval(timer);
            chrome.webview.removeEventListener('sharedbufferreceived', onBuffer);
            chrome.webview.releaseBuffer(request.buffer);
            chrome.webview.releaseBuffer(credit.buffer);
            location.hash = 'probe-buffers-released';
            return;
        }
        if (seq !== last + 1 || seq > 33 || Atomics.load(credit, 1) !== last) return;
        last = seq;
        const submit = () => {
            const length = seq === 1 ? request.byteLength - 8 : payload.length;
            for (let offset = 0; offset < length; offset += 4) {
                let word = 0;
                for (let i = 0; i < 4; i++) word |= ((payload[offset + i] ?? 32) << (8 * i));
                Atomics.store(request, 2 + offset / 4, word);
            }
            Atomics.store(request, 1, length);
            Atomics.store(request, 0, seq);
        };
        if (seq === 4) {
            Atomics.store(request, 0, 40);
            setTimeout(submit, 100);
        } else if (seq === 8) {
            Atomics.store(request, 1, request.byteLength - 7);
            Atomics.store(request, 0, seq);
            setTimeout(() => {
                Atomics.store(request, 0, 0);
                submit();
            }, 100);
        } else {
            submit();
        }
    }, 12);
    return true;
})()"#);

pub(super) fn check(view: &WebviewWindow) {
    let (installed, ready) = mpsc::sync_channel(1);
    view.with_webview(move |platform| unsafe {
        let web = platform.controller().CoreWebView2().unwrap();
        let transport = web.cast::<ICoreWebView2_17>().unwrap();
        let environment = platform
            .environment()
            .cast::<ICoreWebView2Environment12>()
            .unwrap();
        let request = Bank(environment.CreateSharedBuffer((CAP + 8) as u64).unwrap());
        let credit = Bank(environment.CreateSharedBuffer(8).unwrap());
        credit.write_word(0, 1);
        web.ExecuteScript(
            INSTALL,
            &ExecuteScriptCompletedHandler::create(Box::new(move |status, result| {
                status?;
                if result != "true" {
                    return Err(windows::core::Error::empty());
                }
                transport.PostSharedBufferToScript(
                    &request.0,
                    COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_WRITE,
                    w!(r#""request""#),
                )?;
                transport.PostSharedBufferToScript(
                    &credit.0,
                    COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_ONLY,
                    w!(r#""credit""#),
                )?;
                POOL.with(|pool| {
                    pool.replace(Some(Pool {
                        request,
                        credit,
                        next: 1,
                        rejected: 0,
                        duplicates: 0,
                        oversized: 0,
                    }))
                });
                let _ = installed.send(());
                Ok(())
            })),
        )
        .unwrap();
    })
    .unwrap();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let (send, receive) = mpsc::sync_channel(1);
        view.with_webview(move |_| {
            let done = POOL.with(|slot| {
                let mut slot = slot.borrow_mut();
                let pool = slot.as_mut().unwrap();
                if !pool.poll() {
                    return false;
                }
                assert!(pool.rejected > 0 && pool.duplicates > 0 && pool.oversized > 0);
                println!("Reused two fixed mappings for 33 credits, including 256 KiB; rejected oversized, future and duplicate records");
                *slot = None;
                true
            });
            let _ = send.send(done);
        }).unwrap();
        if receive.recv_timeout(Duration::from_secs(1)).unwrap() {
            break;
        }
        assert!(Instant::now() < deadline, "Reusable pool did not complete");
        std::thread::sleep(Duration::from_millis(3));
    }
    super::wait_marker(view, "probe-buffers-released", Duration::from_secs(3));
}
