use super::{Error, Record, Response, Result, db, records};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use uuid::Uuid;
use zeroize::Zeroizing;

pub enum Action {
    Status,
    Use,
    Save(Zeroizing<String>),
    Forget,
    Delete,
    Retry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Empty,
    Saved,
    Pending,
    Deleting,
}

pub(super) trait Vault {
    fn read(&self, record: &Record, generation: Uuid) -> Result<Option<Zeroizing<String>>>;
    fn write(&self, record: &Record, generation: Uuid, password: &str) -> Result<()>;
    fn remove(&self, record: &Record, generation: Uuid) -> Result<()>;
}

// Interrupted saves and retired generations have the same recovery rule: cleanup only.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Link {
    active: Option<Uuid>,
    cleanup: Option<Uuid>,
    deleting: bool,
}

impl Link {
    fn row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            active: row.get::<_, Option<[u8; 16]>>(0)?.map(Uuid::from_bytes),
            cleanup: row.get::<_, Option<[u8; 16]>>(1)?.map(Uuid::from_bytes),
            deleting: row.get(2)?,
        })
    }

    fn status(self) -> Status {
        if self.deleting {
            Status::Deleting
        } else if self.cleanup.is_some() {
            Status::Pending
        } else if self.active.is_some() {
            Status::Saved
        } else {
            Status::Empty
        }
    }
}

pub(super) fn validate_links(conn: &Connection) -> Result<()> {
    let mut stmt = conn.prepare("SELECT active,cleanup,deleting FROM credentials")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let link = Link::row(row)?;
        if !link
            .active
            .into_iter()
            .chain(link.cleanup)
            .all(records::valid_id)
        {
            return Err(Error::Corrupt);
        }
    }
    Ok(())
}

fn begin<'a>(conn: &'a mut Connection, record: &Record) -> Result<(Transaction<'a>, Link)> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    db::verify(&tx)?;
    if !records::profiles(&tx)?.contains(record) {
        return Err(Error::Conflict);
    }
    let link = tx
        .query_row(
            "SELECT active,cleanup,deleting FROM credentials WHERE profile=?1",
            [record.id.as_bytes()],
            Link::row,
        )
        .optional()?
        .unwrap_or_default();
    Ok((tx, link))
}

fn persist(tx: Transaction<'_>, record: &mut Record, link: Link) -> Result<()> {
    let id = record.id.as_bytes();
    let next = record.revision.checked_add(1).ok_or(Error::Limit)?;
    records::changed(tx.execute(
        "UPDATE profiles SET revision=?1 WHERE id=?2 AND revision=?3",
        params![next, id, record.revision],
    )?)?;
    if link.status() == Status::Empty {
        records::changed(tx.execute("DELETE FROM credentials WHERE profile=?1", [id])?)?;
    } else {
        tx.execute(
            "INSERT INTO credentials(profile,active,cleanup,deleting) VALUES(?1,?2,?3,?4)
            ON CONFLICT(profile) DO UPDATE SET active=?2,cleanup=?3,deleting=?4",
            params![
                id,
                link.active.map(|v| *v.as_bytes()),
                link.cleanup.map(|v| *v.as_bytes()),
                link.deleting
            ],
        )?;
    }
    tx.commit().map_err(|_| Error::Unconfirmed)?;
    record.revision = next;
    Ok(())
}

fn resume<'a>(
    conn: &'a mut Connection,
    record: &Record,
    expected: Link,
) -> Result<Transaction<'a>> {
    let (tx, current) = begin(conn, record)?;
    if current != expected {
        return Err(Error::Conflict);
    }
    Ok(tx)
}

pub(super) fn execute(
    conn: &mut Connection,
    mut record: Record,
    action: Action,
    vault: &impl Vault,
) -> Result<Response> {
    let (tx, mut link) = begin(conn, &record)?;
    let tx = match action {
        Action::Status => return Ok(Response::Status(link.status())),
        Action::Use if link.cleanup.is_none() => {
            let generation = link.active.ok_or(Error::Conflict)?;
            return Ok(Response::Secret(
                vault.read(&record, generation)?.ok_or(Error::Vault)?,
            ));
        }
        Action::Save(password) if link.cleanup.is_none() => {
            if let Some(active) = link.active {
                vault.read(&record, active)?.ok_or(Error::Vault)?;
            }
            let steps = if link.active.is_some() { 3 } else { 2 };
            record.revision.checked_add(steps).ok_or(Error::Limit)?;
            let generation = Uuid::new_v4();
            if Some(generation) == link.active || vault.read(&record, generation)?.is_some() {
                return Err(Error::Conflict);
            }
            link.cleanup = Some(generation);
            persist(tx, &mut record, link)?;
            let tx = resume(conn, &record, link)?;
            match vault.write(&record, generation, &password) {
                Err(Error::Conflict) => {
                    // The target was occupied. It must never become ours to delete.
                    link.cleanup = None;
                    persist(tx, &mut record, link)?;
                    return Err(Error::Conflict);
                }
                result => result?,
            }
            if vault.read(&record, generation)?.as_ref() != Some(&password) {
                return Err(Error::Mismatch);
            }
            drop(password);
            std::mem::swap(&mut link.active, &mut link.cleanup);
            persist(tx, &mut record, link)?;
            if link.cleanup.is_none() {
                return Ok(Response::Profile(record));
            }
            resume(conn, &record, link)?
        }
        Action::Delete if link.status() == Status::Empty => {
            let result = records::delete(&tx, record.id, record.revision)?;
            tx.commit().map_err(|_| Error::Unconfirmed)?;
            return Ok(result);
        }
        Action::Forget | Action::Delete if link.status() == Status::Saved => {
            link.deleting = matches!(action, Action::Delete);
            if link.deleting {
                records::check_unlink(&tx, record.id)?;
            } else {
                record.revision.checked_add(2).ok_or(Error::Limit)?;
            }
            link.cleanup = link.active.take();
            persist(tx, &mut record, link)?;
            resume(conn, &record, link)?
        }
        Action::Retry if link.cleanup.is_some() => tx,
        _ => return Err(Error::Conflict),
    };
    if link.deleting {
        // A retry can follow a preference edit made after deletion was requested.
        records::check_unlink(&tx, record.id)?;
    }
    vault.remove(&record, link.cleanup.take().ok_or(Error::Conflict)?)?;
    if link.deleting {
        records::changed(tx.execute(
            "DELETE FROM credentials WHERE profile=?1",
            [record.id.as_bytes()],
        )?)?;
        let result = records::delete(&tx, record.id, record.revision)?;
        tx.commit().map_err(|_| Error::Unconfirmed)?;
        return Ok(result);
    }
    persist(tx, &mut record, link)?;
    Ok(Response::Profile(record))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::storage::{Profile, Request};
    use std::{
        cell::{Cell, RefCell},
        collections::HashMap,
    };

    #[derive(Default)]
    struct Fake {
        entries: RefCell<HashMap<Uuid, (Profile, Zeroizing<String>)>>,
        fail: Cell<&'static str>,
    }

    impl Vault for Fake {
        fn read(&self, r: &Record, g: Uuid) -> Result<Option<Zeroizing<String>>> {
            match self.entries.borrow().get(&g) {
                None => Ok(None),
                Some((p, _)) if p != &r.profile => Err(Error::Mismatch),
                Some(_) if self.fail.get() == "verify" => {
                    Ok(Some(Zeroizing::new("different".into())))
                }
                Some((_, s)) => Ok(Some(s.clone())),
            }
        }

        fn write(&self, r: &Record, g: Uuid, s: &str) -> Result<()> {
            match self.fail.get() {
                "before" => return Err(Error::Vault),
                "collision" => return Err(Error::Conflict),
                _ => {}
            }
            assert!(
                self.entries
                    .borrow_mut()
                    .insert(g, (r.profile.clone(), Zeroizing::new(s.into())))
                    .is_none()
            );
            if self.fail.get() == "after" {
                return Err(Error::Vault);
            }
            Ok(())
        }

        fn remove(&self, r: &Record, g: Uuid) -> Result<()> {
            self.read(r, g)?;
            if self.fail.get() == "remove" {
                return Err(Error::Vault);
            }
            self.entries.borrow_mut().remove(&g);
            if self.fail.get() == "removed" {
                return Err(Error::Vault);
            }
            Ok(())
        }
    }

    fn profile(response: Response) -> Record {
        let Response::Profile(r) = response else {
            panic!()
        };
        r
    }

    fn setup() -> (Connection, Record, Fake) {
        let mut c = Connection::open_in_memory().unwrap();
        c.pragma_update(None, "foreign_keys", 1).unwrap();
        db::migrate(&mut c, true).unwrap();
        let r = create(&mut c);
        (c, r, Fake::default())
    }

    fn create(c: &mut Connection) -> Record {
        profile(
            records::execute(
                c,
                Request::Create(Profile {
                    mysql: false,
                    label: "test".into(),
                    host: "localhost".into(),
                    port: 5432,
                    database: "db".into(),
                    username: "user".into(),
                    read_only: true,
                    production: false,
                    ca_sha256: None,
                }),
            )
            .unwrap(),
        )
    }

    fn save(s: &str) -> Action {
        Action::Save(Zeroizing::new(s.into()))
    }

    #[test]
    fn failed_save_never_activates_or_overwrites() {
        use crate::desktop::storage::path;
        let dir = std::env::temp_dir().join(format!("ox53-{}", Uuid::new_v4()));
        path::private_dir(&dir).unwrap();
        let file = dir.join("state.sqlite3");
        let lease = path::lease(&file).unwrap();
        let marker = "fake-vault-only-marker";
        for fault in ["before", "after", "verify", "collision"] {
            let mut c = db::open(&file).unwrap();
            let r = create(&mut c);
            let v = Fake::default();
            v.fail.set(fault);
            assert!(execute(&mut c, r.clone(), save(marker), &v).is_err());
            c.close().unwrap();
            assert!(
                !std::fs::read(&file)
                    .unwrap()
                    .windows(marker.len())
                    .any(|w| w == marker.as_bytes())
            );
            let mut c = db::open(&file).unwrap();
            let current = profile(records::execute(&mut c, Request::Get(r.id)).unwrap());
            assert!(matches!(
                execute(&mut c, current.clone(), Action::Use, &v),
                Err(Error::Conflict)
            ));
            v.fail.set("");
            let recovered = if fault == "collision" {
                current
            } else {
                profile(execute(&mut c, current, Action::Retry, &v).unwrap())
            };
            assert!(matches!(
                execute(&mut c, recovered, Action::Status, &v),
                Ok(Response::Status(Status::Empty))
            ));
            assert!(v.entries.borrow().is_empty());
        }
        drop(lease);
        std::fs::remove_file(file.with_extension("sqlite3.lock")).unwrap();
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn rotation_requires_a_present_matching_active_credential_and_current_snapshot() {
        for expected in [Error::Vault, Error::Mismatch] {
            let (mut c, stale, v) = setup();
            let saved = profile(execute(&mut c, stale.clone(), save("first"), &v).unwrap());
            for action in [save("second"), Action::Forget] {
                assert!(matches!(
                    execute(&mut c, stale.clone(), action, &v),
                    Err(Error::Conflict)
                ));
            }
            if expected == Error::Vault {
                v.entries.borrow_mut().clear();
            } else {
                v.entries.borrow_mut().values_mut().next().unwrap().0.port += 1;
            }
            let before = v.entries.borrow().clone();
            for action in [Action::Use, save("second")] {
                assert!(
                    matches!(execute(&mut c, saved.clone(), action, &v), Err(e) if e == expected)
                );
            }
            assert!(matches!(
                execute(&mut c, saved, Action::Status, &v),
                Ok(Response::Status(Status::Saved))
            ));
            assert!(*v.entries.borrow() == before);
        }
    }

    #[test]
    fn rotation_preserves_only_committed_generation() {
        for (fault, expected) in [
            ("after", "first"),
            ("remove", "second"),
            ("removed", "second"),
        ] {
            let (mut c, r, v) = setup();
            let saved = profile(execute(&mut c, r.clone(), save("first"), &v).unwrap());
            assert!(matches!(
                execute(&mut c, r.clone(), Action::Use, &v),
                Err(Error::Conflict)
            ));
            v.fail.set(fault);
            assert!(matches!(
                execute(&mut c, saved, save("second"), &v),
                Err(Error::Vault)
            ));
            let current = profile(records::execute(&mut c, Request::Get(r.id)).unwrap());
            assert!(matches!(
                execute(&mut c, current.clone(), Action::Status, &v),
                Ok(Response::Status(Status::Pending))
            ));
            assert!(matches!(
                execute(&mut c, current.clone(), Action::Use, &v),
                Err(Error::Conflict)
            ));
            v.fail.set("");
            let recovered = profile(execute(&mut c, current, Action::Retry, &v).unwrap());
            assert_eq!(v.entries.borrow().len(), 1);
            assert!(
                matches!(execute(&mut c,recovered,Action::Use,&v),Ok(Response::Secret(s)) if *s==expected)
            );
        }
    }

    #[test]
    fn snapshot_and_binding_guard_read_update_and_cleanup() {
        let (mut c, r, v) = setup();
        let saved = profile(execute(&mut c, r, save("first"), &v).unwrap());
        let mut changed = saved.clone();
        changed.profile.port += 1;
        assert!(matches!(
            execute(&mut c, changed.clone(), Action::Use, &v),
            Err(Error::Conflict)
        ));
        assert!(matches!(
            records::execute(&mut c, Request::Update(changed.clone())),
            Err(Error::Conflict)
        ));
        assert!(matches!(
            records::execute(&mut c, Request::Delete(saved.id, saved.revision)),
            Err(Error::Conflict)
        ));
        c.execute("UPDATE profiles SET port=port+1", []).unwrap();
        assert!(matches!(
            execute(&mut c, changed.clone(), Action::Use, &v),
            Err(Error::Mismatch)
        ));
        assert!(matches!(
            execute(&mut c, changed, Action::Forget, &v),
            Err(Error::Mismatch)
        ));
        assert_eq!(v.entries.borrow().len(), 1);
        c.execute("UPDATE profiles SET port=port-1", []).unwrap();
        let current = profile(records::execute(&mut c, Request::Get(saved.id)).unwrap());
        let recovered = profile(execute(&mut c, current, Action::Retry, &v).unwrap());
        assert!(v.entries.borrow().is_empty());
        records::execute(&mut c, Request::Update(recovered)).unwrap();
    }

    #[test]
    fn preference_overflow_preserves_active_credential_and_snapshot() {
        let (mut c, r, v) = setup();
        let saved = profile(execute(&mut c, r, save("first"), &v).unwrap());
        c.execute(
            "INSERT INTO preferences VALUES(1,?1,240,180,?2)",
            params![i64::MAX, saved.id.as_bytes()],
        )
        .unwrap();
        assert!(matches!(
            execute(&mut c, saved.clone(), Action::Delete, &v),
            Err(Error::Limit)
        ));
        assert!(matches!(
            execute(&mut c, saved.clone(), Action::Status, &v),
            Ok(Response::Status(Status::Saved))
        ));
        assert!(
            matches!(records::execute(&mut c,Request::Preferences),Ok(Response::Preferences(Some((i64::MAX,p)))) if p.last_profile==Some(saved.id))
        );
        assert!(
            matches!(execute(&mut c, saved, Action::Use, &v),Ok(Response::Secret(s)) if *s=="first")
        );
    }

    #[test]
    fn deletion_survives_interruption_and_confirms_absence() {
        for fault in ["remove", "removed"] {
            let (mut c, r, v) = setup();
            let saved = profile(execute(&mut c, r.clone(), save("first"), &v).unwrap());
            v.fail.set(fault);
            assert!(matches!(
                execute(&mut c, saved, Action::Delete, &v),
                Err(Error::Vault)
            ));
            let current = profile(records::execute(&mut c, Request::Get(r.id)).unwrap());
            assert!(matches!(
                execute(&mut c, current.clone(), Action::Status, &v),
                Ok(Response::Status(Status::Deleting))
            ));
            assert!(matches!(
                execute(&mut c, current.clone(), Action::Use, &v),
                Err(Error::Conflict)
            ));
            v.fail.set("");
            assert!(matches!(
                execute(&mut c, current, Action::Retry, &v),
                Ok(Response::Deleted)
            ));
            assert!(v.entries.borrow().is_empty());
            assert!(matches!(
                records::execute(&mut c, Request::Get(r.id)),
                Err(Error::Conflict)
            ));
        }
    }
}
