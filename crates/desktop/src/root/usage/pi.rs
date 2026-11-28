//! Local usage for the exact Pi pane and runtime currently in front.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use guild_session::history::pi::usage::{Snapshot, Totals};

use crate::terminal::view::pi::UsageBinding;

const EVERY: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub pane: gpui::EntityId,
    pub binding: UsageBinding,
}

impl Target {
    pub(super) fn start(&self, snapshot: Option<Snapshot>) -> Option<Receiver<Option<Snapshot>>> {
        let binding = self.binding.clone();
        let (send, receive) = mpsc::channel();
        std::thread::Builder::new()
            .name("guild-pi-usage".into())
            .spawn(move || {
                let result = if let Some(snapshot) = snapshot {
                    snapshot.refresh()
                } else {
                    Snapshot::read(
                        &binding.identity.file,
                        &binding.identity.id,
                        &binding.cwd,
                        binding.file_identity,
                    )
                };
                let _ = send.send(result.ok());
            })
            .ok()?;
        Some(receive)
    }
}

struct Pending {
    receive: Receiver<Option<Snapshot>>,
    current: bool,
}

#[derive(Default)]
pub(super) struct PiUsage {
    target: Option<Target>,
    pending: Option<Pending>,
    snapshot: Option<Snapshot>,
    next: Option<Instant>,
}

impl PiUsage {
    pub(super) fn totals(&self, target: &Target) -> Option<Totals> {
        if self.target.as_ref() != Some(target) {
            return None;
        }
        self.snapshot.as_ref().and_then(Snapshot::totals)
    }

    pub(super) fn refresh(&mut self) {
        if let Some(pending) = &mut self.pending {
            pending.current = false;
        }
        self.snapshot = None;
        self.next = None;
    }

    pub(super) fn poll(
        &mut self,
        target: Option<Target>,
        now: Instant,
        start: impl FnOnce(&Target, Option<Snapshot>) -> Option<Receiver<Option<Snapshot>>>,
    ) -> bool {
        let mut changed = self.target != target;
        if changed {
            self.target = target;
            self.refresh();
        }
        if let Some(pending) = &self.pending {
            let result = match pending.receive.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => None,
                Err(TryRecvError::Empty) => return changed,
            };
            if pending.current {
                changed |= self.snapshot.as_ref().and_then(Snapshot::totals)
                    != result.as_ref().and_then(Snapshot::totals);
                self.snapshot = result;
            }
            self.pending = None;
        }
        if let Some(target) = &self.target
            && self.next.is_none_or(|next| now >= next)
        {
            self.next = Some(now + EVERY);
            self.pending = start(target, self.snapshot.clone()).map(|receive| Pending {
                receive,
                current: true,
            });
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::view::pi::Identity;
    use gpui::AppContext as _;
    use serde_json::json;
    use std::os::unix::fs::MetadataExt as _;

    #[gpui::test]
    fn a_delayed_read_cannot_cross_panes_or_runtime_generations(cx: &mut gpui::TestAppContext) {
        let (pane, other_pane) = cx.update(|cx| (cx.new(|_| ()), cx.new(|_| ())));
        let scratch = tempfile::tempdir().unwrap();
        let id = "same-native-id";
        let path = |generation| {
            scratch
                .path()
                .join(format!("generation-{generation}.jsonl"))
        };
        for generation in [1, 2] {
            std::fs::File::create(path(generation)).unwrap();
        }
        let target = |pane, generation| {
            let file = path(generation);
            let metadata = std::fs::metadata(&file).unwrap();
            Target {
                pane,
                binding: UsageBinding {
                    runtime: "runtime".into(),
                    generation,
                    identity: Identity {
                        id: id.into(),
                        file,
                    },
                    cwd: scratch.path().to_path_buf(),
                    file_identity: (metadata.dev(), metadata.ino()),
                },
            }
        };
        let old = || target(pane.entity_id(), 1);
        let other = || target(other_pane.entity_id(), 1);
        let restored = || target(other_pane.entity_id(), 2);

        let now = Instant::now();
        let reply = |target: Target, input| {
            let header = json!({"type":"session","version":3,"id":id,"cwd":scratch.path()});
            let record = json!({"type":"usage","id":"a","parentId":null,
                "usage":{"input":input,"output":0,"cacheRead":0,"cacheWrite":0}});
            let file = &target.binding.identity.file;
            std::fs::write(file, format!("{header}\n{record}\n")).unwrap();
            Some(Snapshot::read(file, id, scratch.path(), target.binding.file_identity).unwrap())
        };
        let mut usage = PiUsage::default();
        let (send, receive) = mpsc::channel();
        assert!(usage.poll(Some(old()), now, |_, _| Some(receive)));
        assert!(usage.poll(Some(other()), now, |_, _| panic!("two outstanding reads")));
        send.send(reply(old(), 5)).unwrap();
        let (send, receive) = mpsc::channel();
        assert!(!usage.poll(Some(other()), now, |_, _| Some(receive)));
        assert_eq!(usage.totals(&other()), None);

        assert!(usage.poll(Some(restored()), now, |_, _| panic!(
            "two outstanding reads"
        )));
        send.send(reply(other(), 10)).unwrap();
        let (send, receive) = mpsc::channel();
        assert!(!usage.poll(Some(restored()), now, |_, _| Some(receive)));
        assert_eq!(usage.totals(&restored()), None);
        send.send(reply(restored(), 20)).unwrap();
        assert!(usage.poll(Some(restored()), now, |_, _| panic!("read is not yet due")));
        assert_eq!(usage.totals(&restored()).unwrap().input, 20);
        assert_eq!(usage.totals(&old()), None);
    }
}
