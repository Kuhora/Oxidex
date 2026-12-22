//! Only compiled into the opt-in disposable desktop integration harness.
use super::{Action, Request, Response, Result, Storage, confirm, path};
use std::{fs, path::PathBuf, time::Instant};

#[derive(Clone)]
pub struct SavedProbe(PathBuf, std::sync::Arc<zeroize::Zeroizing<String>>);

impl SavedProbe {
    pub fn isolated(marker: zeroize::Zeroizing<String>) -> Self {
        assert!(!marker.is_empty());
        let root = std::env::temp_dir().join(format!("ox53-desktop-{}", uuid::Uuid::new_v4()));
        path::private_dir(&root).unwrap();
        Self(root, std::sync::Arc::new(marker))
    }

    pub(crate) fn check_bytes(&self, bytes: &[u8]) {
        assert!(
            !bytes.windows(self.1.len()).any(|s| s == self.1.as_bytes()),
            "synthetic credential escaped"
        );
    }

    pub(crate) fn browser(&self) -> PathBuf {
        self.0.join("browser")
    }

    pub(crate) fn start(&self) -> Result<Storage> {
        let file = self.0.join("state.sqlite3");
        Storage::spawn(move |_| Ok(file))
    }

    // Reopen after the app confirms shutdown, before checking any renderer assertions.
    pub fn finish(self) {
        let snapshot = fs::read(self.0.join("state.sqlite3"));
        let store = self.start().unwrap();
        let Response::Profiles(items) = store.native(Request::List).unwrap() else {
            panic!()
        };
        for (id, _) in items {
            let Response::Profile(record) = store.native(Request::Get(id)).unwrap() else {
                panic!()
            };
            if matches!(
                store.native(Request::Credential(record.clone(), Action::Status)),
                Ok(Response::Status(super::Status::Pending))
            ) {
                store
                    .native(Request::Credential(record, Action::Retry))
                    .unwrap();
            }
            let Response::Profile(record) = store.native(Request::Get(id)).unwrap() else {
                panic!()
            };
            store
                .native(Request::Credential(record, Action::Delete))
                .unwrap();
        }
        let end = Instant::now() + super::super::mapped_assets::EXIT_BUDGET;
        assert!(confirm(store.stop(end).unwrap(), end));
        println!("Saved profile fixture: verified credential cleanup after restart");
        self.check_bytes(&snapshot.unwrap());
        fs::remove_file(self.0.join("state.sqlite3")).unwrap();
        fs::remove_file(self.0.join("state.sqlite3.lock")).unwrap();
        fs::remove_dir_all(self.browser()).unwrap();
        fs::remove_dir(self.0).unwrap();
    }
}
