use super::{
    Error, Result, db, history,
    protocol::{self, Action, Status},
};
use oxidex_core::PostgresConfig;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

#[derive(Clone, PartialEq, Eq)]
pub struct Profile {
    pub mysql: bool,
    pub label: Box<str>,
    pub host: Box<str>,
    pub port: u16,
    pub database: Box<str>,
    pub username: Box<str>,
    pub read_only: bool,
    pub production: bool,
    pub ca_sha256: Option<[u8; 32]>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Record {
    pub id: Uuid,
    pub revision: i64,
    pub profile: Profile,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Preferences {
    pub explorer_width: u16,
    pub results_height: u16,
    pub last_profile: Option<Uuid>,
}

pub enum Request {
    History(Uuid, history::Action),
    Credential(Record, Action),
    Create(Profile),
    List,
    Get(Uuid),
    Update(Record),
    Delete(Uuid, i64),
    Preferences,
    SavePreferences(Option<i64>, Preferences),
    ResetPreferences(i64),
}

pub enum Response {
    History(history::Reply),
    Status(Status),
    Secret(zeroize::Zeroizing<String>),
    Profile(Record),
    Profiles(Vec<(Uuid, Box<str>)>),
    Preferences(Option<(i64, Preferences)>),
    Deleted,
}

pub(super) fn valid_id(id: Uuid) -> bool {
    id.get_version_num() == 4 && id.get_variant() == uuid::Variant::RFC4122
}

impl Profile {
    pub(crate) fn same_history_identity(&self, other: &Self) -> bool {
        self.mysql == other.mysql
            && self.host == other.host
            && self.port == other.port
            && self.database == other.database
            && self.username == other.username
    }

    pub(crate) fn same_credential_binding(&self, other: &Self) -> bool {
        self.same_history_identity(other)
            && self.ca_sha256 == other.ca_sha256
            && self.read_only == other.read_only
            && self.production == other.production
    }

    pub(crate) fn valid(&self) -> bool {
        [
            (self.label.as_ref(), 128),
            (self.host.as_ref(), 255),
            (self.database.as_ref(), 63),
            (self.username.as_ref(), 63),
        ]
        .into_iter()
        .all(|(s, max)| s.len() <= max && !s.trim().is_empty() && !s.chars().any(char::is_control))
            && !self.username.contains([':', '@'])
            && ![&self.label, &self.database]
                .iter()
                .any(|v| v.contains("://"))
            && self.port != 0
            && PostgresConfig::new(&*self.host, &*self.database, &*self.username, None).is_ok()
    }
}

impl Preferences {
    fn valid(&self) -> bool {
        (120..=1024).contains(&self.explorer_width)
            && (80..=2048).contains(&self.results_height)
            && self.last_profile.is_none_or(valid_id)
    }
}

impl Request {
    pub(super) fn validate(&self) -> Result<()> {
        let valid = match self {
            Self::History(id, action) => valid_id(*id) && action.valid(),
            Self::Create(p) => p.valid(),
            Self::Credential(_, Action::Save(s))
                if s.is_empty() || s.len() > 1024 || s.contains('\0') =>
            {
                false
            }
            Self::Credential(r, _) | Self::Update(r) => {
                valid_id(r.id) && r.revision > 0 && r.profile.valid()
            }
            Self::Get(id) => valid_id(*id),
            Self::Delete(id, v) => valid_id(*id) && *v > 0,
            Self::SavePreferences(v, p) => v.is_none_or(|n| n > 0) && p.valid(),
            Self::ResetPreferences(v) => *v > 0,
            Self::List | Self::Preferences => true,
        };
        valid.then_some(()).ok_or(Error::Invalid)
    }
}

pub(super) fn profiles(conn: &Connection) -> Result<Vec<Record>> {
    let mut stmt=conn.prepare("SELECT id,revision,label,host,port,database_name,username,read_only,production,ca_sha256,EXISTS(SELECT 1 FROM mysql_profiles WHERE profile=profiles.id) FROM profiles ORDER BY id LIMIT 101")?;
    let mut records = Vec::new();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let record = Record {
            id: Uuid::from_bytes(row.get(0)?),
            revision: row.get(1)?,
            profile: Profile {
                mysql: row.get(10)?,
                label: row.get::<_, String>(2)?.into(),
                host: row.get::<_, String>(3)?.into(),
                port: row.get(4)?,
                database: row.get::<_, String>(5)?.into(),
                username: row.get::<_, String>(6)?.into(),
                read_only: row.get(7)?,
                production: row.get(8)?,
                ca_sha256: row.get(9)?,
            },
        };
        if records.len() >= 100
            || !valid_id(record.id)
            || record.revision <= 0
            || !record.profile.valid()
        {
            return Err(Error::Corrupt);
        }
        records.push(record);
    }
    Ok(records)
}

fn preferences(conn: &Connection) -> Result<Option<(i64, Preferences)>> {
    let result = conn.query_row(
        "SELECT revision,explorer_width,results_height,last_profile FROM preferences WHERE id=1",
        [],
        |row| Ok((row.get(0)?, Preferences {
            explorer_width: row.get(1)?,
            results_height: row.get(2)?,
            last_profile: row.get::<_, Option<[u8; 16]>>(3)?.map(Uuid::from_bytes),
        })),
    ).optional()?;
    if result
        .as_ref()
        .is_some_and(|(rev, p)| *rev <= 0 || !p.valid())
    {
        return Err(Error::Corrupt);
    }
    Ok(result)
}

pub(super) fn validate_rows(conn: &Connection) -> Result<()> {
    profiles(conn)?;
    preferences(conn)?;
    protocol::validate_links(conn)
}

pub(super) fn changed(n: usize) -> Result<()> {
    (n == 1).then_some(()).ok_or(Error::Conflict)
}

fn linked_revision(tx: &Connection, id: Uuid) -> Result<Option<i64>> {
    Ok(preferences(tx)?
        .filter(|(_, p)| p.last_profile == Some(id))
        .map(|(rev, _)| rev))
}

pub(super) fn check_unlink(tx: &Connection, id: Uuid) -> Result<()> {
    if linked_revision(tx, id)? == Some(i64::MAX) {
        return Err(Error::Limit);
    }
    Ok(())
}

pub(super) fn delete(tx: &Connection, id: Uuid, rev: i64) -> Result<Response> {
    let linked = linked_revision(tx, id)?;
    changed(tx.execute(
        "DELETE FROM profiles WHERE id=?1 AND revision=?2",
        params![id.as_bytes(), rev],
    )?)?;
    if let Some(revision) = linked {
        let next = revision.checked_add(1).ok_or(Error::Limit)?;
        changed(tx.execute("UPDATE preferences SET revision=?1 WHERE id=1", [next])?)?;
    }
    Ok(Response::Deleted)
}

pub(super) fn execute(conn: &mut Connection, request: Request) -> Result<Response> {
    execute_scoped(conn, request, || true)
}

pub(super) fn execute_scoped(
    conn: &mut Connection,
    request: Request,
    authorized: impl Fn() -> bool,
) -> Result<Response> {
    if let Request::Credential(record, action) = request {
        return protocol::execute(conn, record, action, &super::vault::WindowsVault);
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Hold the reservation from validation through commit, including after another process writes.
    db::verify(&tx)?;
    if !authorized() {
        return Err(Error::Closed);
    }
    let answer = match request {
        Request::History(id, action) => Response::History(history::execute(&tx, id, action)?),
        Request::Credential(..) => unreachable!(),
        Request::List => Response::Profiles(
            profiles(&tx)?
                .into_iter()
                .map(|r| (r.id, r.profile.label))
                .collect(),
        ),
        Request::Get(id) => Response::Profile(
            profiles(&tx)?
                .into_iter()
                .find(|r| r.id == id)
                .ok_or(Error::Conflict)?,
        ),
        Request::Create(profile) => {
            if tx.query_row("SELECT count(*) FROM profiles", [], |r| r.get::<_, i64>(0))? >= 100 {
                return Err(Error::Limit);
            }
            let id = Uuid::new_v4();
            let p = &profile;
            tx.execute("INSERT INTO profiles(id,revision,label,host,port,database_name,username,read_only,production,ca_sha256)
                VALUES(?1,1,?2,?3,?4,?5,?6,?7,?8,?9)",params![id.as_bytes(),&*p.label,&*p.host,p.port,&*p.database,&*p.username,p.read_only,p.production,p.ca_sha256])?;
            if p.mysql {
                tx.execute(
                    "INSERT INTO mysql_profiles(profile) VALUES(?1)",
                    [id.as_bytes()],
                )?;
            }
            Response::Profile(Record {
                id,
                revision: 1,
                profile,
            })
        }
        Request::Update(mut r) => {
            let original = profiles(&tx)?
                .into_iter()
                .find(|record| record.id == r.id && record.revision == r.revision)
                .ok_or(Error::Conflict)?;
            if !original.profile.same_history_identity(&r.profile)
                && tx
                    .prepare("SELECT 1 FROM history WHERE profile=?1")?
                    .exists([r.id.as_bytes()])?
            {
                return Err(Error::Conflict);
            }
            if !original.profile.same_credential_binding(&r.profile)
                && tx
                    .prepare("SELECT 1 FROM credentials WHERE profile=?1")?
                    .exists([r.id.as_bytes()])?
            {
                return Err(Error::Conflict);
            }
            let p = &r.profile;
            let next = r.revision.checked_add(1).ok_or(Error::Limit)?;
            changed(tx.execute("UPDATE profiles SET label=?1,host=?2,port=?3,database_name=?4,username=?5,read_only=?6,production=?7,ca_sha256=?8,revision=?9 WHERE id=?10 AND revision=?11",
                params![&*p.label,&*p.host,p.port,&*p.database,&*p.username,p.read_only,p.production,p.ca_sha256,next,r.id.as_bytes(),r.revision])?)?;
            if p.mysql != original.profile.mysql {
                if p.mysql {
                    tx.execute(
                        "INSERT INTO mysql_profiles(profile) VALUES(?1)",
                        [r.id.as_bytes()],
                    )?;
                } else {
                    tx.execute(
                        "DELETE FROM mysql_profiles WHERE profile=?1",
                        [r.id.as_bytes()],
                    )?;
                }
            }
            r.revision = next;
            Response::Profile(r)
        }
        Request::Delete(id, rev) => delete(&tx, id, rev)?,
        Request::Preferences => Response::Preferences(preferences(&tx)?),
        Request::SavePreferences(previous, p) => {
            let last = p.last_profile.map(|id| *id.as_bytes());
            let rev = if let Some(old) = previous {
                let next = old.checked_add(1).ok_or(Error::Limit)?;
                changed(tx.execute("UPDATE preferences SET explorer_width=?1,results_height=?2,last_profile=?3,revision=?4 WHERE id=1 AND revision=?5",params![p.explorer_width,p.results_height,last,next,old])?)?;
                next
            } else {
                // A recreated singleton must not reuse the revision of a deleted snapshot.
                let initial = (Uuid::new_v4().as_u128() & ((1 << 62) - 1)) as i64 + 1;
                tx.execute("INSERT INTO preferences(id,revision,explorer_width,results_height,last_profile) VALUES(1,?1,?2,?3,?4)",params![initial,p.explorer_width,p.results_height,last])?;
                initial
            };
            Response::Preferences(Some((rev, p)))
        }
        Request::ResetPreferences(rev) => {
            changed(tx.execute("DELETE FROM preferences WHERE id=1 AND revision=?1", [rev])?)?;
            Response::Deleted
        }
    };
    // This final authorization check admits the commit. Revocation never waits for disk I/O.
    if !authorized() {
        return Err(Error::Closed);
    }
    tx.commit().map_err(|_| Error::Unconfirmed)?;
    Ok(answer)
}
