use super::{Error::Unavailable, Result};
use std::{
    fs::{File, OpenOptions},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf, Prefix},
    ptr::null_mut,
};
use windows::core::PCWSTR;
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
        },
        *,
    },
    Storage::FileSystem::*,
    System::{
        Com::CoTaskMemFree,
        SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE},
        Threading::{GetCurrentProcess, OpenProcessToken},
        WindowsProgramming::DRIVE_FIXED,
    },
    UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
};

pub(super) fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

pub(super) fn location(pins: &mut Vec<File>) -> Result<PathBuf> {
    let mut raw = null_mut();
    // The shell owns the choice of directory. Never use an environment override.
    let dir = unsafe {
        let status = SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, null_mut(), &mut raw);
        let value = (status >= 0 && !raw.is_null()).then(|| PCWSTR(raw).to_string());
        CoTaskMemFree(raw.cast());
        PathBuf::from(value.ok_or(Unavailable)?.map_err(|_| Unavailable)?)
    };
    prepare(dir, pins)
}

fn prepare(mut dir: PathBuf, pins: &mut Vec<File>) -> Result<PathBuf> {
    let mut parts = dir.components();
    if !matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        || parts.next() != Some(Component::RootDir)
    {
        return Err(Unavailable);
    }
    let root = dir.ancestors().last().ok_or(Unavailable)?;
    if unsafe { GetDriveTypeW(wide(root).as_ptr()) } != DRIVE_FIXED {
        return Err(Unavailable);
    }
    let user = user_token()?;
    for path in dir.ancestors().collect::<Vec<_>>().into_iter().rev() {
        pins.push(pin(path)?);
    }
    if !inspect(&dir, Kind::Parent, &user)? {
        return Err(Unavailable);
    }
    for (name, kind) in [
        ("io.github.kuhora.oxidex", Kind::Parent),
        ("data", Kind::Private),
    ] {
        dir.push(name);
        if !inspect(&dir, kind, &user)? {
            private_dir(&dir)?;
            if !inspect(&dir, kind, &user)? {
                return Err(Unavailable);
            }
        }
        pins.push(pin(&dir)?);
    }
    Ok(dir.join("state.sqlite3"))
}

// Walk from the volume root, holding each component without FILE_SHARE_DELETE.
fn pin(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| Unavailable)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)
            != FILE_ATTRIBUTE_DIRECTORY
    {
        return Err(Unavailable);
    }
    Ok(file)
}

pub(super) fn lease(path: &Path) -> Result<File> {
    check(path)?;
    let lock = path.with_file_name("state.sqlite3.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&lock)
        .map_err(|e| match e.raw_os_error() {
            Some(code)
                if code as u32 == windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION =>
            {
                super::Error::Busy
            }
            _ => Unavailable,
        })?;
    inspect_handle(&file, Kind::File, &user_token()?)?;
    Ok(file)
}

pub(super) fn scratch(path: &Path) -> Result<bool> {
    inspect(path, Kind::File, &user_token()?)
}

/// Returns whether the validated database has a rollback journal.
pub(super) fn check(path: &Path) -> Result<bool> {
    let user = user_token()?;
    if !inspect(path.parent().ok_or(Unavailable)?, Kind::Private, &user)? {
        return Err(Unavailable);
    }
    let exists = inspect(path, Kind::File, &user)?;
    let mut journal = false;
    for suffix in ["-journal", "-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        if inspect(Path::new(&sidecar), Kind::File, &user)? {
            if !exists || suffix != "-journal" {
                return Err(Unavailable);
            }
            journal = true;
        }
    }
    Ok(journal)
}

type User = [u32; SECURITY_MAX_SID_SIZE as usize / 4];

fn user_token() -> Result<User> {
    // TOKEN_USER points inside the aligned output buffer. Copy the SID before returning.
    let mut buffer = [0usize; 32];
    let mut user = User::default();
    let mut token = null_mut();
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(Unavailable);
        }
        let success = GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut 0,
        );
        CloseHandle(token);
        if success == 0
            || CopySid(
                SECURITY_MAX_SID_SIZE,
                user.as_mut_ptr().cast(),
                (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid,
            ) == 0
        {
            return Err(Unavailable);
        }
        Ok(user)
    }
}

pub(super) fn private_dir(path: &Path) -> Result<()> {
    // Install the protected inheritable ACL at creation, never chmod after first use.
    unsafe {
        let mut sid = null_mut();
        let user = user_token()?;
        if ConvertSidToStringSidW(user.as_ptr().cast_mut().cast(), &mut sid) == 0 {
            return Err(Unavailable);
        }
        let value = PCWSTR(sid).to_string();
        LocalFree(sid.cast());
        let acl = format!(
            "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{})",
            value.map_err(|_| Unavailable)?
        );
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(Path::new(&acl)).as_ptr(),
            SDDL_REVISION_1,
            &mut sa.lpSecurityDescriptor,
            null_mut(),
        ) == 0
        {
            return Err(Unavailable);
        }
        let created = CreateDirectoryW(wide(path).as_ptr(), &sa);
        LocalFree(sa.lpSecurityDescriptor);
        (created != 0).then_some(()).ok_or(Unavailable)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Parent,
    Private,
    File,
}

fn inspect(path: &Path, kind: Kind, user: &User) -> Result<bool> {
    let file = match OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => return Ok(false),
        Err(_) => return Err(Unavailable),
    };
    inspect_handle(&file, kind, user)
}

fn inspect_handle(file: &File, kind: Kind, user: &User) -> Result<bool> {
    let handle = file.as_raw_handle();
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) == (kind == Kind::File)
        || (kind == Kind::File && info.nNumberOfLinks != 1)
    {
        return Err(Unavailable);
    }
    let (mut owner, mut acl, mut sd) = (null_mut(), null_mut(), null_mut());
    unsafe {
        if GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut sd,
        ) != 0
        {
            return Err(Unavailable);
        }
        let permitted = allowed(owner, acl, kind, user.as_ptr().cast_mut().cast());
        LocalFree(sd);
        permitted.then_some(true).ok_or(Unavailable)
    }
}

// All pointers are from the same live GetSecurityInfo allocation or token buffer.
unsafe fn allowed(owner: PSID, acl: *mut ACL, kind: Kind, user: PSID) -> bool {
    let trusted = |sid| unsafe {
        EqualSid(sid, user) != 0
            || IsWellKnownSid(sid, WinLocalSystemSid) != 0
            || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
    };
    unsafe {
        if owner.is_null() || !trusted(owner) || acl.is_null() {
            return false;
        }
        let mut inherited_user = false;
        for i in 0..u32::from((*acl).AceCount) {
            let mut raw = null_mut();
            if GetAce(acl, i, &mut raw) == 0 {
                return false;
            }
            match u32::from((*raw.cast::<ACE_HEADER>()).AceType) {
                ACCESS_DENIED_ACE_TYPE => continue,
                ACCESS_ALLOWED_ACE_TYPE => (),
                _ => return false,
            }
            let ace = raw.cast::<ACCESS_ALLOWED_ACE>();
            let sid = (&raw mut (*ace).SidStart).cast();
            if !trusted(sid)
                && (kind != Kind::Parent
                    || (*ace).Mask & !(FILE_GENERIC_READ | FILE_GENERIC_EXECUTE) != 0)
            {
                return false;
            }
            inherited_user |= EqualSid(sid, user) != 0
                && u32::from((*ace).Header.AceFlags) & OBJECT_INHERIT_ACE != 0;
        }
        kind != Kind::Private || inherited_user
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::SystemTime};

    #[test]
    fn private_files_exclude_orphans_links_and_unexpected_sidecars() {
        let dir = std::env::temp_dir().join(format!(
            "ox52-path-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        private_dir(&dir).unwrap();
        let mut pins = Vec::new();
        let db = prepare(dir.clone(), &mut pins).unwrap();
        assert!(fs::rename(&dir, dir.with_extension("moved")).is_err());
        drop(pins);
        fs::rename(&dir, dir.with_extension("moved")).unwrap();
        fs::rename(dir.with_extension("moved"), &dir).unwrap();
        assert_eq!(db, dir.join("io.github.kuhora.oxidex/data/state.sqlite3"));
        assert_eq!(db, prepare(dir.clone(), &mut Vec::new()).unwrap());
        let data = db.parent().unwrap();
        let journal = data.join("state.sqlite3-journal");
        check(&db).unwrap();
        fs::write(&journal, []).unwrap();
        assert_eq!(check(&db), Err(Unavailable));
        fs::write(&db, []).unwrap();
        check(&db).unwrap();
        fs::remove_file(&journal).unwrap();
        fs::hard_link(&db, &journal).unwrap();
        assert_eq!(check(&db), Err(Unavailable));
        fs::remove_file(journal).unwrap();
        for name in ["state.sqlite3-wal", "state.sqlite3-shm"] {
            let other = data.join(name);
            fs::write(&other, []).unwrap();
            assert_eq!(check(&db), Err(Unavailable));
            fs::remove_file(other).unwrap();
        }
        fs::remove_file(&db).unwrap();
        fs::remove_dir(data).unwrap();
        fs::remove_dir(data.parent().unwrap()).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn rejects_acl_exposing_data_to_everyone() {
        let mut user = user_token().unwrap();
        let sid = user.as_mut_ptr().cast();
        unsafe {
            let mut sd = null_mut();
            assert_ne!(
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    windows::core::w!("D:P(A;OICI;FR;;;WD)").as_ptr(),
                    SDDL_REVISION_1,
                    &mut sd,
                    null_mut()
                ),
                0
            );
            let mut acl = null_mut();
            assert_ne!(GetSecurityDescriptorDacl(sd, &mut 0, &mut acl, &mut 0), 0);
            assert!(!allowed(sid, acl, Kind::File, sid));
            LocalFree(sd);
        }
    }
}
