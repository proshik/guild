//! Byte-bounded framing for the periodic reader.

use super::{ReadResult, SessionStartBoundary};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) const PASS_BYTES: u64 = 1024 * 1024;
const FRAME_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Default)]
pub(super) struct Frame {
    pub(super) start: Option<u64>,
    bytes: Arc<Vec<u8>>,
    skipping: bool,
}

impl ReadResult {
    pub(super) fn start_at(
        &mut self,
        file: &File,
        metadata: &fs::Metadata,
        boundary: SessionStartBoundary,
    ) -> bool {
        let Some(offset) = boundary.offset_for(metadata) else {
            return false;
        };
        if offset > 0 {
            let mut previous = [0];
            if file.read_exact_at(&mut previous, offset - 1).is_err() {
                return false;
            }
            if previous[0] != b'\n' {
                // The line started before SessionStart. Discard its tail
                // even if the bytes after the boundary look like valid JSON.
                self.frame.start = Some(offset);
                self.frame.skipping = true;
            }
        }
        self.offset = offset;
        true
    }

    pub(super) fn read_bounded(&mut self, mut file: File, budget: u64) {
        if budget == 0 || file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut reader = BufReader::new(file.take(budget));
        let mut frame = std::mem::take(&mut self.frame);
        while let Ok(bytes) = reader.fill_buf() {
            if bytes.is_empty() {
                break;
            }
            let start = *frame.start.get_or_insert(self.offset);
            let delimiter = bytes.iter().position(|byte| *byte == b'\n');
            let count = delimiter.map_or(bytes.len(), |index| index + 1);
            if !frame.skipping {
                if frame.bytes.len() + count > FRAME_BYTES {
                    tracing::warn!(
                        conversation = self.id,
                        offset = start,
                        max_bytes = FRAME_BYTES,
                        "discarding an oversized Codex rollout record"
                    );
                    frame.bytes = Arc::default();
                    frame.skipping = true;
                    self.gap = Some(start);
                } else {
                    Arc::make_mut(&mut frame.bytes).extend_from_slice(&bytes[..count]);
                }
            }
            self.offset += count as u64;
            reader.consume(count);
            if delimiter.is_some() {
                if !frame.skipping {
                    self.decode_line(&frame.bytes, start);
                }
                frame = Frame::default();
            }
        }
        self.frame = frame;
    }
}

fn children(path: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
}

/// Stream the directory inventory and cap all header reads in this pass.
/// An exact candidate whose metadata cannot be bounded is ambiguous.
/// Keep the validated descriptor open so a later identity check refers to
/// the same file whose header established the conversation.
pub(super) fn open_exact(home: &Path, id: &str, budget: &mut u64) -> Option<(PathBuf, File)> {
    uuid::Uuid::parse_str(id).ok()?;
    let suffix = format!("-{id}.jsonl");
    let mut found = None;
    for candidate in children(&home.join("sessions"))
        .flat_map(|year| children(&year))
        .flat_map(|month| children(&month))
        .flat_map(|day| children(&day))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(&suffix))
        })
    {
        let Ok(file) = File::open(&candidate) else {
            continue;
        };
        let limit = *budget;
        let mut reader = BufReader::new(file.take(limit));
        let mut header = Vec::new();
        if reader.read_until(b'\n', &mut header).is_err() {
            return None;
        }
        // Account for any read-ahead, too.
        *budget -= header.len() as u64 + reader.buffer().len() as u64;
        if header.last() != Some(&b'\n') && header.len() as u64 == limit {
            tracing::warn!("could not bound exact Codex rollout metadata");
            return None;
        }
        if serde_json::from_slice::<serde_json::Value>(&header).is_ok_and(|value| {
            value["type"] == "session_meta" && value["payload"]["id"].as_str() == Some(id)
        }) {
            if found.is_some() {
                return None;
            }
            found = Some((candidate, reader.into_inner().into_inner()));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::Probe;
    use super::{FRAME_BYTES, PASS_BYTES};

    #[test]
    fn an_unterminated_frame_advances_only_by_the_budget() {
        let directory = tempfile::tempdir().unwrap();
        let id = "11111111-2222-3333-4444-555555555555";
        let mut probe = Probe::new(directory.path().into(), None);
        let path = directory.path().join("rollout.jsonl");
        let len = FRAME_BYTES + 100;
        std::fs::write(&path, vec![b'x'; len]).unwrap();
        probe.select(id);
        probe.path = Some(path);

        for amount in [PASS_BYTES, PASS_BYTES, PASS_BYTES, PASS_BYTES, 100, 0] {
            let before = probe.offset;
            let read = probe.request(id).read();
            assert_eq!(read.offset - before, amount);
            assert!(probe.apply(read, false).is_empty());
        }
        assert!(probe.frame.skipping);
        assert!(probe.frame.bytes.is_empty());
    }
}
