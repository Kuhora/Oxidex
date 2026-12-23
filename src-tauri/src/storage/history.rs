//! SQL is always a bound value. The worker never receives the execution's parameters or results.
use super::{
    Error, Result,
    records::{changed, valid_id},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

#[derive(Clone, Copy, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Statement = 0,
    Script = 1,
}

#[derive(Clone, Copy, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Unknown = 0,
    Succeeded = 1,
    Failed = 2,
    Cancelled = 3,
    Partial = 4,
}

pub enum Action {
    Policy,
    Configure {
        enabled: bool,
        days: u8,
    },
    List {
        search: String,
        before: Option<i64>,
    },
    Read(i64),
    Delete(i64),
    Clear,
    ClearAll,
    Prune,
    Insert {
        generation: i64,
        alive: Arc<AtomicBool>,
        sql: String,
        mode: Mode,
        key: Uuid,
    },
    UpdateOutcome {
        key: Uuid,
        outcome: Outcome,
        alive: Arc<AtomicBool>,
    },
}

impl Action {
    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Configure { days, .. } => (1..=30).contains(days),
            Self::List { search, before } => {
                search.len() <= 256 && !search.contains('\0') && before.is_none_or(|n| n > 0)
            }
            Self::Read(id) | Self::Delete(id) => *id > 0,
            Self::Insert {
                generation,
                alive,
                sql,
                key,
                ..
            } => {
                *generation > 0
                    && valid_id(*key)
                    && alive.load(Ordering::Acquire)
                    && (1..=4096).contains(&sql.len())
                    && !sql.contains('\0')
            }
            Self::UpdateOutcome { key, alive, .. } => {
                valid_id(*key) && alive.load(Ordering::Acquire)
            }
            Self::Policy | Self::Clear | Self::ClearAll | Self::Prune => true,
        }
    }
}

#[derive(Clone, Copy, Serialize)]
pub struct Policy {
    pub enabled: bool,
    pub days: u8,
    #[serde(skip)]
    pub generation: i64,
}

#[derive(Serialize)]
pub struct Item {
    pub id: i64,
    pub timestamp: i64,
    pub sql: String,
    pub mode: Mode,
    pub outcome: Outcome,
}

pub enum Reply {
    Policy(Policy),
    Page(Vec<Item>, bool),
    Entry(Item),
    Done,
}

pub(super) fn verify(db: &Connection) -> Result<()> {
    if db.prepare("SELECT 1 FROM history GROUP BY profile HAVING count(*)>1000")?.exists([])?
        || db.prepare("SELECT count(*) FROM history HAVING count(*)>5000 OR sum(octet_length(source))>8388608")?.exists([])?
        || db.prepare("SELECT 1 FROM history h JOIN history_policy p ON p.profile=h.profile WHERE h.generation>p.generation")?.exists([])?
        || db.prepare("SELECT count(*) FROM sqlite_sequence HAVING count(*)>1 OR count(*) FILTER (WHERE name IS NOT 'history' OR typeof(seq)<>'integer' OR seq NOT BETWEEN 1 AND 9007199254740991)>0 OR coalesce(max(seq),0)<coalesce((SELECT max(id) FROM history),0)")?.exists([])? {
            return Err(Error::Corrupt);
        }
    Ok(())
}

fn prune(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM history WHERE created<=unixepoch()-86400*(SELECT days FROM history_policy WHERE profile=history.profile)",[])?;
    Ok(())
}

pub(super) fn on_open(db: &Connection) -> Result<()> {
    // A reopened database, including a restored backup, cannot grant write consent.
    db.execute(
        "UPDATE history_policy SET enabled=0,generation=generation+1 WHERE enabled=1",
        [],
    )?;
    prune(db)
}

fn policy(db: &Connection, id: Uuid) -> Result<Policy> {
    db.query_row(
        "SELECT coalesce(p.enabled,0),coalesce(p.days,30),coalesce(p.generation,0)
        FROM profiles r LEFT JOIN history_policy p ON r.id=p.profile WHERE r.id=?1",
        [id.as_bytes()],
        |row| {
            Ok(Policy {
                enabled: row.get(0)?,
                days: row.get(1)?,
                generation: row.get(2)?,
            })
        },
    )
    .optional()?
    .ok_or(Error::Conflict)
}

fn evict(db: &Connection, id: Uuid) -> Result<()> {
    db.execute("DELETE FROM history WHERE id IN
        (SELECT id FROM history WHERE profile=?1 ORDER BY created DESC,id DESC LIMIT -1 OFFSET 1000)",[id.as_bytes()])?;
    // Keep the newest prefix satisfying both global bounds, including ties in UTC seconds.
    db.execute(
        "DELETE FROM history WHERE id IN (
        SELECT id FROM (SELECT id,row_number() OVER w AS n,sum(octet_length(source)) OVER w AS bytes
            FROM history WINDOW w AS (ORDER BY created DESC,id DESC))
        WHERE n>5000 OR bytes>8388608)",
        [],
    )?;
    Ok(())
}

fn list(db: &Connection, id: Uuid, search: String, before: Option<i64>, days: u8) -> Result<Reply> {
    let mut stmt = db.prepare(
        "SELECT id,created,source,mode,outcome FROM history
        WHERE profile=?1 AND (?2 IS NULL OR id<?2) AND created>unixepoch()-86400*?3
        AND instr(lower(source),lower(?4))>0 ORDER BY id DESC LIMIT 8",
    )?;
    let mut rows = stmt.query(params![id.as_bytes(), before, days, search])?;
    let mut page = Vec::new();
    while page.len() < 7 {
        let Some(r) = rows.next()? else {
            return Ok(Reply::Page(page, false));
        };
        page.push(item(r)?);
    }
    Ok(Reply::Page(page, rows.next()?.is_some()))
}

fn item(row: &rusqlite::Row<'_>) -> Result<Item> {
    Ok(Item {
        id: row.get(0)?,
        timestamp: row.get(1)?,
        sql: row.get(2)?,
        mode: match row.get::<_, i64>(3)? {
            0 => Mode::Statement,
            1 => Mode::Script,
            _ => return Err(Error::Corrupt),
        },
        outcome: match row.get::<_, i64>(4)? {
            0 => Outcome::Unknown,
            1 => Outcome::Succeeded,
            2 => Outcome::Failed,
            3 => Outcome::Cancelled,
            4 => Outcome::Partial,
            _ => return Err(Error::Corrupt),
        },
    })
}

pub(super) fn execute(db: &Connection, id: Uuid, action: Action) -> Result<Reply> {
    if !action.valid() {
        return Err(Error::Invalid);
    }
    if matches!(action, Action::Prune) {
        prune(db)?;
        return Ok(Reply::Done);
    }
    let current = policy(db, id)?;
    let profile = id.as_bytes();
    match action {
        Action::Policy => return Ok(Reply::Policy(current)),
        Action::Read(entry) => {
            let mut stmt = db.prepare(
                "SELECT id,created,source,mode,outcome FROM history
                WHERE profile=?1 AND id=?2 AND created>unixepoch()-86400*?3",
            )?;
            let mut rows = stmt.query(params![profile, entry, current.days])?;
            return Ok(Reply::Entry(item(rows.next()?.ok_or(Error::Conflict)?)?));
        }
        Action::List { search, before } => return list(db, id, search, before, current.days),
        _ => prune(db)?,
    }
    match action {
        Action::Configure { enabled, days } => {
            let next = current.generation.checked_add(1).ok_or(Error::Limit)?;
            db.execute(
                "INSERT INTO history_policy VALUES(?1,?2,?3,?4)
                ON CONFLICT(profile) DO UPDATE SET generation=?2,enabled=?3,days=?4",
                params![profile, next, enabled, days],
            )?;
            if days < current.days {
                prune(db)?;
            }
        }
        Action::ClearAll => {
            db.execute("DELETE FROM history", [])?;
            db.execute("UPDATE history_policy SET generation=generation+1", [])?;
        }
        Action::Clear | Action::Delete(_) => {
            if let Action::Delete(row) = action {
                changed(db.execute(
                    "DELETE FROM history WHERE profile=?1 AND id=?2",
                    params![profile, row],
                )?)?;
                // Keep terminal updates for surviving entries while rejecting old inserts.
                db.execute(
                    "UPDATE history SET generation=?1 WHERE profile=?2 AND generation=?3",
                    params![
                        current.generation.checked_add(1).ok_or(Error::Limit)?,
                        profile,
                        current.generation
                    ],
                )?;
            } else {
                db.execute("DELETE FROM history WHERE profile=?1", [profile])?;
            }
            db.execute(
                "UPDATE history_policy SET generation=generation+1 WHERE profile=?1",
                [profile],
            )?;
        }
        Action::Insert {
            generation,
            alive,
            sql,
            mode,
            key,
        } => {
            if !current.enabled
                || current.generation != generation
                || !alive.load(Ordering::Acquire)
            {
                return Err(Error::Conflict);
            }
            db.execute(
                "INSERT INTO history(profile,generation,ticket,created,source,mode,outcome)
                VALUES(?1,?2,?3,unixepoch(),?4,?5,0)",
                params![profile, generation, key.as_bytes(), sql, mode as i64],
            )?;
            evict(db, id)?;
            if !alive.load(Ordering::Acquire) {
                return Err(Error::Conflict);
            }
            return Ok(Reply::Done);
        }
        Action::UpdateOutcome {
            key,
            outcome,
            alive,
        } => {
            if !current.enabled || !alive.load(Ordering::Acquire) {
                return Err(Error::Conflict);
            }
            db.execute("UPDATE history SET outcome=?1 WHERE profile=?2 AND ticket=?3 AND generation=?4 AND outcome=0",
                params![outcome as i64,profile,key.as_bytes(),current.generation])?;
            if !alive.load(Ordering::Acquire) {
                return Err(Error::Conflict);
            }
            return Ok(Reply::Done);
        }
        _ => unreachable!(),
    }
    Ok(Reply::Policy(policy(db, id)?))
}

#[cfg(test)]
mod tests {
    use super::super::{
        db,
        records::{self, Request, Response},
    };
    use super::*;

    fn setup() -> (Connection, Uuid, Uuid) {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        db::migrate(&mut db, true).unwrap();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        for profile in [a, b] {
            create(&db, profile)
        }
        (db, a, b)
    }

    fn create(db: &Connection, id: Uuid) {
        db.execute(
            "INSERT INTO profiles VALUES(?1,1,'test','localhost',5432,'db','user',0,0,NULL)",
            [id.as_bytes()],
        )
        .unwrap();
    }

    fn apply(db: &mut Connection, id: Uuid, action: Action) -> Result<Reply> {
        let request = Request::History(id, action);
        request.validate()?;
        let Response::History(reply) = records::execute(db, request)? else {
            panic!()
        };
        Ok(reply)
    }

    fn configure(db: &mut Connection, id: Uuid, enabled: bool, days: u8) -> i64 {
        let Reply::Policy(p) = apply(db, id, Action::Configure { enabled, days }).unwrap() else {
            panic!()
        };
        p.generation
    }

    fn insert(generation: i64, key: Uuid, sql: &str) -> Action {
        Action::Insert {
            generation,
            key,
            mode: Mode::Script,
            sql: sql.to_owned(),
            alive: Arc::new(AtomicBool::new(true)),
        }
    }

    fn list_page(db: &mut Connection, id: Uuid, search: &str, before: Option<i64>) -> Vec<Item> {
        let Reply::Page(rows, _) = apply(
            db,
            id,
            Action::List {
                search: search.to_owned(),
                before,
            },
        )
        .unwrap() else {
            panic!()
        };
        rows
    }

    #[test]
    fn exact_text_restart_isolation_and_cascade() {
        let (mut db, a, b) = setup();
        let sql = "-- São 東京\r\nselect $1, '☀', $body$;$$$body$;  ";
        let key = Uuid::new_v4();
        assert!(!policy(&db, a).unwrap().enabled);
        assert!(apply(&mut db, a, insert(1, key, sql)).is_err());
        let generation = configure(&mut db, a, true, 7);
        apply(&mut db, a, insert(generation, key, sql)).unwrap();
        let row = list_page(&mut db, a, "東京", None).pop().unwrap();
        assert_eq!(row.sql, sql);
        assert_eq!(row.outcome, Outcome::Unknown);
        assert_eq!(row.mode, Mode::Script);
        assert!(list_page(&mut db, b, "", None).is_empty());
        assert!(apply(&mut db, b, Action::Delete(row.id)).is_err());
        let update = |outcome| Action::UpdateOutcome {
            key,
            outcome,
            alive: Arc::new(AtomicBool::new(true)),
        };
        configure(&mut db, b, true, 7);
        apply(&mut db, b, update(Outcome::Failed)).unwrap();
        apply(&mut db, a, update(Outcome::Partial)).unwrap();
        apply(&mut db, a, update(Outcome::Succeeded)).unwrap();
        db::migrate(&mut db, false).unwrap();
        let p = policy(&db, a).unwrap();
        assert!(!p.enabled);
        assert_eq!(p.days, 7);
        assert!(p.generation > generation);
        assert_eq!(
            list_page(&mut db, a, "SELECT", None)[0].outcome,
            Outcome::Partial
        );
        records::execute(&mut db, Request::Delete(a, 1)).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM history", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn revoked_history_transaction_rolls_back_before_commit_admission() {
        let (mut db, profile, _) = setup();
        let generation = configure(&mut db, profile, true, 7);
        apply(
            &mut db,
            profile,
            insert(generation, Uuid::new_v4(), "SELECT 1"),
        )
        .unwrap();
        let calls = std::cell::Cell::new(0);
        let clear = || Request::History(profile, Action::Clear);
        assert!(matches!(
            records::execute_scoped(&mut db, clear(), || {
                calls.set(calls.get() + 1);
                calls.get() == 1
            }),
            Err(Error::Closed)
        ));
        assert_eq!(calls.get(), 2);
        let row = list_page(&mut db, profile, "", None)[0].id;
        assert_eq!(policy(&db, profile).unwrap().generation, generation);
        assert!(
            matches!(apply(&mut db, profile, Action::Read(row)), Ok(Reply::Entry(item)) if item.sql=="SELECT 1")
        );

        // After the final admission decision the transaction can finish despite revocation.
        let live = AtomicBool::new(true);
        calls.set(0);
        records::execute_scoped(&mut db, clear(), || {
            calls.set(calls.get() + 1);
            let admitted = live.load(Ordering::Acquire);
            if calls.get() == 2 {
                live.store(false, Ordering::Release);
            }
            admitted
        })
        .unwrap();
        assert!(!live.load(Ordering::Acquire));
        assert!(matches!(
            apply(&mut db, profile, Action::Read(row)),
            Err(Error::Conflict)
        ));
    }

    #[test]
    fn profile_display_changes_preserve_history_and_identity_changes_are_rejected() {
        let (mut db, profile, _) = setup();
        let generation = configure(&mut db, profile, true, 7);
        apply(
            &mut db,
            profile,
            insert(generation, Uuid::new_v4(), "SELECT 1"),
        )
        .unwrap();
        let Response::Profile(mut record) =
            records::execute(&mut db, Request::Get(profile)).unwrap()
        else {
            panic!()
        };
        record.profile.label = "Renamed".into();
        let Response::Profile(record) = records::execute(&mut db, Request::Update(record)).unwrap()
        else {
            panic!()
        };
        for field in 0..4 {
            let mut edited = record.clone();
            match field {
                0 => edited.profile.host = "another.example".into(),
                1 => edited.profile.port += 1,
                2 => edited.profile.database = "another".into(),
                _ => edited.profile.username = "another".into(),
            }
            assert!(matches!(
                records::execute(&mut db, Request::Update(edited)),
                Err(Error::Conflict)
            ));
        }
        assert_eq!(list_page(&mut db, profile, "", None)[0].sql, "SELECT 1");
    }

    #[test]
    fn deleting_one_entry_keeps_terminal_updates_for_survivors() {
        let (mut db, profile, _) = setup();
        let generation = configure(&mut db, profile, true, 1);
        apply(
            &mut db,
            profile,
            insert(generation, Uuid::new_v4(), "SELECT 1"),
        )
        .unwrap();
        let deleted = list_page(&mut db, profile, "", None)[0].id;
        let survivor = Uuid::new_v4();
        apply(&mut db, profile, insert(generation, survivor, "SELECT 2")).unwrap();
        apply(&mut db, profile, Action::Delete(deleted)).unwrap();
        apply(
            &mut db,
            profile,
            Action::UpdateOutcome {
                key: survivor,
                outcome: Outcome::Succeeded,
                alive: Arc::new(AtomicBool::new(true)),
            },
        )
        .unwrap();
        let page = list_page(&mut db, profile, "", None);
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].outcome, Outcome::Succeeded);
    }

    #[test]
    fn stale_writes_cannot_recreate_deleted_or_disabled_history() {
        let (mut db, a, b) = setup();
        let gen_b = configure(&mut db, b, true, 1);
        let sql = "select 1";
        apply(&mut db, b, insert(gen_b, Uuid::new_v4(), sql)).unwrap();
        for step in 0..4 {
            let generation = configure(&mut db, a, true, 1);
            let key = Uuid::new_v4();
            apply(&mut db, a, insert(generation, key, sql)).unwrap();
            let row = list_page(&mut db, a, "", None)[0].id;
            let action = match step {
                0 => Action::Delete(row),
                1 => Action::Clear,
                2 => Action::ClearAll,
                _ => Action::Configure {
                    enabled: false,
                    days: 1,
                },
            };
            apply(&mut db, a, action).unwrap();
            assert!(apply(&mut db, a, insert(generation, Uuid::new_v4(), sql)).is_err());
            let _ = apply(
                &mut db,
                a,
                Action::UpdateOutcome {
                    key,
                    alive: Arc::new(AtomicBool::new(true)),
                    outcome: Outcome::Cancelled,
                },
            );
            let rows = list_page(&mut db, a, "", None);
            if step == 3 {
                assert_eq!(rows[0].outcome, Outcome::Unknown)
            } else {
                assert!(rows.is_empty())
            }
            assert_eq!(list_page(&mut db, b, "", None).is_empty(), step >= 2);
        }
        assert!(apply(&mut db, b, insert(gen_b, Uuid::new_v4(), sql)).is_err());
        let action = insert(policy(&db, b).unwrap().generation, Uuid::new_v4(), sql);
        assert!(action.valid());
        if let Action::Insert { alive, .. } = &action {
            alive.store(false, Ordering::Release);
        }
        assert!(execute(&db, b, action).is_err());
    }

    fn seed(db: &Connection, profile: Uuid, n: i64, len: usize) {
        db.execute(
            "WITH RECURSIVE series(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM series WHERE i<?1)
            INSERT INTO history(profile,generation,ticket,created,source,mode,outcome)
            SELECT ?2,1,randomblob(16),unixepoch()-5,?3,0,0 FROM series",
            params![n, profile.as_bytes(), "x".repeat(len)],
        )
        .unwrap();
    }

    #[test]
    fn page_cursor_byte_limit_expiry_before_extension_and_transaction_rollback() {
        let (mut db, a, _) = setup();
        for days in [0, 31] {
            assert!(
                !Action::Configure {
                    enabled: true,
                    days
                }
                .valid()
            );
        }
        let generation = configure(&mut db, a, true, 1);
        seed(&db, a, 8, 1);
        let first = list_page(&mut db, a, "", None);
        assert_eq!(first.len(), 7);
        let key = Uuid::new_v4();
        apply(&mut db, a, insert(generation, key, &"é".repeat(2048))).unwrap();
        assert!(!insert(generation, key, &"é".repeat(2049)).valid());
        assert_eq!(list_page(&mut db, a, "", Some(first[6].id))[0].id, 1);
        db.execute(
            "UPDATE history SET created=unixepoch()-86400 WHERE id<>9",
            [],
        )
        .unwrap();
        assert_eq!(list_page(&mut db, a, "", None).len(), 1);
        // Reusing a ticket fails after pruning. Neither mutation may be published.
        assert!(apply(&mut db, a, insert(generation, key, "select 2")).is_err());
        assert_eq!(count(&db), 9);
        configure(&mut db, a, true, 30);
        assert_eq!(count(&db), 1);
        db.execute("UPDATE history SET created=0", []).unwrap();
        db::migrate(&mut db, false).unwrap();
        assert_eq!(count(&db), 0);
    }

    fn count(db: &Connection) -> i64 {
        db.query_row("SELECT count(*) FROM history", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn evicts_oldest_first_for_all_three_transactional_caps() {
        for (n, len, expected) in [(1, 1, 1000), (5, 1, 5000), (3, 4096, 2048)] {
            let (mut db, a, _) = setup();
            for i in 0..n {
                let id = if i == 0 {
                    a
                } else {
                    let id = Uuid::new_v4();
                    create(&db, id);
                    id
                };
                configure(&mut db, id, true, 30);
                seed(&db, id, if len == 4096 && i == 2 { 48 } else { 1000 }, len);
            }
            let dest = if n == 1 {
                a
            } else {
                let id = Uuid::new_v4();
                create(&db, id);
                configure(&mut db, id, true, 30);
                id
            };
            assert_eq!(count(&db), expected);
            apply(&mut db, dest, insert(1, Uuid::new_v4(), &"q".repeat(len))).unwrap();
            assert_eq!(count(&db), expected);
            assert_eq!(
                db.query_row("SELECT min(id) FROM history", [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                2
            );
            db::verify(&db).unwrap();
        }
    }
}
