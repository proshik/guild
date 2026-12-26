use crate::{highlight::Language, repository_settings::RepositoryIdentity};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
};
use uuid::Uuid;

pub(crate) mod format;
mod queue;
mod store;
pub(crate) use queue::Queue;
pub(crate) use store::{Snapshot, Store};
#[cfg(test)]
mod tests;

pub(crate) type ScratchId = Uuid;
pub(crate) const NOTE: ScratchId = Uuid::nil();

#[cfg(test)]
pub(crate) static FAIL_NOTE_SYNC: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Repository {
    key: Vec<u8>,
    device: u64,
    inode: u64,
}
impl Repository {
    pub fn of(identity: &RepositoryIdentity) -> Option<Self> {
        if !identity.git {
            return None;
        }
        let metadata = identity.key.metadata().ok()?;
        Some(Self {
            key: identity.key.as_os_str().as_bytes().to_vec(),
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Item {
    pub name: String,
    pub language: String,
    pub repository: Option<Repository>,
    pub parent: Option<ScratchId>,
    pub folder: bool,
    pub pinned: bool,
    pub generated: bool,
}

pub(crate) fn language(name: &str) -> Option<&'static Language> {
    Language::ALL.iter().find(|row| row.name == name)
}
pub(crate) fn suffix(name: &str) -> &'static str {
    language(name)
        .and_then(|row| row.suffixes.first().copied())
        .unwrap_or("txt")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Placement {
    pub workspace: guild_session::WorkspaceId,
    pub project: guild_session::ProjectId,
    pub area: guild_session::AreaId,
    pub id: ScratchId,
    pub front: bool,
}
impl Placement {
    pub fn seat(&self) -> guild_session::Seat {
        guild_session::Seat {
            workspace: self.workspace,
            project: self.project,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Catalog {
    #[serde(default)]
    pub open: Vec<Placement>,
    version: u8,
    pub items: BTreeMap<ScratchId, Item>,
    pub recent: Vec<ScratchId>,
    pub languages: Vec<String>,
}
impl Default for Catalog {
    fn default() -> Self {
        Self {
            version: 1,
            open: Vec::new(),
            items: BTreeMap::new(),
            recent: Vec::new(),
            languages: Vec::new(),
        }
    }
}
impl Catalog {
    pub fn available(&self, id: ScratchId, item: &Item) -> bool {
        id == NOTE
            || !self.items.iter().any(|(key, other)| {
                *key != NOTE
                    && *key != id
                    && other.repository == item.repository
                    && other.parent == item.parent
                    && other.name == item.name
            })
    }
    fn valid(&self) -> bool {
        self.version == 1
            && self.items.iter().all(|(&id, item)| {
                if item.name.trim().is_empty()
                    || matches!(item.name.as_str(), "." | "..")
                    || item.name.contains(['/', '\\'])
                    || item.name.chars().any(char::is_control)
                    || !self.available(id, item)
                {
                    return false;
                }
                if id == NOTE
                    && (item.folder
                        || item.language != "text"
                        || item.parent.is_some()
                        || item.repository.is_some())
                {
                    return false;
                }
                let mut parent = item.parent;
                for _ in 0..self.items.len() {
                    let Some(key) = parent else { return true };
                    let Some(folder) = self.items.get(&key) else {
                        return false;
                    };
                    if !folder.folder || folder.repository != item.repository {
                        return false;
                    }
                    parent = folder.parent;
                }
                parent.is_none()
            })
    }
    pub fn number(&self, id: ScratchId, item: &mut Item) {
        let ext = suffix(&item.language);
        item.name = format!("scratch.{ext}");
        for n in 1.. {
            if self.available(id, item) {
                break;
            }
            item.name = format!("scratch_{n}.{ext}");
        }
    }
    pub fn touch(&mut self, id: ScratchId) {
        self.recent.retain(|old| *old != id);
        self.recent.insert(0, id);
        self.recent.truncate(50);
    }
    pub fn remember(&mut self, name: &str) {
        self.languages.retain(|old| old != name);
        self.languages.insert(0, name.to_owned());
        self.languages.truncate(7);
    }
}

/// Resolve once per Git walk, not once per row. An empty prefix protects the entire project.
pub(crate) fn private_prefix(root: &std::path::Path) -> Option<std::path::PathBuf> {
    let state = crate::paths::state_dir();
    let store = state.canonicalize().unwrap_or(state).join("scratches");
    let store = store.canonicalize().unwrap_or(store);
    let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    if root.starts_with(&store) {
        return Some(Default::default());
    }
    store.strip_prefix(root).ok().map(ToOwned::to_owned)
}

pub(crate) fn private_path(path: &std::path::Path) -> bool {
    let store = crate::paths::state_dir().join("scratches");
    path.starts_with(&store)
        || (store
            .canonicalize()
            .ok()
            .zip(path.canonicalize().ok())
            .is_some_and(|(s, p)| p.starts_with(s)))
}
