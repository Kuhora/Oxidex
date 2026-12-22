use keyring_core::{Entry, Error};
use rusqlite::{Connection, ErrorCode};
use std::{collections::HashMap, fs, time::Duration};

fn main() {
    let nonce = Connection::open_in_memory()
        .unwrap()
        .query_row("SELECT hex(randomblob(16))", [], |r| r.get::<_, String>(0))
        .unwrap();
    if std::env::args().nth(1).as_deref() != Some("--vault-only") {
        let dir = std::env::temp_dir().join(format!("ox51-{nonce}"));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("probe.db");
        let mut db = Connection::open(&path).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=DELETE; PRAGMA secure_delete=ON;
        PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;
        BEGIN IMMEDIATE; CREATE TABLE p(id INTEGER PRIMARY KEY);
        CREATE TABLE h(id INTEGER PRIMARY KEY, p INTEGER REFERENCES p ON DELETE CASCADE, body BLOB);
        INSERT INTO p VALUES(1); PRAGMA user_version=1; COMMIT;",
        )
        .unwrap();
        {
            let tx = db.transaction().unwrap();
            assert!(
                tx.execute_batch(
                    "ALTER TABLE p ADD COLUMN bad TEXT; PRAGMA user_version=2;
            INSERT INTO p(id) VALUES(1);"
                )
                .is_err()
            );
        }
        let scalar = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(scalar("PRAGMA user_version"), 1);
        assert_eq!(scalar("SELECT count(*) FROM pragma_table_info('p')"), 1);
        let other = Connection::open(&path).unwrap();
        other.busy_timeout(Duration::ZERO).unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert_eq!(
            other
                .execute_batch("DELETE FROM p")
                .unwrap_err()
                .sqlite_error_code(),
            Some(ErrorCode::DatabaseBusy)
        );
        db.execute_batch("ROLLBACK").unwrap();
        drop(other);
        assert_eq!(scalar("PRAGMA page_size"), 4096);
        assert_eq!(scalar("PRAGMA max_page_count=8192"), 8192);
        assert_eq!(
            db.execute_batch("INSERT INTO h VALUES(1,1,zeroblob(33554432))")
                .unwrap_err()
                .sqlite_error_code(),
            Some(ErrorCode::DiskFull)
        );
        assert_eq!(scalar("SELECT count(*) FROM h"), 0);
        db.execute_batch("INSERT INTO h VALUES(1,1,x'01'),(2,1,x'02'); DELETE FROM h WHERE id=1;")
            .unwrap();
        assert_eq!(scalar("SELECT count(*) FROM h"), 1);
        db.execute_batch("DELETE FROM p").unwrap();
        assert_eq!(scalar("SELECT count(*) FROM h"), 0);
        drop(db);
        let reopened = Connection::open(&path).unwrap();
        assert_eq!(
            reopened
                .query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
        drop(reopened);
        fs::write(&path, [0x55; 4096]).unwrap();
        let bad = Connection::open(&path).unwrap();
        assert_eq!(
            bad.execute_batch("PRAGMA quick_check")
                .unwrap_err()
                .sqlite_error_code(),
            Some(ErrorCode::NotADatabase)
        );
        drop(bad);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
        println!(
            "SQLite {} rollback busy full delete cascade reopen invalid header cleanup OK",
            rusqlite::version()
        );
        return;
    }
    keyring_core::set_default_store(windows_native_keyring_store::Store::new().unwrap());
    let entry = |suffix: &str| {
        let target = format!("io.github.kuhora.oxidex/probe/{nonce}/{suffix}");
        Entry::new_with_modifiers(
            "ox51",
            suffix,
            &HashMap::from([("target", target.as_str()), ("persistence", "local")]),
        )
        .unwrap()
    };
    let absent = |e: &Entry| matches!(e.get_secret(), Err(Error::NoEntry));
    let a = entry("a");
    let b = entry("b");
    assert!(absent(&a) && absent(&b));
    let mut owned = Vec::new();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for (e, value) in [(&a, 1), (&b, 2)] {
            if let Err(err) = e.set_secret(&[value, 0, 255]) {
                panic!("write failed {:?}", std::mem::discriminant(&err));
            }
            owned.push(e);
            assert!(e.get_attributes().unwrap()["persistence"] == "Local");
        }
        assert!(entry("a").get_secret().unwrap() == [1, 0, 255]);
        assert!(b.get_secret().unwrap() == [2, 0, 255]);
        assert!(b.delete_credential().is_ok());
        owned.pop();
        assert!(absent(&b) && a.get_secret().unwrap() == [1, 0, 255]);
    }));
    for e in owned {
        if e.delete_credential().is_err() {
            eprintln!("cleanup failed");
        }
    }
    assert!(absent(&a) && absent(&b));
    println!("Both probe targets absent");
    result.unwrap();
    println!("Windows Local, isolation and deletion OK");
}
