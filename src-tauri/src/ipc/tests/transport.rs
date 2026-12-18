use super::*;
use tauri::{
    Manager, WebviewWindowBuilder,
    utils::{acl::ExecutionContext, config::Csp},
    webview::PageLoadEvent,
};

// Only this test process has a probe, a fetch allowance and an in-memory grant.
#[test]
#[ignore = "requires a Windows desktop, WebView2 and built frontend assets"]
fn webview2_transport() {
    static FILTER: core::DriverLogFilter = core::DriverLogFilter(None);
    FILTER.install().unwrap();
    let mut context = tauri::generate_context!();
    context
        .runtime_authority_mut()
        .__allow_command("probe".into(), ExecutionContext::Local);
    let Some(Csp::Policy(csp)) = &mut context.config_mut().app.security.csp else {
        panic!()
    };
    *csp = csp.replace("connect-src 'none'", "connect-src http://ipc.localhost");

    let app = tauri::Builder::default()
        .any_thread()
        .manage(Ingress::default())
        .invoke_handler(|invoke| {
            let view = invoke.message.webview();
            if invoke.message.command() != "probe" {
                view.app_handle().exit(2);
                return true;
            }
            let url = view.url().unwrap();
            let window = view.window();
            let caller = Caller {
                window: window.label(), webview: view.label(), origin:&url,
                acl_allowed: invoke.acl.is_some(), document:id(1),
            };
            let result = view.state::<Ingress>().inspect(&caller, Some(&session()), invoke.message.payload());
            match result {
                Ok(()) => view.app_handle().exit(0),
                Err(error) => invoke.resolver.reject(error),
            }
            true
        })
        .setup(|app| {
            WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .visible(false)
                .on_page_load(|view, page| {
                    if page.event() == PageLoadEvent::Finished {
                        view.eval(r#"
                            (async () => {
                              const invoke = window.__TAURI_INTERNALS__.invoke;
                              const bytes = s => new TextEncoder().encode(s);
                              const denied = await invoke('execute', {}).then(() => false, () => true);
                              const json = await invoke('probe', {}).catch(e => e);
                              const bad = await invoke('probe', bytes('{')).catch(e => e);
                              const large = await invoke('probe', new Uint8Array(262145)).catch(e => e);
                              if (denied && json === 'rawRequired' && bad === 'invalidInput' && large === 'limitExceeded') {
                                await invoke('probe', bytes('{"close":{"sessionId":"2"}}'));
                              }
                            })()
                        "#).unwrap();
                    }
                }).build()?;
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(20));
                handle.exit(3);
            });
            Ok(())
        }).build(context).unwrap();
    assert_eq!(app.run_return(|_, _| {}), 0);
}
