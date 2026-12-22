use std::{
    cell::RefCell,
    fs,
    io::{self, Read, Seek, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tauri::{
    App, AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, webview::NewWindowResponse,
};
use tokio::sync::watch;
use webview2_com::{
    BrowserProcessExitedEventHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2EnvironmentCompletedHandler, Microsoft::Web::WebView2::Win32::*,
    NavigationCompletedEventHandler, NavigationStartingEventHandler, ProcessFailedEventHandler,
    take_pwstr,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::core::{BOOL, Interface, PCWSTR, PWSTR, w};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, FILETIME, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        WaitForSingleObject,
    },
};

const ENTRY: &str = "https://oxidex.invalid/index.html";
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'none'; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";
pub(super) const EXIT_BUDGET: Duration = Duration::from_secs(5);

struct Browser {
    process: OwnedHandle,
    exited: mpsc::Receiver<Instant>,
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

thread_local! {
    static PENDING: RefCell<Option<ICoreWebView2Environment>> = const { RefCell::new(None) };
    static APARTMENT: RefCell<Option<Apartment>> = const { RefCell::new(None) };
    static EXIT_SUBSCRIPTION: RefCell<Option<(ICoreWebView2Environment5, i64)>> = const { RefCell::new(None) };
}

#[derive(Default)]
pub(super) struct BrowserLifetime(Mutex<Option<Browser>>);

struct ProfileLease(Mutex<Option<fs::File>>);

#[cfg(feature = "profile-review")]
pub(super) fn release_probe_lease(app: &AppHandle) {
    if app.try_state::<super::SavedProbe>().is_some() {
        app.state::<ProfileLease>().0.lock().unwrap().take();
    }
}

fn open_browser_process(pid: u32) -> io::Result<OwnedHandle> {
    let raw = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn creation_time(process: &OwnedHandle) -> io::Result<u64> {
    let [mut creation, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
    if unsafe {
        GetProcessTimes(
            process.as_raw_handle(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(u64::from(creation.dwHighDateTime) << 32 | u64::from(creation.dwLowDateTime))
}

impl ProfileLease {
    fn prior_browser_active(file: impl Read) -> io::Result<bool> {
        let mut bytes = Vec::new();
        file.take(13).read_to_end(&mut bytes)?;
        if bytes.is_empty() {
            return Ok(false);
        }
        let record: [u8; 12] = bytes
            .try_into()
            .map_err(|_| io::Error::other("Invalid browser lease record"))?;
        let pid = u32::from_le_bytes(record[..4].try_into().unwrap());
        let created = u64::from_le_bytes(record[4..].try_into().unwrap());
        if pid == 0 || created == 0 {
            return Err(io::Error::other("Invalid browser identity"));
        }
        let process = match open_browser_process(pid) {
            Ok(process) => process,
            Err(error) if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => {
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        if creation_time(&process)? != created {
            return Ok(false);
        }
        match unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => Ok(true),
            WAIT_OBJECT_0 => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }

    fn remember(&self, pid: u32, process: &OwnedHandle) -> io::Result<()> {
        let mut record = [0; 12];
        record[..4].copy_from_slice(&pid.to_le_bytes());
        record[4..].copy_from_slice(&creation_time(process)?.to_le_bytes());
        let mut lease = self.0.lock().unwrap();
        let file = lease
            .as_mut()
            .ok_or_else(|| io::Error::other("Profile lease closed"))?;
        file.rewind()?;
        file.write_all(&record)?;
        file.sync_data()
    }
}

impl BrowserLifetime {
    pub(super) fn confirm(&self, start: Instant) -> bool {
        let Some(browser) = self.0.lock().unwrap().take() else {
            return false;
        };
        let mut event = false;
        let mut handle = false;
        // Observe both independently. The event covers the collection and the handle pins identity.
        while start.elapsed() < EXIT_BUDGET {
            if !event && let Ok(when) = browser.exited.try_recv() {
                trace(start, when, "browser-process-exited");
                event = true;
            }
            if !handle
                && unsafe { WaitForSingleObject(browser.process.as_raw_handle(), 0) }
                    == WAIT_OBJECT_0
            {
                trace(start, Instant::now(), "original-handle-signaled");
                handle = true;
            }
            if event && handle {
                return true;
            }
            std::thread::sleep(
                Duration::from_millis(20).min(EXIT_BUDGET.saturating_sub(start.elapsed())),
            );
        }
        eprintln!("WebView2 confirmation deadline (event: {event}, handle: {handle}).");
        false
    }
}

pub(super) fn trace(start: Instant, step: Instant, stage: &str) {
    eprintln!(
        "WebView2 close +{} ms: {stage}",
        step.saturating_duration_since(start).as_millis()
    );
}

pub(super) fn close(app: &AppHandle, start: Instant) {
    if let Some(window) = app.get_webview_window("main") {
        let view = window.clone();
        let _ = window.with_webview(move |platform| {
            super::renderer::release_pool();
            trace(start, Instant::now(), "buffer COM references released");
            if unsafe { platform.controller().Close() }.is_err() {
                eprintln!("WebView2 controller close failed.");
            } else {
                trace(start, Instant::now(), "controller close returned");
            }
            // Destruction is queued on the STA after the platform callback releases its clones.
            if view.destroy().is_ok() {
                trace(start, Instant::now(), "window destruction requested");
            }
        });
    }
}

pub(super) fn release_exit_subscription() {
    PENDING.with(|pending| pending.take());
    EXIT_SUBSCRIPTION.with(|slot| {
        if let Some((environment, token)) = slot.take() {
            let _ = unsafe { environment.remove_BrowserProcessExited(token) };
        }
    });
}

struct Assets {
    root: PathBuf,
    files: Vec<PathBuf>,
}

impl Assets {
    fn extract(app: &AppHandle) -> Result<Self, Box<dyn std::error::Error>> {
        use ring::rand::SecureRandom;
        let mut nonce = [0u8; 16];
        ring::rand::SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| io::Error::other("Asset directory randomness unavailable"))?;
        let name = nonce
            .iter()
            .fold(String::from("oxidex-assets-"), |mut name, byte| {
                use std::fmt::Write;
                let _ = write!(name, "{byte:02x}");
                name
            });
        let root = std::env::temp_dir().join(name);
        fs::create_dir(&root)?;
        let mut extracted = Self {
            root,
            files: Vec::new(),
        };
        fs::create_dir(extracted.root.join("assets"))?;
        let resolver = app.asset_resolver();
        for (key, _) in resolver.iter() {
            let key = key.trim_start_matches('/');
            let allowed = key == "index.html"
                || key.strip_prefix("assets/").is_some_and(|file| {
                    !file.is_empty()
                        && file
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
                        && (file.ends_with(".js") || file.ends_with(".css"))
                });
            if !allowed {
                continue;
            }
            let mut bytes = resolver
                .get(format!("/{key}"))
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?
                .bytes;
            if key == "index.html" {
                let html = String::from_utf8(bytes)?;
                if !html.contains("<head>") {
                    return Err(io::Error::from(io::ErrorKind::InvalidData).into());
                }
                bytes = html.replacen("<head>", &format!("<head><meta http-equiv=\"Content-Security-Policy\" content=\"{POLICY}\">"), 1).into_bytes();
            }
            let path = extracted.root.join(key);
            extracted.files.push(path.clone());
            fs::write(path, bytes)?;
        }
        if !extracted
            .files
            .iter()
            .any(|file| file == &extracted.root.join("index.html"))
        {
            return Err(io::Error::from(io::ErrorKind::NotFound).into());
        }
        Ok(extracted)
    }
}

impl Drop for Assets {
    fn drop(&mut self) {
        for file in &self.files {
            let _ = fs::remove_file(file);
        }
        let _ = fs::remove_dir(self.root.join("assets"));
        let _ = fs::remove_dir(&self.root);
    }
}

pub(super) fn open(
    app: &mut App,
    documents: watch::Sender<u64>,
) -> Result<(), Box<dyn std::error::Error>> {
    let profile = app.path().app_local_data_dir()?.join("exclusive-webview2");
    #[cfg(feature = "profile-review")]
    let profile = app
        .try_state::<super::SavedProbe>()
        .map_or(profile, |probe| probe.browser());
    fs::create_dir_all(&profile)?;
    let mut file = match fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(profile.join("oxidex-owner.lock"))
    {
        Ok(file) => file,
        Err(error) => {
            eprintln!(
                "The production WebView2 profile could not be reserved (OS code {:?}).",
                error.raw_os_error()
            );
            app.handle().exit(1);
            return Ok(());
        }
    };
    if !matches!(ProfileLease::prior_browser_active(&mut file), Ok(false)) {
        eprintln!("Previous WebView2 browser lifetime has not been cleared.");
        app.handle().exit(1);
        return Ok(());
    }
    app.manage(ProfileLease(Mutex::new(Some(file))));
    if let Some(prompt) = app.try_state::<super::InteractiveProfile>() {
        let fixture = prompt.0.lock().unwrap().take();
        let handle = app.handle().clone();
        std::thread::Builder::new()
            .name("oxidex-profile".into())
            .spawn(move || {
                let grant = super::profile_prompt::authorize_run(&handle, fixture.as_ref());
                let main = handle.clone();
                if handle
                    .run_on_main_thread(move || {
                        if super::is_shutting_down(&main) {
                            return;
                        }
                        if let Some(grant) = grant {
                            main.manage(grant);
                            if super::is_shutting_down(&main) {
                                main.state::<super::RendererGrant>().revoke();
                                return;
                            }
                        }
                        if launch(&main, documents, profile).is_err() {
                            main.exit(1);
                        }
                    })
                    .is_err()
                {
                    handle.exit(1);
                }
            })?;
        return Ok(());
    }
    launch(app.handle(), documents, profile)
}

fn launch(
    app: &AppHandle,
    documents: watch::Sender<u64>,
    profile: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let assets = Assets::extract(app)?;
    let root = assets.root.clone();
    app.manage(assets);
    app.manage(BrowserLifetime::default());
    let folder: Vec<u16> = profile.as_os_str().encode_wide().chain([0]).collect();
    let profile = profile.canonicalize()?;
    let options: ICoreWebView2EnvironmentOptions = CoreWebView2EnvironmentOptions::default().into();
    let handle = app.clone();
    APARTMENT.with(|slot| -> windows::core::Result<()> {
        if slot.borrow().is_none() {
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
            slot.replace(Some(Apartment));
        }
        Ok(())
    })?;
    unsafe {
        options
            .cast::<ICoreWebView2EnvironmentOptions2>()?
            .SetExclusiveUserDataFolderAccess(true)?;
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            PCWSTR(folder.as_ptr()),
            &options,
            &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
                move |status, environment| {
                    if super::is_shutting_down(&handle) {
                        return Ok(());
                    }
                    if status.is_err() || environment.is_none() {
                        eprintln!(
                            "Could not create the exclusive WebView2 environment: {:?}.",
                            status.err().map(|error| error.code())
                        );
                        handle.exit(1);
                        return Ok(());
                    }
                    PENDING.with(|pending| pending.replace(environment));
                    #[cfg(feature = "profile-review")]
                    if handle.try_state::<super::StopBeforeController>().is_some() {
                        handle.exit(1);
                    }
                    // Let the COM completion callback return before Wry creates the controller.
                    std::thread::spawn(move || {
                        let app = handle.clone();
                        let _ = handle.run_on_main_thread(move || {
                            let Some(environment) = PENDING.with(|pending| pending.take()) else {
                                return;
                            };
                            if super::is_shutting_down(&app) {
                                return;
                            }
                            if open_controller(&app, documents, root, &profile, environment)
                                .is_err()
                            {
                                eprintln!(
                                    "Could not initialize the exclusive WebView2 controller."
                                );
                                app.exit(1);
                            }
                        });
                    });
                    Ok(())
                },
            )),
        )?;
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(10)).await;
        if handle
            .state::<BrowserLifetime>()
            .0
            .lock()
            .unwrap()
            .is_none()
        {
            handle.exit(1);
        }
    });
    Ok(())
}

fn open_controller(
    app: &AppHandle,
    documents: watch::Sender<u64>,
    root: PathBuf,
    profile: &Path,
    environment: ICoreWebView2Environment,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "profile-review")]
    assert!(
        app.try_state::<super::StopBeforeController>().is_none(),
        "stale startup created a controller"
    );
    let mut actual = PWSTR::null();
    unsafe {
        environment
            .cast::<ICoreWebView2Environment7>()?
            .UserDataFolder(&mut actual)?;
    }
    if PathBuf::from(take_pwstr(actual)).canonicalize()? != profile {
        return Err(io::Error::other("WebView2 profile override refused").into());
    }
    let mut config = app.config().app.windows[0].clone();
    config.url = WebviewUrl::External("about:blank".parse()?);
    config.incognito = true;
    let ready = Arc::new(AtomicBool::new(false));
    let allow = ready.clone();
    let owner = app.clone();
    let window = WebviewWindowBuilder::from_config(app, &config)?
        .with_environment(environment)
        .on_navigation(move |url| {
            if super::is_shutting_down(&owner) {
                return false;
            }
            if url.as_str() == "about:blank" {
                return !allow.load(Ordering::Acquire);
            }
            if url.as_str() != ENTRY || !allow.load(Ordering::Acquire) {
                return false;
            }
            // The controller admits one document for its lifetime.
            documents.send_if_modified(|generation| {
                if *generation != 0 {
                    return false;
                }
                *generation = 1;
                true
            })
        })
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .build()?;
    let handle = app.clone();
    let granted = app
        .try_state::<super::RendererGrant>()
        .is_some()
        .then(|| window.clone());
    window.with_webview(move |platform| {
        if super::is_shutting_down(&handle) {
            let _ = unsafe { platform.controller().Close() };
            return;
        }
        if attach_browser(&platform, &handle)
            .and_then(|()| configure(&platform, &root, &ready, granted))
            .is_err()
        {
            eprintln!("Could not initialize the protected WebView2 asset route.");
            handle.exit(1);
        }
    })?;
    Ok(())
}

fn attach_browser(
    platform: &tauri::webview::PlatformWebview,
    app: &AppHandle,
) -> windows::core::Result<()> {
    unsafe {
        let mut pid = 0;
        let web = platform.controller().CoreWebView2()?;
        web.BrowserProcessId(&mut pid)?;
        let owner = app.clone();
        web.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(0);
                args.ok_or_else(windows::core::Error::empty)?
                    .ProcessFailedKind(&mut kind)?;
                if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                    && !super::is_shutting_down(&owner)
                {
                    owner.exit(1);
                }
                Ok(())
            })),
            &mut 0,
        )?;
        let process = open_browser_process(pid)?;
        app.state::<ProfileLease>().remember(pid, &process)?;
        let (done, exited) = mpsc::sync_channel(1);
        let handle = app.clone();
        let environment = platform.environment().cast::<ICoreWebView2Environment5>()?;
        let mut token = 0;
        environment.add_BrowserProcessExited(
            &BrowserProcessExitedEventHandler::create(Box::new(move |_, args| {
                let args = args.ok_or_else(windows::core::Error::empty)?;
                let mut exited_pid = 0;
                args.BrowserProcessId(&mut exited_pid)?;
                if exited_pid == pid {
                    let _ = done.try_send(Instant::now());
                    if !super::is_shutting_down(&handle) {
                        handle.exit(1);
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        EXIT_SUBSCRIPTION.with(|slot| slot.replace(Some((environment, token))));
        *app.state::<BrowserLifetime>().0.lock().unwrap() = Some(Browser { process, exited });
        Ok(())
    }
}

fn configure(
    platform: &tauri::webview::PlatformWebview,
    root: &Path,
    ready: &AtomicBool,
    granted: Option<tauri::WebviewWindow>,
) -> windows::core::Result<()> {
    let folder: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let web = platform.controller().CoreWebView2()?;
        let settings = web.Settings()?;
        settings.SetIsWebMessageEnabled(false)?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetAreDefaultContextMenusEnabled(false)?;
        let filters = web.cast::<ICoreWebView2_22>()?;
        for prefix in [w!("http://ipc.*"), w!("http://tauri.*")] {
            filters.RemoveWebResourceRequestedFilterWithRequestSourceKinds(
                prefix,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        }
        web.add_FrameNavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(|_, args| {
                args.ok_or_else(windows::core::Error::empty)?
                    .SetCancel(true)
            })),
            &mut 0,
        )?;
        let mut enabled = BOOL::default();
        let mut host_objects = BOOL::default();
        settings.IsWebMessageEnabled(&mut enabled)?;
        settings.AreHostObjectsAllowed(&mut host_objects)?;
        if enabled.as_bool() || host_objects.as_bool() {
            return Err(windows::core::Error::empty());
        }
        web.cast::<ICoreWebView2_3>()?
            .SetVirtualHostNameToFolderMapping(
                w!("oxidex.invalid"),
                PCWSTR(folder.as_ptr()),
                COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY,
            )?;
        if let Some(window) = granted {
            let navigation = Arc::new(OnceLock::new());
            let started = navigation.clone();
            web.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    let args = args.ok_or_else(windows::core::Error::empty)?;
                    let mut uri = PWSTR::null();
                    let mut cancelled = BOOL::default();
                    args.Uri(&mut uri)?;
                    if take_pwstr(uri) == ENTRY {
                        args.Cancel(&mut cancelled)?;
                        if !cancelled.as_bool() {
                            let mut id = 0;
                            args.NavigationId(&mut id)?;
                            let _ = started.set(id);
                        }
                    }
                    Ok(())
                })),
                &mut 0,
            )?;
            web.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |source, args| {
                    let args = args.ok_or_else(windows::core::Error::empty)?;
                    let mut success = BOOL::default();
                    let mut id = 0;
                    args.IsSuccess(&mut success)?;
                    args.NavigationId(&mut id)?;
                    if success.as_bool()
                        && navigation.get() == Some(&id)
                        && !super::is_shutting_down(window.app_handle())
                    {
                        let mut uri = PWSTR::null();
                        source
                            .ok_or_else(windows::core::Error::empty)?
                            .Source(&mut uri)?;
                        if take_pwstr(uri) == ENTRY {
                            super::renderer::await_confirmation(window.clone());
                        }
                    }
                    Ok(())
                })),
                &mut 0,
            )?;
        }
        ready.store(true, Ordering::Release);
        web.Navigate(w!("https://oxidex.invalid/index.html"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebinding_refuses_the_same_live_process_and_accepts_pid_reuse() {
        let pid = std::process::id();
        let process = open_browser_process(pid).unwrap();
        let creation = creation_time(&process).unwrap();
        let mut record = [0; 12];
        record[..4].copy_from_slice(&pid.to_le_bytes());
        record[4..].copy_from_slice(&creation.to_le_bytes());
        assert!(ProfileLease::prior_browser_active(&record[..]).unwrap());
        record[4..].copy_from_slice(&(creation ^ 1).to_le_bytes());
        assert!(!ProfileLease::prior_browser_active(&record[..]).unwrap());
        assert!(ProfileLease::prior_browser_active(&record[..11]).is_err());
        assert!(!ProfileLease::prior_browser_active(&[][..]).unwrap());
    }
}
