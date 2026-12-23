use super::*;
use std::{fs, process::Command, sync::Barrier};
use uuid::Uuid;
use zeroize::Zeroizing;

pub(crate) struct Fixture(PathBuf);
impl Fixture {
    pub(crate) fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("ox52-{}", Uuid::new_v4()));
        path::private_dir(&dir).unwrap();
        Self(dir.join("state.sqlite3"))
    }
    pub(crate) fn start(&self) -> Storage {
        let file = self.0.clone();
        Storage::spawn(move |_| Ok(file)).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if !thread::panicking() {
            if self.0.exists() {
                fs::remove_file(&self.0).unwrap()
            }
            let lock = self.0.with_file_name("state.sqlite3.lock");
            if lock.exists() {
                fs::remove_file(lock).unwrap();
            }
            fs::remove_dir(self.0.parent().unwrap()).unwrap();
        }
    }
}

fn profile() -> Profile {
    Profile {
        mysql: false,
        label: "Teste 東京".into(),
        host: "localhost".into(),
        port: 5432,
        database: "données".into(),
        username: "usuário".into(),
        production: true,
        read_only: true,
        ca_sha256: Some([7; 32]),
    }
}

#[test]
fn password_save_requires_an_idle_worker() {
    let f = Fixture::new();
    let store = f.start();
    let r = create(&store);
    let pending = store.submit(Request::List).unwrap();
    let save = Request::Credential(r, Action::Save(Zeroizing::new("synthetic".into())));
    assert!(matches!(store.submit(save), Err(Error::Busy)));
    drop(pending);
    close(&store);
}

#[test]
#[ignore = "writes only new random Local fixture generations in Windows Credential Manager"]
fn disposable_windows_vault_crash_rotation_and_forget() {
    use protocol::Vault;
    use vault::WindowsVault;

    const CHILD: &str = "OXIDEX_53_PENDING_FIXTURE";
    struct Interrupt;
    impl Vault for Interrupt {
        fn read(&self, r: &Record, id: Uuid) -> Result<Option<Zeroizing<String>>> {
            WindowsVault.read(r, id)
        }
        fn write(&self, r: &Record, id: Uuid, s: &str) -> Result<()> {
            WindowsVault.write(r, id, s)?;
            std::process::exit(73)
        }
        fn remove(&self, _: &Record, _: Uuid) -> Result<()> {
            unreachable!()
        }
    }
    let save = |s: &str| Action::Save(Zeroizing::new(s.to_owned()));
    if let Ok(nonce) = std::env::var(CHILD) {
        let id = Uuid::parse_str(&nonce).unwrap();
        let path = std::env::temp_dir()
            .join(format!("ox52-{id}"))
            .join("state.sqlite3");
        let _lease = path::lease(&path).unwrap();
        let mut db = db::open(&path).unwrap();
        let r = records::profiles(&db).unwrap().pop().unwrap();
        assert!(r.profile == profile() && r.revision == 1);
        let marker = Zeroizing::new(Uuid::new_v4().to_string());
        protocol::execute(&mut db, r, Action::Save(marker), &Interrupt).unwrap();
        unreachable!()
    }
    let f = Fixture::new();
    let s = f.start();
    let initial = create(&s);
    close(&s);
    let nonce = f.0.parent().unwrap().file_name().unwrap().to_str().unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "desktop::storage::tests::disposable_windows_vault_crash_rotation_and_forget",
        ])
        .env(CHILD, &nonce[5..])
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(73));
    let generation = || {
        let reader =
            rusqlite::Connection::open_with_flags(&f.0, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        Uuid::from_bytes(
            reader
                .query_row(
                    "SELECT coalesce(cleanup,active) FROM credentials",
                    [],
                    |r| r.get(0),
                )
                .unwrap(),
        )
    };
    let abandoned = generation();
    let s = f.start();
    let get = || {
        let Response::Profile(r) = call(&s, Request::Get(initial.id)).unwrap() else {
            panic!()
        };
        r
    };
    let act = |a| call(&s, Request::Credential(get(), a));
    assert!(matches!(act(Action::Use), Err(Error::Conflict)));
    assert!(matches!(
        act(Action::Status),
        Ok(Response::Status(Status::Pending))
    ));
    let marker = WindowsVault.read(&initial, abandoned).unwrap().unwrap();
    act(Action::Retry).unwrap();
    assert!(WindowsVault.read(&initial, abandoned).unwrap().is_none());
    act(save(&marker)).unwrap();
    let first = generation();
    let mut changed = initial.clone();
    changed.profile.port += 1;
    assert_eq!(WindowsVault.remove(&changed, first), Err(Error::Mismatch));
    assert_eq!(
        WindowsVault.write(&initial, first, &marker),
        Err(Error::Conflict)
    );
    let replacement = Zeroizing::new(Uuid::new_v4().to_string());
    act(save(&replacement)).unwrap();
    let second = generation();
    assert_ne!(first, second);
    assert!(WindowsVault.read(&initial, first).unwrap().is_none());
    assert!(matches!(act(Action::Use), Ok(Response::Secret(s)) if s == replacement));
    act(Action::Forget).unwrap();
    assert!(WindowsVault.read(&initial, second).unwrap().is_none());
    assert!(matches!(act(Action::Use), Err(Error::Conflict)));
    close(&s);
    let _lease = path::lease(&f.0).unwrap();
    let db = db::open(&f.0).unwrap();
    db.execute_batch("PRAGMA cache_size=1; BEGIN IMMEDIATE; UPDATE profiles SET label='scan'")
        .unwrap();
    db.cache_flush().unwrap();
    assert!(
        fs::metadata(f.0.with_file_name("state.sqlite3-journal"))
            .unwrap()
            .len()
            > 512
    );
    for file in [&f.0, &f.0.with_file_name("state.sqlite3-journal")] {
        let bytes = fs::read(file).unwrap();
        for secret in [&marker, &replacement] {
            assert!(
                !bytes
                    .windows(secret.len())
                    .any(|chunk| chunk == secret.as_bytes())
            );
        }
    }
    db.execute_batch("ROLLBACK").unwrap();
}
fn call(s: &Storage, r: Request) -> Result<Response> {
    s.submit(r)?
        .blocking_recv()
        .map_err(|_| Error::Unconfirmed)?
        .0
}
pub(crate) fn close(s: &Storage) {
    let end = Instant::now() + super::super::mapped_assets::EXIT_BUDGET;
    assert!(confirm(s.stop(end).unwrap(), end));
    assert!(matches!(s.submit(Request::List), Err(Error::Closed)));
}
fn create(s: &Storage) -> Record {
    let Response::Profile(r) = call(s, Request::Create(profile())).unwrap() else {
        panic!()
    };
    assert_eq!(r.revision, 1);
    r
}
fn prefs(s: &Storage) -> (i64, Preferences) {
    let Response::Preferences(Some(p)) = call(s, Request::Preferences).unwrap() else {
        panic!()
    };
    p
}

#[test]
fn restart_revision_conflicts_and_atomic_reference_cleanup() {
    let f = Fixture::new();
    let s = f.start();
    let r = create(&s);
    let p = Preferences {
        explorer_width: 320,
        results_height: 240,
        last_profile: Some(r.id),
    };
    call(&s, Request::SavePreferences(None, p.clone())).unwrap();
    let rev = prefs(&s).0;
    close(&s);
    let s = f.start();
    let Response::Profile(mut saved) = call(&s, Request::Get(r.id)).unwrap() else {
        panic!()
    };
    assert!(saved == r && prefs(&s) == (rev, p.clone()));
    saved.profile.label = "Updated".into();
    thread::scope(|scope| {
        let a = scope.spawn(|| call(&s, Request::Update(saved.clone())));
        let b = call(&s, Request::Update(saved.clone()));
        let a = a.join().unwrap();
        assert!(matches!(
            (a, b),
            (Ok(_), Err(Error::Conflict)) | (Err(Error::Conflict), Ok(_))
        ));
    });
    assert!(matches!(
        call(&s, Request::Delete(r.id, 1)),
        Err(Error::Conflict)
    ));
    assert!(prefs(&s) == (rev, p.clone()));
    call(&s, Request::Delete(r.id, 2)).unwrap();
    let (next, mut cleared) = prefs(&s);
    assert_eq!(next, rev + 1);
    assert_eq!(cleared.last_profile, None);
    assert!(matches!(
        call(&s, Request::SavePreferences(Some(next), p)),
        Err(Error::Conflict)
    ));
    cleared.explorer_width = 256;
    call(&s, Request::SavePreferences(Some(next), cleared)).unwrap();
    call(&s, Request::ResetPreferences(next + 1)).unwrap();
    assert!(matches!(
        call(&s, Request::Preferences),
        Ok(Response::Preferences(None))
    ));
    assert!(matches!(call(&s,Request::List),Ok(Response::Profiles(v)) if v.is_empty()));
    close(&s);
}

#[test]
fn bounded_even_with_unread_replies_and_drain_on_shutdown() {
    let f = Fixture::new();
    let barrier = Arc::new(Barrier::new(2));
    let wait = barrier.clone();
    let file = f.0.clone();
    let s = Storage::spawn(move |_| {
        wait.wait();
        Ok(file)
    })
    .unwrap();
    let replies: Vec<_> = (0..CAPACITY)
        .map(|_| s.submit(Request::Create(profile())).unwrap())
        .collect();
    assert!(matches!(s.submit(Request::List), Err(Error::Busy)));
    barrier.wait();
    let mut replies = replies;
    let last = replies.pop().unwrap().blocking_recv().unwrap();
    assert!(last.0.is_ok());
    assert!(matches!(s.submit(Request::List), Err(Error::Busy)));
    drop(last);
    let pending = s.submit(Request::Create(profile())).unwrap();
    close(&s);
    drop(pending);
    drop(replies);
    let s = f.start();
    assert!(matches!(call(&s,Request::List),Ok(Response::Profiles(v)) if v.len()==CAPACITY+1));
    close(&s);
}

#[test]
fn a_late_confirmation_never_reports_clean_shutdown() {
    let end = Instant::now();
    let worker = thread::spawn(|| true);
    while !worker.is_finished() {
        thread::yield_now();
    }
    assert!(!confirm(worker, end));
}

#[test]
fn blocked_worker_expires_without_dispatching_the_saturated_queue() {
    let f = Fixture::new();
    let file = f.0.clone();
    let (ready, entered) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let s = Storage::spawn(move |_| {
        ready.send(()).unwrap();
        blocked
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        Ok(file)
    })
    .unwrap();
    let replies: Vec<_> = (0..CAPACITY)
        .map(|_| s.submit(Request::Create(profile())).unwrap())
        .collect();
    entered.recv().unwrap();
    assert!(matches!(s.submit(Request::List), Err(Error::Busy)));
    let start = Instant::now();
    let end = start + std::time::Duration::from_millis(50);
    assert!(!confirm(s.stop(end).unwrap(), end));
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
    assert!(matches!(s.submit(Request::List), Err(Error::Closed)));
    // Windows waits in whole milliseconds and can return before the Rust deadline.
    while Instant::now() < end {
        thread::yield_now();
    }
    release.send(()).unwrap();
    for reply in replies {
        assert!(matches!(
            reply.blocking_recv().unwrap().0,
            Err(Error::Closed)
        ));
    }
    assert!(!f.0.exists());
}

#[test]
fn fatal_error_closes_before_reply_and_rejects_queued_writes() {
    let (release, blocked) = mpsc::channel();
    let s = Storage::spawn(move |_| {
        blocked.recv().unwrap();
        Err(Error::Unavailable)
    })
    .unwrap();
    let first = s.submit(Request::List).unwrap();
    let queued: Vec<_> = (1..CAPACITY)
        .map(|_| s.submit(Request::Create(profile())).unwrap())
        .collect();
    release.send(()).unwrap();
    let answer = first.blocking_recv().unwrap();
    assert!(matches!(answer.0, Err(Error::Unavailable)));
    assert!(matches!(s.submit(Request::List), Err(Error::Closed)));
    for reply in queued {
        assert!(matches!(
            reply.blocking_recv().unwrap().0,
            Err(Error::Closed)
        ));
    }
    close(&s);
}

#[test]
fn competing_host_cannot_open_until_the_owner_closes() {
    let f = Fixture::new();
    let owner = f.start();
    let saved = create(&owner);
    let other = f.start();
    assert!(matches!(
        call(&other, Request::Delete(saved.id, 1)),
        Err(Error::Busy)
    ));
    close(&owner);
    assert!(matches!(call(&other, Request::Get(saved.id)), Ok(Response::Profile(r)) if r == saved));
    close(&other);
}

#[test]
fn busy_first_open_can_be_retried_explicitly() {
    let f = Fixture::new();
    let external = db::open(&f.0).unwrap();
    external.execute_batch("BEGIN IMMEDIATE").unwrap();
    let s = f.start();
    assert!(matches!(call(&s, Request::List), Err(Error::Busy)));
    external.execute_batch("ROLLBACK").unwrap();
    create(&s);
    external
        .execute_batch("CREATE VIEW extra AS SELECT 1")
        .unwrap();
    assert!(matches!(call(&s, Request::List), Err(Error::Incompatible)));
    close(&s);
}

#[test]
fn invalid_credentials_and_limits() {
    let f = Fixture::new();
    let s = f.start();
    for bad in [
        Profile {
            username: "user:OX52_PASSWORD".into(),
            ..profile()
        },
        Profile {
            host: "postgresql://u:OX52_PASSWORD@localhost".into(),
            ..profile()
        },
        Profile {
            label: "a".repeat(129).into(),
            ..profile()
        },
        Profile {
            database: "a".repeat(64).into(),
            ..profile()
        },
        Profile {
            port: 0,
            ..profile()
        },
    ] {
        assert!(matches!(
            s.submit(Request::Create(bad)),
            Err(Error::Invalid)
        ));
    }
    assert!(!f.0.exists());
    for _ in 0..100 {
        create(&s);
    }
    assert!(matches!(
        call(&s, Request::Create(profile())),
        Err(Error::Limit)
    ));
    close(&s);
    let bytes = fs::read(&f.0).unwrap();
    assert!(bytes.len() <= 32 * 1024 * 1024);
    assert!(!bytes.windows(13).any(|v| v == b"OX52_PASSWORD"));
}

#[test]
fn readonly_database_refuses_writes_without_fallback() {
    let f = Fixture::new();
    drop(db::open(&f.0).unwrap());
    let original = fs::read(&f.0).unwrap();
    let permissions = fs::metadata(&f.0).unwrap().permissions();
    let mut denied = permissions.clone();
    denied.set_readonly(true);
    fs::set_permissions(&f.0, denied).unwrap();
    let s = f.start();
    let answer = call(&s, Request::Create(profile()));
    close(&s);
    fs::set_permissions(&f.0, permissions).unwrap();
    assert!(matches!(answer, Err(Error::Unavailable)));
    assert_eq!(fs::read(&f.0).unwrap(), original);
}

#[test]
fn blocked_commit_is_unconfirmed_and_never_replayed() {
    let f = Fixture::new();
    let reader = db::open(&f.0).unwrap();
    let s = f.start();
    call(&s, Request::List).unwrap();
    reader
        .execute_batch("BEGIN; SELECT * FROM profiles")
        .unwrap();
    assert!(matches!(
        call(&s, Request::Create(profile())),
        Err(Error::Unconfirmed)
    ));
    close(&s);
    reader.execute_batch("ROLLBACK").unwrap();
    let s = f.start();
    assert!(matches!(call(&s, Request::List), Ok(Response::Profiles(v)) if v.is_empty()));
    close(&s);
}

#[test]
fn preference_revision_limit_blocks_related_delete() {
    let f = Fixture::new();
    let s = f.start();
    let saved = create(&s);
    let db = db::open(&f.0).unwrap();
    db.execute(
        "INSERT INTO preferences VALUES(1,?1,240,180,?2)",
        rusqlite::params![i64::MAX, saved.id.as_bytes()],
    )
    .unwrap();
    assert!(matches!(
        call(&s, Request::Delete(saved.id, 2)),
        Err(Error::Conflict)
    ));
    assert!(matches!(
        call(&s, Request::Delete(saved.id, 1)),
        Err(Error::Limit)
    ));
    assert_eq!(prefs(&s).1.last_profile, Some(saved.id));
    assert!(call(&s, Request::Get(saved.id)).is_ok());
    close(&s);
}

#[test]
fn damaged_files_preserved_and_no_unavailable_fallback() {
    for bytes in [vec![], vec![0x44; 4096]] {
        let f = Fixture::new();
        fs::write(&f.0, &bytes).unwrap();
        let s = f.start();
        assert!(matches!(call(&s, Request::List), Err(Error::Corrupt)));
        close(&s);
        assert_eq!(fs::read(&f.0).unwrap(), bytes);
    }
    let s = Storage::spawn(|_| Err(Error::Unavailable)).unwrap();
    assert!(matches!(call(&s, Request::List), Err(Error::Unavailable)));
    close(&s);
    close(&Storage::spawn(|_| panic!("temporary runs must not open storage")).unwrap());
}

#[test]
fn interrupted_writer_recovers_committed_state() {
    crash_fixture(false);
}
#[test]
fn failed_recovery_preserves_both_files() {
    crash_fixture(true);
}
fn crash_fixture(invalid: bool) {
    const CHILD: &str = "OXIDEX_52_CRASH_FIXTURE";
    if let Ok(nonce) = std::env::var(CHILD) {
        let id = Uuid::parse_str(&nonce).unwrap();
        let file = std::env::temp_dir()
            .join(format!("ox52-{id}"))
            .join("state.sqlite3");
        path::check(&file).unwrap();
        let db = db::open(&file).unwrap();
        if invalid {
            db.execute_batch("CREATE VIEW extra AS SELECT 1").unwrap();
        }
        db.execute_batch(
            "PRAGMA cache_size=1; BEGIN IMMEDIATE; UPDATE profiles SET label='uncommitted';",
        )
        .unwrap();
        db.cache_flush().unwrap();
        std::process::exit(73);
    }
    let f = Fixture::new();
    let s = f.start();
    let saved = create(&s);
    close(&s);
    let name = f.0.parent().unwrap().file_name().unwrap().to_str().unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            if invalid {
                "desktop::storage::tests::failed_recovery_preserves_both_files"
            } else {
                "desktop::storage::tests::interrupted_writer_recovers_committed_state"
            },
        ])
        .env(CHILD, &name[5..])
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(73));
    let journal = f.0.with_file_name("state.sqlite3-journal");
    assert!(fs::metadata(&journal).unwrap().len() > 512);
    for file in [&f.0, &journal] {
        let bytes = fs::read(file).unwrap();
        assert!(!bytes.windows(13).any(|v| v == b"OX52_PASSWORD"));
    }
    // Simulate a second interruption while checking the private recovery copy.
    fs::write(f.0.with_file_name("state.sqlite3.probe"), b"partial").unwrap();
    fs::write(
        f.0.with_file_name("state.sqlite3.probe-journal"),
        b"partial",
    )
    .unwrap();
    let s = f.start();
    if invalid {
        let original = fs::read(&f.0).unwrap();
        let log = fs::read(&journal).unwrap();
        assert!(matches!(call(&s, Request::List), Err(Error::Incompatible)));
        close(&s);
        assert_eq!(fs::read(&f.0).unwrap(), original);
        assert_eq!(fs::read(&journal).unwrap(), log);
        fs::remove_file(journal).unwrap();
        return;
    }
    assert!(matches!(call(&s,Request::Get(saved.id)),Ok(Response::Profile(r)) if r==saved));
    close(&s);
    assert!(!journal.exists());
}

#[test]
fn timed_out_history_clear_commits_and_followup_reads_reconcile() {
    let f = Fixture::new();
    let s = f.start();
    let id = create(&s).id;
    let live = Arc::new(AtomicBool::new(true));
    let Response::History(history::Reply::Policy(policy)) = call(
        &s,
        Request::History(
            id,
            history::Action::Configure {
                enabled: true,
                days: 7,
            },
        ),
    )
    .unwrap() else {
        panic!()
    };
    call(
        &s,
        Request::History(
            id,
            history::Action::Insert {
                generation: policy.generation,
                key: Uuid::new_v4(),
                sql: "SELECT 1".into(),
                mode: history::Mode::Statement,
                alive: live.clone(),
            },
        ),
    )
    .unwrap();
    close(&s);

    let (release, blocked) = mpsc::channel();
    let path = f.0.clone();
    let s = Storage::spawn(move |_| {
        blocked.recv().unwrap();
        Ok(path)
    })
    .unwrap();
    assert!(matches!(
        s.history_call(id, history::Action::Clear, live.clone()),
        Err(Error::Unconfirmed)
    ));
    release.send(()).unwrap();
    let read = Request::History(
        id,
        history::Action::List {
            search: String::new(),
            before: None,
        },
    );
    assert!(
        matches!(call(&s, read), Ok(Response::History(history::Reply::Page(rows, false))) if rows.is_empty())
    );
    close(&s);
    let s = f.start();
    let read = Request::History(
        id,
        history::Action::List {
            search: String::new(),
            before: None,
        },
    );
    assert!(
        matches!(call(&s, read), Ok(Response::History(history::Reply::Page(rows, false))) if rows.is_empty())
    );
    close(&s);
}

#[test]
fn revoked_queued_history_mutation_never_reaches_sqlite() {
    let f = Fixture::new();
    let s = f.start();
    let id = create(&s).id;
    close(&s);

    let (release, blocked) = mpsc::channel();
    let path = f.0.clone();
    let s = Storage::spawn(move |_| {
        blocked.recv().unwrap();
        Ok(path)
    })
    .unwrap();
    let live = Arc::new(AtomicBool::new(true));
    let request = || {
        Request::History(
            id,
            history::Action::Configure {
                enabled: true,
                days: 7,
            },
        )
    };
    let queued = s
        .submit_scoped(request(), Some(live.clone()), None)
        .unwrap();
    live.store(false, Ordering::Release);
    assert!(matches!(
        s.submit_scoped(request(), Some(live), None),
        Err(Error::Closed)
    ));
    release.send(()).unwrap();
    assert!(matches!(
        queued.blocking_recv().unwrap().0,
        Err(Error::Closed)
    ));
    let Response::History(history::Reply::Policy(policy)) =
        call(&s, Request::History(id, history::Action::Policy)).unwrap()
    else {
        panic!()
    };
    assert!(!policy.enabled);
    assert_eq!(policy.generation, 0);
    close(&s);
}

#[test]
fn revocation_discards_history_response_after_commit() {
    let f = Fixture::new();
    let s = f.start();
    let id = create(&s).id;
    let live = Arc::new(AtomicBool::new(true));
    let reply = s
        .submit_scoped(
            Request::History(
                id,
                history::Action::Configure {
                    enabled: true,
                    days: 7,
                },
            ),
            Some(live.clone()),
            None,
        )
        .unwrap();
    // A later read proves the writer committed and published the earlier response.
    let Response::History(history::Reply::Policy(policy)) =
        call(&s, Request::History(id, history::Action::Policy)).unwrap()
    else {
        panic!()
    };
    assert!(policy.enabled);
    assert_eq!(policy.days, 7);

    live.store(false, Ordering::Release);
    assert!(matches!(
        Storage::wait_history(reply, &live),
        Err(Error::Closed)
    ));
    close(&s);
}
