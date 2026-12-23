use super::{Error, Record, Result, protocol::Vault};
use keyring_core::{Entry, Error as KeyError, api::CredentialStoreApi};
use std::collections::HashMap;
use uuid::Uuid;
use windows_native_keyring_store::Store;
use zeroize::Zeroizing;

pub(super) struct WindowsVault;

fn entry(record: &Record, generation: Uuid) -> Result<Entry> {
    let target = format!("io.github.kuhora.oxidex/v1/{}/{}", record.id, generation);
    Store::new()
        .and_then(|store| {
            store.build(
                "Oxidex",
                "profile",
                Some(&HashMap::from([
                    ("target", target.as_str()),
                    ("persistence", "local"),
                ])),
            )
        })
        .map_err(|_| Error::Vault)
}

// The label and revision may change without changing the authorized identity.
fn envelope(record: &Record, generation: Uuid) -> Zeroizing<Vec<u8>> {
    let p = &record.profile;
    let mut bytes = Zeroizing::new(Vec::with_capacity(1600));
    bytes.extend_from_slice(b"OXDX\x01verifyFull");
    bytes.extend_from_slice(record.id.as_bytes());
    bytes.extend_from_slice(generation.as_bytes());
    for field in [&p.host, &p.username, &p.database] {
        bytes.extend_from_slice(&(field.len() as u32).to_be_bytes());
        bytes.extend_from_slice(field.as_bytes());
    }
    bytes.extend_from_slice(&p.port.to_be_bytes());
    bytes.extend([
        p.read_only as u8,
        p.production as u8,
        p.ca_sha256.is_some() as u8,
    ]);
    if let Some(hash) = p.ca_sha256 {
        bytes.extend_from_slice(&hash);
    }
    bytes
}

fn unpack(record: &Record, generation: Uuid, blob: &[u8]) -> Result<Zeroizing<String>> {
    let prefix = envelope(record, generation);
    let tail = blob
        .strip_prefix(prefix.as_slice())
        .ok_or(Error::Mismatch)?;
    let (size, secret) = tail.split_first_chunk::<2>().ok_or(Error::Mismatch)?;
    if usize::from(u16::from_be_bytes(*size)) != secret.len()
        || !(1..=1024).contains(&secret.len())
        || secret.contains(&0)
    {
        return Err(Error::Mismatch);
    }
    Ok(Zeroizing::new(
        std::str::from_utf8(secret)
            .map_err(|_| Error::Mismatch)?
            .to_owned(),
    ))
}

impl Vault for WindowsVault {
    fn read(&self, record: &Record, generation: Uuid) -> Result<Option<Zeroizing<String>>> {
        let item = entry(record, generation)?;
        let blob = match item.get_secret() {
            Ok(bytes) => Zeroizing::new(bytes),
            Err(KeyError::NoEntry) => return Ok(None),
            Err(_) => return Err(Error::Vault),
        };
        let attributes = item.get_attributes().map_err(|_| Error::Vault)?;
        if attributes.get("persistence").map(String::as_str) != Some("Local") {
            return Err(Error::Mismatch);
        }
        unpack(record, generation, &blob).map(Some)
    }

    fn write(&self, record: &Record, generation: Uuid, password: &str) -> Result<()> {
        if !(1..=1024).contains(&password.len()) || password.contains('\0') {
            return Err(Error::Invalid);
        }
        let item = entry(record, generation)?;
        match item.get_attributes() {
            Err(KeyError::NoEntry) => (),
            Ok(_) => return Err(Error::Conflict),
            Err(_) => return Err(Error::Vault),
        }
        let mut blob = envelope(record, generation);
        blob.extend_from_slice(&(password.len() as u16).to_be_bytes());
        blob.extend_from_slice(password.as_bytes());
        item.set_secret(&blob).map_err(|_| Error::Vault)
    }

    fn remove(&self, record: &Record, generation: Uuid) -> Result<()> {
        if self.read(record, generation)?.is_none() {
            return Ok(());
        }
        let item = entry(record, generation)?;
        match item.delete_credential() {
            Ok(()) | Err(KeyError::NoEntry) => (),
            Err(_) => return Err(Error::Vault),
        }
        match item.get_attributes() {
            Err(KeyError::NoEntry) => Ok(()),
            _ => Err(Error::Vault),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::storage::Profile;

    #[test]
    fn envelope_rejects_every_binding_change_and_malformed_tail() {
        let r = Record {
            id: Uuid::new_v4(),
            revision: 1,
            profile: Profile {
                mysql: false,
                label: "fixture".into(),
                host: "localhost".into(),
                port: 5432,
                database: "test".into(),
                username: "tester".into(),
                production: false,
                read_only: true,
                ca_sha256: Some([1; 32]),
            },
        };
        let id = Uuid::new_v4();
        let mut bytes = envelope(&r, id);
        bytes.extend_from_slice(&[0, 1, b'x']);
        assert!(unpack(&r, id, &bytes).is_ok());
        assert!(unpack(&r, Uuid::new_v4(), &bytes).is_err());
        for n in 0..9 {
            let mut other = r.clone();
            match n {
                0 => other.id = Uuid::new_v4(),
                1 => other.profile.host = "example.org".into(),
                2 => other.profile.port += 1,
                3 => other.profile.database = "changed".into(),
                4 => other.profile.username = "changed".into(),
                5 => other.profile.production = true,
                6 => other.profile.read_only = false,
                7 => other.profile.ca_sha256 = None,
                _ => other.profile.ca_sha256 = Some([2; 32]),
            }
            assert!(matches!(unpack(&other, id, &bytes), Err(Error::Mismatch)));
        }
        for end in 0..bytes.len() {
            assert!(unpack(&r, id, &bytes[..end]).is_err());
        }
        bytes[4] += 1;
        assert!(unpack(&r, id, &bytes).is_err());
        let mut oversized = envelope(&r, id);
        oversized.extend_from_slice(&1025u16.to_be_bytes());
        oversized.extend_from_slice(&[b'x'; 1025]);
        assert!(unpack(&r, id, &oversized).is_err());
    }
}
