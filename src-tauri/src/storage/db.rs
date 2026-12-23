use super::{Error, Result, validate_rows};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, config::DbConfig, limits::Limit};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    time::Duration,
};
use uuid::Uuid;
use windows_sys::Win32::Storage::FileSystem::MoveFileW;

const APPLICATION: i32 = i32::from_be_bytes(*b"OXDX");
const PAGE_SIZE: i64 = 4096;
const PAGES: i64 = 8192;

// Keep these definitions immutable. They also identify the exact schema of each version.
const PROFILES: &str = "CREATE TABLE profiles(
    id BLOB PRIMARY KEY CHECK(length(id)=16),
    revision INTEGER NOT NULL CHECK(revision>0),
    label TEXT NOT NULL CHECK(octet_length(label) BETWEEN 1 AND 128),
    host TEXT NOT NULL CHECK(octet_length(host) BETWEEN 1 AND 255),
    port INTEGER NOT NULL CHECK(port BETWEEN 1 AND 65535),
    database_name TEXT NOT NULL CHECK(octet_length(database_name) BETWEEN 1 AND 63),
    username TEXT NOT NULL CHECK(octet_length(username) BETWEEN 1 AND 63),
    read_only INTEGER NOT NULL CHECK(read_only IN (0,1)),
    production INTEGER NOT NULL CHECK(production IN (0,1)),
    ca_sha256 BLOB CHECK(length(ca_sha256)=32)
) STRICT, WITHOUT ROWID";

const PREFERENCES: &str = "CREATE TABLE preferences(
    id INTEGER PRIMARY KEY CHECK(id=1),
    revision INTEGER NOT NULL CHECK(revision>0),
    explorer_width INTEGER NOT NULL CHECK(explorer_width BETWEEN 120 AND 1024),
    results_height INTEGER NOT NULL CHECK(results_height BETWEEN 80 AND 2048),
    last_profile BLOB REFERENCES profiles(id) ON DELETE SET NULL
) STRICT";

const CREDENTIALS: &str = "CREATE TABLE credentials(
    profile BLOB PRIMARY KEY REFERENCES profiles(id),
    active BLOB CHECK(length(active)=16),
    cleanup BLOB CHECK(length(cleanup)=16),
    deleting INTEGER NOT NULL CHECK(deleting IN (0,1)),
    CHECK(active IS NOT cleanup),
    CHECK(deleting=0 OR active IS NULL)
) STRICT, WITHOUT ROWID";

const HISTORY_POLICY: &str = "CREATE TABLE history_policy(
    profile BLOB PRIMARY KEY REFERENCES profiles(id) ON DELETE CASCADE,
    generation INTEGER NOT NULL CHECK(generation>0),
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    days INTEGER NOT NULL CHECK(days BETWEEN 1 AND 30)
) STRICT, WITHOUT ROWID";

const HISTORY: &str = "CREATE TABLE history(
    id INTEGER PRIMARY KEY AUTOINCREMENT CHECK(id BETWEEN 1 AND 9007199254740991),
    profile BLOB NOT NULL REFERENCES history_policy(profile) ON DELETE CASCADE,
    generation INTEGER NOT NULL CHECK(generation>0),
    ticket BLOB NOT NULL CHECK(length(ticket)=16),
    created INTEGER NOT NULL CHECK(created BETWEEN 0 AND 253402300799),
    source TEXT NOT NULL CHECK(octet_length(source) BETWEEN 1 AND 4096 AND instr(source,char(0))=0),
    mode INTEGER NOT NULL CHECK(mode IN (0,1)),
    outcome INTEGER NOT NULL CHECK(outcome BETWEEN 0 AND 4)
) STRICT";

const MYSQL_PROFILES: &str = "CREATE TABLE mysql_profiles(profile BLOB PRIMARY KEY REFERENCES profiles(id) ON DELETE CASCADE) STRICT, WITHOUT ROWID";

const TICKET: &str = "CREATE UNIQUE INDEX history_ticket ON history(ticket)";

// The participant lease is held across marker creation, publication and cleanup.
fn begin_bootstrap(path: &Path) -> Result<std::path::PathBuf> {
    let id = Uuid::new_v4();
    let temp = path.with_file_name(format!("{id}.new"));
    if super::path::scratch(&temp)? || super::path::scratch(&temp.with_extension("new-journal"))? {
        return Err(Error::Unavailable);
    }
    let stage = path.with_extension("bootstrap.tmp");
    let mut marker = File::create_new(&stage).map_err(|_| Error::Unavailable)?;
    marker
        .write_all(b"OXDX-NEW")
        .and_then(|_| marker.write_all(id.as_bytes()))
        .and_then(|_| marker.sync_all())
        .map_err(|_| Error::Unavailable)?;
    drop(marker);
    publish_file(&stage, &path.with_extension("bootstrap"))?;
    Ok(temp)
}

fn cleanup_bootstrap(path: &Path) -> Result<()> {
    let stage = path.with_extension("bootstrap.tmp");
    if super::path::scratch(&stage)? {
        // No database file can have been created from an unpublished marker.
        let mut bytes = Vec::new();
        File::open(&stage)
            .and_then(|f| f.take(25).read_to_end(&mut bytes))
            .map_err(|_| Error::Unavailable)?;
        if bytes.len() > 24 || !bytes.starts_with(&b"OXDX-NEW"[..bytes.len().min(8)]) {
            return Err(Error::Unavailable);
        }
        fs::remove_file(stage).map_err(|_| Error::Unavailable)?;
    }
    let marker = path.with_extension("bootstrap");
    if !super::path::scratch(&marker)? {
        return Ok(());
    }
    let mut bytes = [0; 24];
    let mut file = File::open(&marker).map_err(|_| Error::Unavailable)?;
    if file.metadata().map_err(|_| Error::Unavailable)?.len() != 24
        || file.read_exact(&mut bytes).is_err()
        || &bytes[..8] != b"OXDX-NEW"
    {
        return Err(Error::Unavailable);
    }
    drop(file);
    let id = Uuid::from_slice(&bytes[8..]).map_err(|_| Error::Unavailable)?;
    if id.get_version_num() != 4 || id.get_variant() != uuid::Variant::RFC4122 {
        return Err(Error::Unavailable);
    }
    for suffix in ["new-journal", "new"] {
        let scratch = path.with_file_name(format!("{id}.{suffix}"));
        if super::path::scratch(&scratch)? {
            fs::remove_file(scratch).map_err(|_| Error::Unavailable)?;
        }
    }
    fs::remove_file(marker).map_err(|_| Error::Unavailable)
}

fn publish(path: &Path) -> Result<()> {
    let temp = begin_bootstrap(path)?;
    File::create_new(&temp).map_err(|_| Error::Unavailable)?;
    let result = (|| {
        super::path::check(&temp)?;
        connect(&temp, true)?
            .close()
            .map_err(|_| Error::Unavailable)?;
        super::path::check(path)?;
        publish_file(&temp, path)
    })();
    cleanup_bootstrap(path)?;
    result
}

fn publish_file(temp: &Path, path: &Path) -> Result<()> {
    // Both NUL-terminated paths are siblings. MoveFileW never replaces a winner.
    if unsafe {
        MoveFileW(
            super::path::wide(temp).as_ptr(),
            super::path::wide(path).as_ptr(),
        )
    } == 0
    {
        return Err(match std::io::Error::last_os_error().kind() {
            std::io::ErrorKind::AlreadyExists => Error::Busy,
            _ => Error::Unavailable,
        });
    }
    Ok(())
}

pub(super) fn open(path: &Path) -> Result<Connection> {
    cleanup_bootstrap(path)?;
    if !path.try_exists().map_err(|_| Error::Unavailable)? {
        publish(path)?;
    }
    let mut file = File::open(path).map_err(|_| Error::Unavailable)?;
    let size = file.metadata().map_err(|_| Error::Unavailable)?.len();
    if size > (PAGE_SIZE * PAGES) as u64 {
        return Err(Error::Limit);
    }
    // Do not let opening an unsupported WAL file checkpoint or create sidecars.
    let mut header = [0; 20];
    if size < PAGE_SIZE as u64
        || file.read_exact(&mut header).is_err()
        || &header[..16] != b"SQLite format 3\0"
    {
        return Err(Error::Corrupt);
    }
    if header[18..] != [1, 1] {
        return Err(Error::Incompatible);
    }
    drop(file);
    let probe = path.with_file_name("state.sqlite3.probe");
    let sidecar = path.with_file_name("state.sqlite3.probe-journal");
    let journal = super::path::check(path)?;
    if journal
        || probe.try_exists().map_err(|_| Error::Unavailable)?
        || sidecar.try_exists().map_err(|_| Error::Unavailable)?
    {
        probe_recovery(path, &probe, &sidecar, journal)?;
        // At the exact handoff the source handles are gone, but no host can enter.
        #[cfg(test)]
        assert!(matches!(super::path::lease(path), Err(Error::Busy)));
    }
    connect(path, false)
}

// SQLite can consume a hot journal before it lets us inspect the schema.
fn probe_recovery(path: &Path, probe: &Path, sidecar: &Path, journal: bool) -> Result<()> {
    let snapshot = |source: &Path| {
        File::options()
            .read(true)
            .share_mode(0)
            .open(source)
            .map_err(|e| match e.raw_os_error() {
                Some(code)
                    if code as u32 == windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION
                        || e.kind() == std::io::ErrorKind::NotFound =>
                {
                    Error::Busy
                }
                _ => Error::Unavailable,
            })
    };
    let mut main = snapshot(path)?;
    // Only the holder of the exclusive main handle may touch these reserved scratch names.
    let cleanup = || -> Result<()> {
        for file in [sidecar, probe] {
            if super::path::scratch(file)? {
                fs::remove_file(file).map_err(|_| Error::Unavailable)?;
            }
        }
        Ok(())
    };
    cleanup()?;
    if !journal {
        return Ok(());
    }
    let mut log = snapshot(&path.with_file_name("state.sqlite3-journal"))?;
    let copy = |source: &mut File, dest: &Path, limit: u64| -> Result<()> {
        if source.metadata().map_err(|_| Error::Unavailable)?.len() > limit {
            return Err(Error::Limit);
        }
        let mut out = File::create_new(dest).map_err(|_| Error::Unavailable)?;
        std::io::copy(source, &mut out).map_err(|_| Error::Unavailable)?;
        Ok(())
    };
    let max = (PAGE_SIZE * PAGES) as u64;
    let result = (|| {
        copy(&mut main, probe, max)?;
        copy(&mut log, sidecar, 2 * max)?;
        super::path::check(probe)?;
        connect(probe, false)?
            .close()
            .map_err(|_| Error::Unavailable)
    })();
    cleanup()?;
    result
}

fn connect(path: &Path, fresh: bool) -> Result<Connection> {
    let mut db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::ZERO)?;
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 16 * 1024)?;
    db.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
    if db.is_readonly("main")?
        || !db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?
        || db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?
        || db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)?
    {
        return Err(Error::Unavailable);
    }
    if fresh {
        db.pragma_update(None, "page_size", PAGE_SIZE)?;
    }
    for (name, expected) in [
        ("foreign_keys", 1),
        ("secure_delete", 1),
        ("temp_store", 2),
        ("synchronous", 2),
        ("max_page_count", PAGES),
    ] {
        db.pragma_update(None, name, expected)?;
        if db.pragma_query_value(None, name, |row| row.get::<_, i64>(0))? != expected {
            return Err(Error::Unavailable);
        }
    }
    if db.pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))? != "delete" {
        return Err(Error::Incompatible);
    }
    migrate(&mut db, fresh)?;
    Ok(db)
}

pub(super) fn migrate(db: &mut Connection, fresh: bool) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if fresh {
        tx.pragma_update(None, "application_id", APPLICATION)?;
        tx.execute_batch(PROFILES)?;
        tx.pragma_update(None, "user_version", 1)?;
    } else if let Some(path) = tx.path().filter(|p| !p.is_empty()) {
        // BEGIN IMMEDIATE has recovered any hot journal and excludes competing writes.
        let pages = tx.pragma_query_value(None, "page_count", |r| r.get::<_, i64>(0))?;
        let pages = u64::try_from(pages).map_err(|_| Error::Corrupt)?;
        if fs::metadata(path).map_err(|_| Error::Unavailable)?.len() != pages * PAGE_SIZE as u64 {
            return Err(Error::Corrupt);
        }
    }
    if tx.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))? == 1 {
        check_schema(&tx, 1)?;
        tx.execute_batch(PREFERENCES)?;
        tx.pragma_update(None, "user_version", 2)?;
    }
    if tx.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))? == 2 {
        check_schema(&tx, 2)?;
        tx.execute_batch(CREDENTIALS)?;
        tx.pragma_update(None, "user_version", 3)?;
    }
    if tx.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))? == 3 {
        check_schema(&tx, 3)?;
        tx.execute_batch(HISTORY_POLICY)?;
        tx.execute_batch(HISTORY)?;
        tx.execute_batch(TICKET)?;
        tx.pragma_update(None, "user_version", 4)?;
    }
    if tx.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))? == 4 {
        check_schema(&tx, 4)?;
        tx.execute_batch(MYSQL_PROFILES)?;
        tx.pragma_update(None, "user_version", 5)?;
    }
    verify(&tx)?;
    super::history::on_open(&tx)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn verify(db: &Connection) -> Result<()> {
    check_schema(db, 5)?;
    validate_rows(db)?;
    super::history::verify(db)
}

fn check_schema(db: &Connection, version: i32) -> Result<()> {
    if db.pragma_query_value(None, "application_id", |r| r.get::<_, i32>(0))? != APPLICATION
        || db.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))? != version
        || db.pragma_query_value(None, "page_size", |r| r.get::<_, i64>(0))? != PAGE_SIZE
        || db.pragma_query_value(None, "encoding", |r| r.get::<_, String>(0))? != "UTF-8"
    {
        return Err(Error::Incompatible);
    }
    if db.pragma_query_value(None, "page_count", |r| r.get::<_, i64>(0))? > PAGES {
        return Err(Error::Limit);
    }
    // Reject extra objects (even triggers, indexes and views) before reading user rows.
    if db.query_row("SELECT count(*) FROM sqlite_schema", [], |r| {
        r.get::<_, i32>(0)
    })? != if version >= 4 { version + 3 } else { version }
    {
        return Err(Error::Incompatible);
    }
    let mut table = db.prepare(
        "SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1 AND tbl_name=?1 AND sql=?2",
    )?;
    if !table.exists(["profiles", PROFILES])?
        || (version >= 2 && !table.exists(["preferences", PREFERENCES])?)
        || (version >= 3 && !table.exists(["credentials", CREDENTIALS])?)
        || (version >= 5 && !table.exists(["mysql_profiles", MYSQL_PROFILES])?)
        || (version >= 4 && (!table.exists(["history_policy", HISTORY_POLICY])?
            || !table.exists(["history", HISTORY])?
            || !table.exists(["sqlite_sequence", "CREATE TABLE sqlite_sequence(name,seq)"])?
            || !db.prepare("SELECT 1 FROM sqlite_schema WHERE type='index' AND name='history_ticket' AND tbl_name='history' AND sql=?1")?.exists([TICKET])?))
    {
        return Err(Error::Incompatible);
    }
    if db.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))? != "ok"
        || db.prepare("PRAGMA foreign_key_check")?.exists([])?
    {
        return Err(Error::Corrupt);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_bootstrap_can_publish_and_existing_data_is_never_replaced() {
        let dir = std::env::temp_dir().join(format!("ox52-init-{}", Uuid::new_v4()));
        super::super::path::private_dir(&dir).unwrap();
        let file = dir.join("state.sqlite3");
        let attempt = || {
            let _lease = super::super::path::lease(&file)?;
            publish(&file)
        };
        let (first, second) = std::thread::scope(|scope| {
            let first = scope.spawn(attempt);
            let second = attempt();
            (first.join().unwrap(), second)
        });
        assert_ne!(first.is_ok(), second.is_ok());
        drop(open(&file).unwrap());
        let mut bytes = fs::read(&file).unwrap();
        for append in [1, PAGE_SIZE as usize - 1] {
            bytes.resize(bytes.len() + append, 0);
            fs::write(&file, &bytes).unwrap();
            assert!(matches!(open(&file), Err(Error::Corrupt)));
            assert!(publish(&file).is_err());
            assert_eq!(fs::read(&file).unwrap(), bytes);
        }
        fs::remove_file(file.with_extension("sqlite3.lock")).unwrap();
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn interrupted_bootstrap_only_reclaims_the_recorded_pair() {
        let dir = std::env::temp_dir().join(format!("ox52-init-{}", Uuid::new_v4()));
        super::super::path::private_dir(&dir).unwrap();
        let file = dir.join("state.sqlite3");
        let foreign = dir.join(format!("{}.new", Uuid::new_v4()));
        fs::write(&foreign, b"unrelated").unwrap();
        for partial in [b"".as_slice(), b"OXDX-NEW", b"OXDX-NEW123"] {
            let _owner = super::super::path::lease(&file).unwrap();
            let stage = file.with_extension("bootstrap.tmp");
            fs::write(&stage, partial).unwrap();
            cleanup_bootstrap(&file).unwrap();
            assert!(!stage.exists());
        }
        for _ in 0..3 {
            let _owner = super::super::path::lease(&file).unwrap();
            cleanup_bootstrap(&file).unwrap();
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
            let temp = begin_bootstrap(&file).unwrap();
            fs::write(&temp, b"partial").unwrap();
            fs::write(temp.with_extension("new-journal"), b"partial").unwrap();
            assert!(matches!(super::super::path::lease(&file), Err(Error::Busy)));
            assert!(temp.exists());
        }
        {
            let _owner = super::super::path::lease(&file).unwrap();
            let db = open(&file).unwrap();
            assert_eq!(
                db.query_row("SELECT sqlite_version()", [], |r| r.get::<_, String>(0))
                    .unwrap(),
                "3.55.0"
            );
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
            let marker = file.with_extension("bootstrap");
            fs::write(&marker, b"unknown").unwrap();
            assert!(matches!(cleanup_bootstrap(&file), Err(Error::Unavailable)));
            assert_eq!(fs::read(&marker).unwrap(), b"unknown");
            fs::remove_file(marker).unwrap();
        }
        assert_eq!(fs::read(&foreign).unwrap(), b"unrelated");
        fs::remove_file(foreign).unwrap();
        fs::remove_file(file.with_extension("sqlite3.lock")).unwrap();
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    fn version_one() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.pragma_update(None, "page_size", PAGE_SIZE).unwrap();
        db.pragma_update(None, "application_id", APPLICATION)
            .unwrap();
        db.execute_batch(PROFILES).unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        db
    }

    #[test]
    fn failed_upgrade_rolls_back_then_migrates_once() {
        let mut db = version_one();
        db.execute_batch("PRAGMA max_page_count=2").unwrap();
        assert!(migrate(&mut db, false).is_err());
        check_schema(&db, 1).unwrap();
        db.execute_batch("PRAGMA max_page_count=8192").unwrap();
        migrate(&mut db, false).unwrap();
        migrate(&mut db, false).unwrap();
        verify(&db).unwrap();
    }

    #[test]
    fn version_two_upgrade_preserves_profile_and_preferences_without_consent() {
        let mut db = version_one();
        db.execute_batch(PREFERENCES).unwrap();
        db.pragma_update(None, "user_version", 2).unwrap();
        let id = Uuid::new_v4();
        db.execute(
            "INSERT INTO profiles VALUES(?1,4,'test','localhost',5432,'db','user',0,0,NULL)",
            [id.as_bytes()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO preferences VALUES(1,7,240,180,?1)",
            [id.as_bytes()],
        )
        .unwrap();
        db.execute_batch("PRAGMA max_page_count=3").unwrap();
        assert!(migrate(&mut db, false).is_err());
        check_schema(&db, 2).unwrap();
        db.execute_batch("PRAGMA max_page_count=8192").unwrap();
        migrate(&mut db, false).unwrap();
        assert!(db.prepare("SELECT 1 FROM preferences p JOIN profiles r ON p.last_profile=r.id WHERE r.id=?1 AND r.revision=4 AND p.revision=7").unwrap().exists([id.as_bytes()]).unwrap());
        assert!(
            !db.prepare("SELECT 1 FROM credentials")
                .unwrap()
                .exists([])
                .unwrap()
        );
        db.execute(
            "INSERT INTO credentials VALUES(?1,zeroblob(16),NULL,0)",
            [id.as_bytes()],
        )
        .unwrap();
        assert!(matches!(verify(&db), Err(Error::Corrupt)));
    }

    #[test]
    fn version_three_upgrade_preserves_vault_link_and_rolls_back_partial_history_schema() {
        let mut db = version_one();
        db.execute_batch(PREFERENCES).unwrap();
        db.execute_batch(CREDENTIALS).unwrap();
        db.pragma_update(None, "user_version", 3).unwrap();
        let id = Uuid::new_v4();
        let active = Uuid::new_v4();
        db.execute(
            "INSERT INTO profiles VALUES(?1,2,'test','localhost',5432,'db','user',0,0,NULL)",
            [id.as_bytes()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO credentials VALUES(?1,?2,NULL,0)",
            [id.as_bytes(), active.as_bytes()],
        )
        .unwrap();
        db.execute_batch("PRAGMA max_page_count=5").unwrap();
        assert!(migrate(&mut db, false).is_err());
        check_schema(&db, 3).unwrap();
        db.execute_batch("PRAGMA max_page_count=8192").unwrap();
        migrate(&mut db, false).unwrap();
        assert!(
            db.prepare("SELECT 1 FROM credentials WHERE profile=?1 AND active=?2")
                .unwrap()
                .exists([id.as_bytes(), active.as_bytes()])
                .unwrap()
        );
        assert!(
            !db.prepare("SELECT 1 FROM history_policy")
                .unwrap()
                .exists([])
                .unwrap()
        );
        db.execute_batch("DROP INDEX history_ticket").unwrap();
        assert!(matches!(verify(&db), Err(Error::Incompatible)));
    }

    #[test]
    fn invalid_legacy_uuid_rolls_back_ddl_and_version() {
        let mut db = version_one();
        // Structurally valid SQLite row, but a nil UUID is never an Oxidex profile.
        db.execute_batch(
            "INSERT INTO profiles VALUES(zeroblob(16),1,'test','localhost',5432,'db','user',0,0,NULL)",
        ).unwrap();
        assert!(migrate(&mut db, false).is_err());
        check_schema(&db, 1).unwrap();
        assert!(
            db.prepare("SELECT 1 FROM profiles")
                .unwrap()
                .exists([])
                .unwrap()
        );
    }

    #[test]
    fn rejects_foreign_future_and_modified_schemas_without_migration() {
        for sql in [
            "PRAGMA application_id=0",
            "PRAGMA user_version=6",
            "CREATE TRIGGER extra BEFORE DELETE ON profiles BEGIN SELECT 1; END",
            "ALTER TABLE profiles ADD COLUMN extra TEXT",
        ] {
            let mut db = version_one();
            db.execute_batch(sql).unwrap();
            assert!(matches!(migrate(&mut db, false), Err(Error::Incompatible)));
            assert!(
                !db.prepare("SELECT 1 FROM sqlite_schema WHERE name='preferences'")
                    .unwrap()
                    .exists([])
                    .unwrap()
            );
        }
    }

    #[test]
    fn orphan_reference_fails_revalidation() {
        let mut db = version_one();
        migrate(&mut db, false).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF; INSERT INTO preferences VALUES(1,1,240,180,zeroblob(16)); PRAGMA foreign_keys=ON").unwrap();
        assert!(matches!(verify(&db), Err(Error::Corrupt)));
    }
}
