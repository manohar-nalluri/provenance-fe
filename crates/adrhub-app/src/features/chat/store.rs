//! The Current Chat of each Imported repository, kept on this Mac per signed-in User so
//! a Chat comes back after a restart. Never synced. GPUI-free.

use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::transcript::Transcript;

const FORMAT_VERSION: u32 = 1;

/// One repository's Current Chat.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StoredChat {
    /// The Conversation id; `None` until the first message starts it.
    pub conversation: Option<String>,
    pub transcript: Transcript,
}

#[derive(Serialize, Deserialize)]
struct StoredFile {
    version: u32,
    /// Keyed by the repository's path.
    chats: BTreeMap<PathBuf, StoredChat>,
}

/// Where one User's Current Chats live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatStore {
    path: PathBuf,
}

impl ChatStore {
    pub fn new(directory: &Path, email: &str) -> Self {
        let hex: String = email.to_lowercase().bytes().map(|b| format!("{b:02x}")).collect();
        Self { path: directory.join(format!("current-chats-{hex}.json")) }
    }

    /// Every saved Current Chat. A missing, damaged or foreign file reads as none:
    /// losing a transcript is better than refusing to open the app.
    pub fn load(&self) -> BTreeMap<PathBuf, StoredChat> {
        let Ok(bytes) = fs::read(&self.path) else {
            return BTreeMap::new();
        };
        match serde_json::from_slice::<StoredFile>(&bytes) {
            Ok(file) if file.version == FORMAT_VERSION => file
                .chats
                .into_iter()
                .map(|(path, mut chat)| {
                    // The Agent that asked is gone after a restart.
                    chat.transcript.lapse_waiting();
                    (path, chat)
                })
                .collect(),
            _ => BTreeMap::new(),
        }
    }

    pub fn save(&self, chats: &BTreeMap<PathBuf, StoredChat>) -> Result<(), String> {
        let directory = self.path.parent().ok_or("no folder for Current Chats")?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)
            .map_err(|_| "Could not create the folder for Chats".to_string())?;
        let file = StoredFile { version: FORMAT_VERSION, chats: chats.clone() };
        let json = serde_json::to_vec_pretty(&file).map_err(|_| "Could not encode Chats".to_string())?;
        let temporary = self.path.with_extension(format!("json.{}.tmp", std::process::id()));
        let written = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)
            .and_then(|mut f| f.write_all(&json).and_then(|()| f.sync_all()));
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
            return Err("Could not save Chats".to_string());
        }
        fs::rename(&temporary, &self.path).map_err(|_| {
            let _ = fs::remove_file(&temporary);
            "Could not save Chats".to_string()
        })
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::features::chat::transcript::{Decision, Entry, Permission};

    fn chat(text: &str) -> StoredChat {
        let mut transcript = Transcript::default();
        transcript.push_user(text);
        StoredChat { conversation: Some("c-1".into()), transcript }
    }

    #[test]
    fn save_then_load_round_trips_per_repository() {
        let dir = TempDir::new().unwrap();
        let store = ChatStore::new(dir.path(), "sam@example.com");
        let chats = BTreeMap::from([(PathBuf::from("/r/a"), chat("one")), (PathBuf::from("/r/b"), chat("two"))]);
        store.save(&chats).unwrap();
        let loaded = store.load();
        assert_eq!(loaded[Path::new("/r/a")].transcript.entries, [Entry::User("one".into())]);
        assert_eq!(loaded[Path::new("/r/b")].conversation.as_deref(), Some("c-1"));
        assert!(!loaded[Path::new("/r/a")].transcript.running, "nothing is running after a restart");
    }

    #[test]
    fn different_users_do_not_share_chats() {
        let dir = TempDir::new().unwrap();
        ChatStore::new(dir.path(), "sam@example.com")
            .save(&BTreeMap::from([(PathBuf::from("/r/a"), chat("mine"))]))
            .unwrap();
        assert!(ChatStore::new(dir.path(), "kim@example.com").load().is_empty());
    }

    #[test]
    fn a_damaged_file_loads_as_no_chats() {
        let dir = TempDir::new().unwrap();
        let store = ChatStore::new(dir.path(), "sam@example.com");
        fs::write(&store.path, b"{not json").unwrap();
        assert!(store.load().is_empty());
    }

    #[test]
    fn waiting_permissions_lapse_on_load() {
        let dir = TempDir::new().unwrap();
        let store = ChatStore::new(dir.path(), "sam@example.com");
        let mut c = chat("read it");
        c.transcript.entries.push(Entry::Permission(Permission {
            request_id: "r".into(),
            tool: "Read".into(),
            description: None,
            decision: Decision::Waiting,
        }));
        store.save(&BTreeMap::from([(PathBuf::from("/r/a"), c)])).unwrap();
        let loaded = store.load();
        assert!(matches!(
            loaded[Path::new("/r/a")].transcript.entries.last(),
            Some(Entry::Permission(Permission { decision: Decision::Lapsed, .. }))
        ));
    }

    #[test]
    fn the_file_is_private_to_the_user() {
        let dir = TempDir::new().unwrap();
        let store = ChatStore::new(&dir.path().join("data"), "sam@example.com");
        store.save(&BTreeMap::new()).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&store.path).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
