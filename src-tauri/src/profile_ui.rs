use super::storage::{Profile, Record};
use std::{
    cell::{Cell, RefCell},
    fmt::Write,
    ptr::{null, null_mut},
};
use uuid::Uuid;
use windows::core::w;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    Security::Credentials::CRED_MAX_CREDENTIAL_BLOB_SIZE,
    System::SystemServices::SS_NOPREFIX,
    UI::{
        Controls::{BST_CHECKED, CheckDlgButton, EM_EMPTYUNDOBUFFER, IsDlgButtonChecked},
        WindowsAndMessaging::*,
    },
};
use zeroize::Zeroizing;

pub(super) enum Choice {
    Browse,
    Temporary,
    Mongo,
    Create,
    Select(Uuid),
    Cancel,
}

pub(super) enum Action {
    Connect,
    Edit,
    Delete,
    Forget,
    Back,
    Cancel,
}

const OK: u16 = IDOK as u16;
const CANCEL: u16 = IDCANCEL as u16;
const FIRST_ACTION: u16 = 100;
const WIDTH: u16 = 324;
const CONTENT: u16 = WIDTH - 24;
const TITLE: &str = "Oxidex PostgreSQL";
const BUTTON: u16 = 0x80;
const EDIT: u16 = 0x81;
const STATIC: u16 = 0x82;
const LIST_BOX: u16 = 0x83;

pub(super) fn start() -> Choice {
    let mut dialog = Dialog::new("Oxidex connections", 93);
    dialog.label("Choose a connection.", [12, 12, CONTENT, 12], false);
    dialog.button(OK, "&Saved connections", [12, 40, 98, 17], true);
    dialog.button(
        FIRST_ACTION,
        "&Temporary connection",
        [116, 40, 108, 17],
        false,
    );
    dialog.button(CANCEL, "Cancel", [238, 40, 74, 17], false);
    dialog.button(
        FIRST_ACTION + 1,
        "Temporary &MongoDB connection",
        [12, 64, 158, 17],
        false,
    );
    match dialog.show(|_, _| true) {
        OK => Choice::Browse,
        FIRST_ACTION => Choice::Temporary,
        action if action == FIRST_ACTION + 1 => Choice::Mongo,
        _ => Choice::Cancel,
    }
}

pub(super) fn choose(items: &[(Uuid, Box<str>)]) -> Choice {
    const LIST: u16 = 20;
    let mut dialog = Dialog::new("Oxidex saved connections", 163);
    let selected = RefCell::new(None);
    if items.is_empty() {
        dialog.label(
            "There are no saved connections.",
            [12, 12, CONTENT, 12],
            false,
        );
    } else {
        dialog.label("Saved &connections", [12, 12, CONTENT, 12], true);
        dialog.control(
            LIST_BOX,
            LIST,
            "",
            [12, 26, CONTENT, 92],
            WS_TABSTOP | WS_BORDER | WS_VSCROLL | LBS_NOINTEGRALHEIGHT as u32,
        );
        dialog.button(OK, "&Open", [12, 134, 64, 17], true);
    }
    dialog.button(FIRST_ACTION, "&New", [82, 134, 64, 17], items.is_empty());
    dialog.button(FIRST_ACTION + 1, "&Temporary", [152, 134, 80, 17], false);
    dialog.button(CANCEL, "Cancel", [238, 134, 74, 17], false);
    match dialog.show(|hwnd, event| {
        match event {
            Event::Init => {
                for (_, label) in items {
                    let text = wide(label);
                    if unsafe {
                        SendDlgItemMessageW(
                            hwnd,
                            i32::from(LIST),
                            LB_ADDSTRING,
                            0,
                            text.as_ptr() as LPARAM,
                        )
                    } < 0
                    {
                        return false;
                    }
                }
                if !items.is_empty() {
                    unsafe { SendDlgItemMessageW(hwnd, i32::from(LIST), LB_SETCURSEL, 0, 0) };
                }
            }
            Event::Submit(OK) => {
                let index =
                    unsafe { SendDlgItemMessageW(hwnd, i32::from(LIST), LB_GETCURSEL, 0, 0) };
                let Some((id, _)) = items.get(index as usize) else {
                    return false;
                };
                selected.replace(Some(*id));
            }
            Event::Submit(_) | Event::Close => {}
        }
        true
    }) {
        OK => selected.into_inner().map_or(Choice::Cancel, Choice::Select),
        FIRST_ACTION => Choice::Create,
        action if action == FIRST_ACTION + 1 => Choice::Temporary,
        _ => Choice::Cancel,
    }
}

pub(super) fn edit(initial: Option<&Profile>) -> Option<Profile> {
    const LABEL: u16 = 20;
    const HOST: u16 = 21;
    const PORT: u16 = 22;
    const USER: u16 = 23;
    const DATABASE: u16 = 24;
    const READ_ONLY: u16 = 25;
    const PRODUCTION: u16 = 26;
    const PRIVATE_CA: u16 = 27;
    const MYSQL: u16 = 28;
    let port = initial.map_or(5432, |profile| profile.port).to_string();
    let values = [
        (LABEL, "&Name", initial.map_or("", |p| &p.label)),
        (HOST, "&Host", initial.map_or("", |p| &p.host)),
        (PORT, "&Port", port.as_str()),
        (USER, "&Username", initial.map_or("", |p| &p.username)),
        (DATABASE, "&Database", initial.map_or("", |p| &p.database)),
    ];
    let mut dialog = Dialog::new(
        if initial.is_some() {
            "Oxidex edit connection"
        } else {
            "Oxidex new connection"
        },
        186,
    );
    for (row, (id, label, value)) in (0u16..).zip(values) {
        let y = 12 + row * 19;
        dialog.label(label, [12, y + 3, 60, 12], true);
        dialog.edit(id, value, [76, y, 236, 14], ES_AUTOHSCROLL as u32);
    }
    dialog.checkbox(READ_ONLY, "&Read-only", 108);
    dialog.checkbox(PRODUCTION, "Pr&oduction", 120);
    dialog.checkbox(
        PRIVATE_CA,
        "Use a pri&vate certificate authority (DER)",
        132,
    );
    dialog.checkbox(MYSQL, "Use &MySQL 8.4", 144);
    dialog.button(OK, "&Continue", [156, 161, 74, 17], true);
    dialog.button(CANCEL, "Cancel", [238, 161, 74, 17], false);

    let profile = RefCell::new(None);
    let result = dialog.show(|hwnd, event| {
        match event {
            Event::Init => {
                if let Some(initial) = initial {
                    for (id, check) in [
                        (READ_ONLY, initial.read_only),
                        (PRODUCTION, initial.production),
                        (PRIVATE_CA, initial.ca_sha256.is_some()),
                        (MYSQL, initial.mysql),
                    ] {
                        unsafe { CheckDlgButton(hwnd, i32::from(id), u32::from(check)) };
                    }
                }
            }
            Event::Submit(OK) => {
                let read_profile = || {
                    let mut buffer = [0; 257];
                    let mut read = |id| String::from_utf16(read_text(hwnd, id, &mut buffer)?).ok();
                    Some(Profile {
                        mysql: checked(hwnd, MYSQL),
                        label: read(LABEL)?.into(),
                        host: read(HOST)?.into(),
                        port: read(PORT)?.parse().ok()?,
                        username: read(USER)?.into(),
                        database: read(DATABASE)?.into(),
                        read_only: checked(hwnd, READ_ONLY),
                        production: checked(hwnd, PRODUCTION),
                        ca_sha256: checked(hwnd, PRIVATE_CA).then_some([0; 32]),
                    })
                };
                let Some(value) = read_profile().filter(Profile::valid) else {
                    message(
                        hwnd,
                        "Enter a valid name, host, port (1–65535), username, and database.",
                    );
                    return false;
                };
                profile.replace(Some(value));
            }
            Event::Submit(_) | Event::Close => {}
        }
        true
    });
    (result == OK).then(|| profile.into_inner()).flatten()
}

pub(super) fn manage(record: &Record, status: &str) -> Action {
    let mut dialog = Dialog::new("Oxidex manage connection", 170);
    dialog.label(status, [12, 12, CONTENT, 14], false);
    dialog.snapshot(&record.profile, 28, 86);
    dialog.button(OK, "&Connect", [12, 123, 94, 17], true);
    dialog.button(FIRST_ACTION, "&Edit", [114, 123, 94, 17], false);
    dialog.button(FIRST_ACTION + 1, "&Back", [216, 123, 96, 17], false);
    dialog.button(
        FIRST_ACTION + 2,
        "&Forget password",
        [12, 145, 94, 17],
        false,
    );
    dialog.button(
        FIRST_ACTION + 3,
        "&Delete profile",
        [114, 145, 94, 17],
        false,
    );
    dialog.button(CANCEL, "Cancel", [216, 145, 96, 17], false);
    match dialog.show(|_, _| true) {
        OK => Action::Connect,
        FIRST_ACTION => Action::Edit,
        action if action == FIRST_ACTION + 1 => Action::Back,
        action if action == FIRST_ACTION + 2 => Action::Forget,
        action if action == FIRST_ACTION + 3 => Action::Delete,
        _ => Action::Cancel,
    }
}

pub(super) fn password(profile: &Profile, allow_save: bool) -> Option<(Zeroizing<String>, bool)> {
    const SECRET: u16 = 20;
    const SAVE: u16 = 21;
    const LIMIT: usize = CRED_MAX_CREDENTIAL_BLOB_SIZE as usize / 2;
    let mut dialog = Dialog::new("Oxidex PostgreSQL password", 168);
    dialog.label("&Password", [12, 14, 60, 12], true);
    dialog.edit(
        SECRET,
        "",
        [76, 12, 236, 14],
        (ES_PASSWORD | ES_AUTOHSCROLL) as u32,
    );
    if allow_save {
        dialog.checkbox(
            SAVE,
            "Sa&ve or replace password in Windows Credential Manager",
            31,
        );
    }
    dialog.snapshot(profile, 47, 87);
    dialog.button(OK, "&Continue", [156, 143, 74, 17], true);
    dialog.button(CANCEL, "Cancel", [238, 143, 74, 17], false);

    let secret = RefCell::new(None);
    let result = dialog.show(|hwnd, event| {
        match event {
            Event::Submit(OK) => {
                let mut buffer = Zeroizing::new([0; LIMIT + 2]);
                let Some(password) =
                    read_text(hwnd, SECRET, &mut buffer[..]).and_then(decode_secret)
                else {
                    message(hwnd, "The password is too long or contains invalid text.");
                    return false;
                };
                let save = allow_save && checked(hwnd, SAVE);
                if save && !(1..=1024).contains(&password.len()) {
                    message(hwnd, "Saving requires 1 to 1024 UTF-8 bytes. Clear the save option for temporary use.");
                    return false;
                }
                secret.replace(Some((password, save)));
            }
            Event::Close => unsafe {
                SetDlgItemTextW(hwnd, i32::from(SECRET), w!("").as_ptr());
                SendDlgItemMessageW(hwnd, i32::from(SECRET), EM_EMPTYUNDOBUFFER, 0, 0);
            },
            Event::Init | Event::Submit(_) => {}
        }
        true
    });
    (result == OK).then(|| secret.into_inner()).flatten()
}

fn decode_secret(units: &[u16]) -> Option<Zeroizing<String>> {
    let mut password = Zeroizing::new(String::with_capacity(units.len() * 3));
    for scalar in char::decode_utf16(units.iter().copied()) {
        password.push(scalar.ok()?);
    }
    Some(password)
}

pub(super) fn mongo_credentials() -> Option<(String, Zeroizing<String>)> {
    const ENDPOINT: u16 = 20;
    const SECRET: u16 = 21;
    const PRIVATE_CA: u16 = 22;
    const PRODUCTION: u16 = 23;
    const LIMIT: usize = CRED_MAX_CREDENTIAL_BLOB_SIZE as usize / 2;
    let mut dialog = Dialog::new("Oxidex temporary MongoDB connection", 132);
    dialog.label(
        "Read-only MongoDB access for this run.",
        [12, 10, CONTENT, 12],
        false,
    );
    dialog.label(
        "&User@host[:port]/authDatabase",
        [12, 26, CONTENT, 12],
        true,
    );
    dialog.edit(ENDPOINT, "", [12, 39, CONTENT, 14], ES_AUTOHSCROLL as u32);
    dialog.label("&Password", [12, 59, 60, 12], true);
    dialog.edit(
        SECRET,
        "",
        [76, 57, 236, 14],
        (ES_PASSWORD | ES_AUTOHSCROLL) as u32,
    );
    dialog.checkbox(PRIVATE_CA, "Use a pri&vate certificate authority (DER)", 76);
    dialog.checkbox(PRODUCTION, "Pr&oduction", 90);
    dialog.button(OK, "&Authorize", [156, 106, 74, 17], true);
    dialog.button(CANCEL, "Cancel", [238, 106, 74, 17], false);
    let saved = RefCell::new(None);
    let result = dialog.show(|hwnd, event| {
        match event {
            Event::Submit(OK) => {
                let mut endpoint = [0; 513];
                let mut buffer = Zeroizing::new([0; LIMIT + 2]);
                let endpoint = read_text(hwnd, ENDPOINT, &mut endpoint)
                    .and_then(|value| String::from_utf16(value).ok());
                let password = read_text(hwnd, SECRET, &mut buffer[..]).and_then(decode_secret);
                let (Some(endpoint), Some(password)) = (endpoint, password) else {
                    message(hwnd, "Enter a valid MongoDB endpoint and password.");
                    return false;
                };
                let ca = if checked(hwnd, PRIVATE_CA) { "ca:" } else { "" };
                let policy = if checked(hwnd, PRODUCTION) {
                    "prod:"
                } else {
                    ""
                };
                saved.replace(Some((format!("{ca}{policy}mongo:{endpoint}"), password)));
            }
            Event::Close => unsafe {
                SetDlgItemTextW(hwnd, i32::from(SECRET), w!("").as_ptr());
                SendDlgItemMessageW(hwnd, i32::from(SECRET), EM_EMPTYUNDOBUFFER, 0, 0);
            },
            Event::Init | Event::Submit(_) => {}
        }
        true
    });
    (result == OK).then(|| saved.into_inner()).flatten()
}

pub(super) fn confirm(profile: &Profile, message: &str) -> bool {
    let mut dialog = Dialog::new("Oxidex confirm connection", 160);
    dialog.label(message, [12, 12, CONTENT, 24], false);
    dialog.button(CANCEL, "Cancel", [238, 135, 74, 17], true);
    dialog.snapshot(profile, 38, 88);
    dialog.button(OK, "&Confirm", [156, 135, 74, 17], false);
    dialog.show(|_, _| true) == OK
}

pub(super) fn notice(text: &str) {
    message(null_mut(), text);
}

fn message(owner: HWND, text: &str) {
    unsafe {
        MessageBoxW(
            owner,
            wide(text).as_ptr(),
            wide(TITLE).as_ptr(),
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
        )
    };
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn checked(hwnd: HWND, id: u16) -> bool {
    unsafe { IsDlgButtonChecked(hwnd, i32::from(id)) == BST_CHECKED }
}

fn read_text(hwnd: HWND, id: u16, buffer: &mut [u16]) -> Option<&[u16]> {
    let control = unsafe { GetDlgItem(hwnd, i32::from(id)) };
    if control.is_null() {
        return None;
    }
    let length = unsafe { GetWindowTextLengthW(control) } as usize;
    if length >= buffer.len() - 1 {
        return None;
    }
    let read =
        unsafe { GetWindowTextW(control, buffer.as_mut_ptr(), buffer.len() as i32) } as usize;
    (read == length).then(|| &buffer[..read])
}

fn snapshot(profile: &Profile) -> String {
    let mut text = format!(
        "Name: {:?}\r\nHost: {:?}\r\nPort: {}\r\nUsername: {:?}\r\nDatabase: {:?}\r\nDriver: {}\r\nRead-only: {}\r\nProduction: {}\r\nTLS: Verify certificate and hostname",
        profile.label,
        profile.host,
        profile.port,
        profile.username,
        profile.database,
        if profile.mysql {
            "MySQL 8.4"
        } else {
            "PostgreSQL"
        },
        if profile.read_only { "Yes" } else { "No" },
        if profile.production { "Yes" } else { "No" },
    );
    if let Some(fingerprint) = profile.ca_sha256 {
        text.push_str("\r\nPrivate CA SHA-256:\r\n");
        for byte in fingerprint {
            let _ = write!(text, "{byte:02x}");
        }
    } else {
        text.push_str("\r\nTrust: Public roots");
    }
    text
}

#[derive(Clone, Copy)]
enum Event {
    Init,
    Submit(u16),
    Close,
}

thread_local! {
    static OWNER: RefCell<Option<tauri::AppHandle>> = const { RefCell::new(None) };
}

pub(super) fn during_selection<T>(app: tauri::AppHandle, select: impl FnOnce() -> T) -> T {
    OWNER.with(|owner| owner.replace(Some(app)));
    let result = select();
    OWNER.with(|owner| owner.take());
    result
}

#[cfg(test)]
thread_local! {
    static SCRIPT: RefCell<std::collections::VecDeque<DialogInput>> = const { RefCell::new(std::collections::VecDeque::new()) };
    static TEST_STOP: Cell<bool> = const { Cell::new(false) };
}

#[cfg(test)]
pub(super) struct DialogInput(pub u16, pub Vec<(i32, Zeroizing<String>)>, pub bool);

#[cfg(test)]
pub(super) fn script<T>(steps: Vec<DialogInput>, run: impl FnOnce() -> T) -> T {
    TEST_STOP.set(false);
    SCRIPT.with(|script| script.replace(steps.into()));
    let result = run();
    assert!(SCRIPT.with(|script| script.borrow().is_empty()));
    TEST_STOP.set(false);
    result
}

fn stopped() -> bool {
    #[cfg(test)]
    if TEST_STOP.get() {
        return true;
    }
    OWNER.with(|owner| owner.borrow().as_ref().is_some_and(super::is_shutting_down))
}

type Handler<'a> = &'a dyn Fn(HWND, Event) -> bool;

thread_local! {
    static ACTIVE_HANDLER: Cell<*const ()> = const { Cell::new(null()) };
}

struct Dialog(Vec<u16>);

impl Dialog {
    fn new(title: &str, height: u16) -> Self {
        let style = WS_POPUP
            | WS_CAPTION
            | WS_SYSMENU
            | (DS_SETFONT | DS_CENTER | DS_MODALFRAME | DS_SETFOREGROUND) as u32;
        // Standard DLGTEMPLATE, followed by no menu, default class, caption and font.
        let mut words = vec![
            style as u16,
            (style >> 16) as u16,
            0,
            0,
            0,
            0,
            0,
            WIDTH,
            height,
            0,
            0,
        ];
        words.extend(wide(title));
        words.push(9);
        words.extend(wide("Segoe UI"));
        Self(words)
    }

    fn control(&mut self, class: u16, id: u16, title: &str, bounds: [u16; 4], style: u32) {
        if !self.0.len().is_multiple_of(2) {
            self.0.push(0);
        }
        self.0[4] += 1;
        let style = style | WS_CHILD | WS_VISIBLE;
        self.0.extend([style as u16, (style >> 16) as u16, 0, 0]);
        self.0.extend(bounds);
        self.0.extend([id, 0xffff, class]);
        self.0.extend(wide(title));
        self.0.push(0);
    }

    fn label(&mut self, text: &str, bounds: [u16; 4], mnemonic: bool) {
        self.control(
            STATIC,
            u16::MAX,
            text,
            bounds,
            if mnemonic { 0 } else { SS_NOPREFIX },
        );
    }

    fn edit(&mut self, id: u16, text: &str, bounds: [u16; 4], style: u32) {
        self.control(EDIT, id, text, bounds, WS_BORDER | WS_TABSTOP | style);
    }

    fn snapshot(&mut self, profile: &Profile, y: u16, height: u16) {
        self.label("Connection &details", [12, y, CONTENT, 10], true);
        self.edit(
            30,
            &snapshot(profile),
            [12, y + 11, CONTENT, height - 11],
            WS_VSCROLL | (ES_READONLY | ES_MULTILINE | ES_AUTOVSCROLL) as u32,
        );
    }

    fn button(&mut self, id: u16, text: &str, bounds: [u16; 4], default: bool) {
        self.control(
            BUTTON,
            id,
            text,
            bounds,
            WS_TABSTOP
                | if default {
                    BS_DEFPUSHBUTTON as u32
                } else {
                    BS_PUSHBUTTON as u32
                },
        );
    }

    fn checkbox(&mut self, id: u16, text: &str, y: u16) {
        self.control(
            BUTTON,
            id,
            text,
            [12, y, CONTENT, 12],
            WS_TABSTOP | BS_AUTOCHECKBOX as u32,
        );
    }

    fn show(self, handler: impl Fn(HWND, Event) -> bool) -> u16 {
        let handler: Handler<'_> = &handler;
        // The template base and each item must be DWORD-aligned.
        let aligned: Vec<u32> = self
            .0
            .chunks(2)
            .map(|pair| u32::from(pair[0]) | (u32::from(*pair.get(1).unwrap_or(&0)) << 16))
            .collect();
        let result = ACTIVE_HANDLER.with(|active| {
            let previous = active.replace((&handler as *const Handler<'_>).cast());
            let result = unsafe {
                DialogBoxIndirectParamW(
                    null_mut(),
                    aligned.as_ptr().cast(),
                    null_mut(),
                    Some(dialog_proc),
                    0,
                )
            };
            active.set(previous);
            result
        });
        u16::try_from(result).unwrap_or(CANCEL)
    }
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, message: u32, wp: WPARAM, _: LPARAM) -> isize {
    const SHUTDOWN_TIMER: usize = 1;
    if message == WM_INITDIALOG
        && OWNER.with(|owner| owner.borrow().is_some())
        && unsafe { SetTimer(hwnd, SHUTDOWN_TIMER, 100, None) } == 0
    {
        unsafe {
            EndDialog(hwnd, CANCEL as isize);
        }
        return 1;
    }
    if (message == WM_TIMER && wp == SHUTDOWN_TIMER
        || message == WM_INITDIALOG
        || message == WM_COMMAND)
        && stopped()
    {
        unsafe {
            EndDialog(hwnd, CANCEL as isize);
        }
        return 1;
    }
    let id = wp as u16;
    let event = match message {
        WM_COMMAND
            if (wp >> 16) as u32 == BN_CLICKED
                && (id == OK || id == CANCEL || id >= FIRST_ACTION) =>
        {
            Event::Submit(id)
        }
        WM_CLOSE => Event::Submit(CANCEL),
        WM_INITDIALOG => Event::Init,
        WM_DESTROY => Event::Close,
        _ => return 0,
    };
    let handler = ACTIVE_HANDLER.with(Cell::get).cast::<Handler<'_>>();
    if handler.is_null() {
        return 0;
    }
    // Win32 calls this on the modal dialog thread while its stack handler is live.
    let accepted = unsafe { (*handler)(hwnd, event) };
    #[cfg(test)]
    if matches!(event, Event::Init)
        && accepted
        && let Some(DialogInput(action, fields, save)) =
            SCRIPT.with(|script| script.borrow_mut().pop_front())
    {
        for (id, value) in fields {
            let units = Zeroizing::new(wide(&value));
            unsafe {
                SetDlgItemTextW(hwnd, id, units.as_ptr());
            }
        }
        if save {
            unsafe {
                CheckDlgButton(hwnd, 21, BST_CHECKED);
            }
        }
        if action == 0 {
            TEST_STOP.set(true);
            unsafe {
                PostMessageW(hwnd, WM_TIMER, SHUTDOWN_TIMER, 0);
            }
        } else {
            unsafe {
                PostMessageW(hwnd, WM_COMMAND, usize::from(action), 0);
            }
        }
    }
    match event {
        Event::Init if !accepted => unsafe {
            EndDialog(hwnd, CANCEL as isize);
        },
        Event::Submit(id) if accepted => unsafe {
            EndDialog(hwnd, id as isize);
        },
        _ => {}
    }
    isize::from(!matches!(event, Event::Close))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_includes_exact_trust_and_policy() {
        let profile = Profile {
            mysql: false,
            label: "Warehouse".into(),
            host: "db.example".into(),
            port: 5433,
            username: "reader".into(),
            database: "inventory".into(),
            read_only: true,
            production: false,
            ca_sha256: Some([0xab; 32]),
        };
        let text = snapshot(&profile);
        for field in [
            "Warehouse",
            "db.example",
            "5433",
            "reader",
            "inventory",
            "Read-only: Yes",
            "Production: No",
            "Verify certificate and hostname",
            &"ab".repeat(32),
        ] {
            assert!(text.contains(field));
        }
        assert!(decode_secret(&[0xd800]).is_none());
    }

    #[test]
    fn hidden_modal_rejects_missing_and_truncated_fields_and_dispatches_cancel() {
        const FIELD: u16 = 20;
        let mut dialog = Dialog::new("Oxidex dialog test", 50);
        dialog.label("&Field", [12, 12, 60, 12], true);
        dialog.edit(FIELD, "", [76, 12, 236, 14], ES_PASSWORD as u32);
        dialog.button(CANCEL, "Cancel", [238, 30, 74, 17], true);
        let verified = Cell::new(false);
        let cancelled = Cell::new(false);

        let result = dialog.show(|hwnd, event| {
            match event {
                Event::Init => {
                    let mut buffer = [0; 5];
                    let empty = read_text(hwnd, FIELD, &mut buffer).is_some_and(<[u16]>::is_empty);
                    let missing = read_text(hwnd, FIELD + 1, &mut buffer).is_none();
                    unsafe { SetDlgItemTextW(hwnd, i32::from(FIELD), w!("1234").as_ptr()) };
                    let oversized = read_text(hwnd, FIELD, &mut buffer).is_none();
                    unsafe { SetDlgItemTextW(hwnd, i32::from(FIELD), w!("123").as_ptr()) };
                    let read = read_text(hwnd, FIELD, &mut buffer) == Some(&[49, 50, 51]);
                    verified.set(empty && missing && oversized && read);
                    // Ending during initialization exercises the native dialog before it is shown.
                    unsafe { SendMessageW(hwnd, WM_COMMAND, WPARAM::from(CANCEL), 0) };
                    return false;
                }
                Event::Submit(CANCEL) => cancelled.set(true),
                Event::Close | Event::Submit(_) => {}
            }
            true
        });

        assert!(verified.get());
        assert!(cancelled.get());
        assert_eq!(result, CANCEL);
    }
}
