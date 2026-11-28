use crate::journal_writer_lock::{JournalWriterLease, JournalWriterLockError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub const BATCH_JOURNAL_MAGIC: &str = "KAIRO-BATCH-DISPATCH-JOURNAL-v1";
pub const BATCH_CHECKPOINT_MAGIC: &str = "KAIRO-BATCH-DISPATCH-CHECKPOINT-v1";
pub const BATCH_CHECKPOINT_THRESHOLD: u64 = 201_326_592;
pub const BATCH_SNAPSHOT_MAX: usize = 67_108_864;
const MAX_FRAME: usize = 4096;
const MAX_BYTES: u64 = 268_435_456;
const MAX_ENTRIES: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PackedBatchTerminalMetadata {
    digest: [u8; 32],
    offset: usize,
    length: usize,
    state: BatchDispatchState,
}

#[derive(Debug, Default)]
pub struct PackedBatchTerminalIndex {
    arena: Vec<u8>,
    metadata: Vec<PackedBatchTerminalMetadata>,
}

impl PackedBatchTerminalIndex {
    fn key_bytes(key: &BatchRecordKey) -> Result<Vec<u8>, BatchJournalError> {
        serde_json::to_vec(key).map_err(|_| BatchJournalError::Corrupt)
    }

    fn find(&self, key: &BatchRecordKey) -> Result<bool, BatchJournalError> {
        let bytes = Self::key_bytes(key)?;
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        Ok(self
            .metadata
            .iter()
            .filter(|entry| entry.digest == digest)
            .any(|entry| self.arena[entry.offset..entry.offset + entry.length] == bytes))
    }

    fn insert(
        &mut self,
        key: &BatchRecordKey,
        state: BatchDispatchState,
    ) -> Result<(), BatchJournalError> {
        if self.find(key)? {
            return Err(BatchJournalError::Duplicate);
        }
        let bytes = Self::key_bytes(key)?;
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        self.arena
            .try_reserve(bytes.len())
            .map_err(|_| BatchJournalError::Allocation)?;
        self.metadata
            .try_reserve(1)
            .map_err(|_| BatchJournalError::Allocation)?;
        let offset = self.arena.len();
        self.arena.extend_from_slice(&bytes);
        let entry = PackedBatchTerminalMetadata {
            digest,
            offset,
            length: bytes.len(),
            state,
        };
        let position = self
            .metadata
            .binary_search_by_key(&digest, |candidate| candidate.digest)
            .unwrap_or_else(|position| position);
        self.metadata.insert(position, entry);
        Ok(())
    }

    fn records(&self) -> Vec<(BatchRecordKey, BatchDispatchState)> {
        self.metadata
            .iter()
            .filter_map(|entry| {
                serde_json::from_slice(&self.arena[entry.offset..entry.offset + entry.length])
                    .ok()
                    .map(|key| (key, entry.state))
            })
            .collect()
    }

    fn len(&self) -> usize {
        self.metadata.len()
    }

    fn key_bytes_len(&self) -> usize {
        self.arena.len()
    }
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchRecordKey {
    pub batch_id: String,
    pub record_index: usize,
    pub source_id: String,
    pub sequence_id: u64,
}

impl BatchRecordKey {
    pub fn new(
        batch_id: &str,
        record_index: usize,
        source_id: &str,
        sequence_id: u64,
    ) -> Option<Self> {
        if batch_id.len() > 256 || source_id.len() > 256 {
            return None;
        }
        Some(Self {
            batch_id: batch_id.into(),
            record_index,
            source_id: source_id.into(),
            sequence_id,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BatchDispatchState {
    Pending,
    DispatchStarted,
    DownstreamReturnedOk,
    OutcomeUnknown,
    Suppressed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum Event {
    RecordReserved {
        key: BatchRecordKey,
    },
    DispatchStarted {
        key: BatchRecordKey,
    },
    DispatchTerminated {
        key: BatchRecordKey,
        state: BatchTerminalState,
    },
    CheckpointAnchor {
        generation: u64,
        snapshot_sha256: String,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum BatchTerminalState {
    DownstreamReturnedOk,
    OutcomeUnknown,
    Suppressed,
}
#[derive(Serialize, Deserialize)]
struct Frame {
    magic: String,
    event: Event,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchJournalError {
    Missing,
    Corrupt,
    Blocked,
    Capacity,
    Duplicate,
    Allocation,
    Io,
    WriterBusy,
}

#[derive(Debug)]
pub struct BatchDispatchJournal {
    path: PathBuf,
    file: File,
    _lease: JournalWriterLease,
    states: HashMap<BatchRecordKey, BatchDispatchState>,
    packed_terminal: PackedBatchTerminalIndex,
    total_registered: usize,
    blocked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchDispatchCheckpointSnapshot {
    pub version: String,
    pub generation: u64,
    pub records: Vec<(BatchRecordKey, BatchDispatchState)>,
    pub retained_entries: usize,
}

fn map_lock_error(error: JournalWriterLockError) -> BatchJournalError {
    match error {
        JournalWriterLockError::WriterBusy => BatchJournalError::WriterBusy,
        JournalWriterLockError::JournalUnavailable => BatchJournalError::Io,
    }
}

impl BatchDispatchJournal {
    pub fn initialize(path: impl AsRef<Path>) -> Result<Self, BatchJournalError> {
        let path = path.as_ref().to_path_buf();
        let lease = JournalWriterLease::acquire(&path).map_err(map_lock_error)?;
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| BatchJournalError::Io)?;
        Ok(Self {
            path,
            file,
            _lease: lease,
            states: HashMap::new(),
            packed_terminal: PackedBatchTerminalIndex::default(),
            total_registered: 0,
            blocked: false,
        })
    }
    pub fn open_existing(path: impl AsRef<Path>) -> Result<Self, BatchJournalError> {
        let requested = path.as_ref().to_path_buf();
        let lease = JournalWriterLease::acquire(&requested).map_err(map_lock_error)?;
        let manifest_path = PathBuf::from(format!("{}.ckpt-active", requested.display()));
        let path = if manifest_path.exists() {
            let manifest: serde_json::Value = serde_json::from_slice(
                &std::fs::read(&manifest_path).map_err(|_| BatchJournalError::Corrupt)?,
            )
            .map_err(|_| BatchJournalError::Corrupt)?;
            if manifest.get("version").and_then(|v| v.as_str()) != Some(BATCH_CHECKPOINT_MAGIC) {
                return Err(BatchJournalError::Corrupt);
            }
            let slot = manifest
                .get("slot")
                .and_then(|v| v.as_u64())
                .ok_or(BatchJournalError::Corrupt)?;
            if slot > 1 {
                return Err(BatchJournalError::Corrupt);
            }
            let snapshot_path = PathBuf::from(format!(
                "{}.ckpt-slot{}.snapshot",
                requested.display(),
                slot
            ));
            let snapshot = std::fs::read(&snapshot_path).map_err(|_| BatchJournalError::Corrupt)?;
            if snapshot.len() < 36 {
                return Err(BatchJournalError::Corrupt);
            }
            let len = u32::from_le_bytes(snapshot[..4].try_into().unwrap()) as usize;
            if len > BATCH_SNAPSHOT_MAX || snapshot.len() != len + 36 {
                return Err(BatchJournalError::Corrupt);
            }
            let digest = hex::encode(Sha256::digest(&snapshot[36..]));
            if manifest.get("snapshot_sha256").and_then(|v| v.as_str()) != Some(digest.as_str()) {
                return Err(BatchJournalError::Corrupt);
            }
            PathBuf::from(format!("{}.ckpt-slot{}.events", requested.display(), slot))
        } else {
            let marker = PathBuf::from(format!("{}.ckpt-migration", requested.display()));
            let has_checkpoint_files = (0..2).any(|slot| {
                PathBuf::from(format!(
                    "{}.ckpt-slot{}.snapshot",
                    requested.display(),
                    slot
                ))
                .exists()
                    || PathBuf::from(format!("{}.ckpt-slot{}.events", requested.display(), slot))
                        .exists()
            });
            if marker.exists() || has_checkpoint_files {
                return Err(BatchJournalError::Corrupt);
            }
            requested
        };
        if !path.exists() {
            return Err(BatchJournalError::Missing);
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|_| BatchJournalError::Io)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|_| BatchJournalError::Io)?;
        let mut offset = 0;
        let mut journal = Self {
            path,
            file,
            _lease: lease,
            states: HashMap::new(),
            packed_terminal: PackedBatchTerminalIndex::default(),
            total_registered: 0,
            blocked: false,
        };
        while offset < bytes.len() {
            let start = offset;
            if bytes.len() - offset < 36 {
                journal
                    .file
                    .set_len(start as u64)
                    .map_err(|_| BatchJournalError::Io)?;
                break;
            }
            let len = u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
            offset += 4;
            let expected = &bytes[offset..offset + 32];
            offset += 32;
            if len > MAX_FRAME || bytes.len() - offset < len {
                if bytes.len() - offset < len {
                    journal
                        .file
                        .set_len(start as u64)
                        .map_err(|_| BatchJournalError::Io)?;
                    break;
                }
                return Err(BatchJournalError::Corrupt);
            }
            let payload = &bytes[offset..offset + len];
            offset += len;
            if Sha256::digest(payload).as_slice() != expected {
                return Err(BatchJournalError::Corrupt);
            }
            let frame: Frame =
                serde_json::from_slice(payload).map_err(|_| BatchJournalError::Corrupt)?;
            if frame.magic != BATCH_JOURNAL_MAGIC {
                return Err(BatchJournalError::Corrupt);
            }
            journal.apply(frame.event)?;
        }
        journal
            .file
            .seek(SeekFrom::End(0))
            .map_err(|_| BatchJournalError::Io)?;
        let keys: Vec<_> = journal
            .states
            .iter()
            .map(|(k, s)| (k.clone(), *s))
            .collect();
        for (key, state) in keys {
            match state {
                BatchDispatchState::Pending => {
                    journal.terminate_state(&key, BatchTerminalState::Suppressed)?
                }
                BatchDispatchState::DispatchStarted => {
                    journal.terminate_state(&key, BatchTerminalState::OutcomeUnknown)?
                }
                _ => {}
            }
        }
        Ok(journal)
    }
    fn apply(&mut self, event: Event) -> Result<(), BatchJournalError> {
        match event {
            Event::RecordReserved { key } => {
                if self.states.contains_key(&key)
                    || self.packed_terminal.find(&key)?
                    || self.total_registered >= MAX_ENTRIES
                {
                    return Err(BatchJournalError::Corrupt);
                }
                self.states.insert(key, BatchDispatchState::Pending);
                self.total_registered += 1;
            }
            Event::DispatchStarted { key } => {
                if self.states.get(&key) != Some(&BatchDispatchState::Pending) {
                    return Err(BatchJournalError::Corrupt);
                }
                self.states.insert(key, BatchDispatchState::DispatchStarted);
            }
            Event::DispatchTerminated { key, state } => {
                if !matches!(
                    self.states.get(&key),
                    Some(BatchDispatchState::DispatchStarted)
                ) {
                    return Err(BatchJournalError::Corrupt);
                }
                let terminal_state = match state {
                    BatchTerminalState::DownstreamReturnedOk => {
                        BatchDispatchState::DownstreamReturnedOk
                    }
                    BatchTerminalState::OutcomeUnknown => BatchDispatchState::OutcomeUnknown,
                    BatchTerminalState::Suppressed => BatchDispatchState::Suppressed,
                };
                self.states.insert(key.clone(), terminal_state);
                match self.packed_terminal.insert(&key, terminal_state) {
                    Ok(()) => {
                        self.states.remove(&key);
                    }
                    Err(BatchJournalError::Duplicate) => return Err(BatchJournalError::Corrupt),
                    Err(error) => return Err(error),
                }
            }
            Event::CheckpointAnchor { .. } => {}
        }
        Ok(())
    }
    fn append(&mut self, event: Event) -> Result<(), BatchJournalError> {
        if self.blocked {
            return Err(BatchJournalError::Blocked);
        }
        let payload = serde_json::to_vec(&Frame {
            magic: BATCH_JOURNAL_MAGIC.into(),
            event: event.clone(),
        })
        .map_err(|_| BatchJournalError::Corrupt)?;
        let current = self
            .file
            .metadata()
            .map_err(|_| BatchJournalError::Io)?
            .len();
        if payload.len() > MAX_FRAME {
            self.blocked = true;
            return Err(BatchJournalError::Capacity);
        }
        if current + 36 + payload.len() as u64 > MAX_BYTES {
            self.blocked = true;
            return Err(BatchJournalError::Capacity);
        }
        let digest = Sha256::digest(&payload);
        let result = (|| {
            self.file.write_all(&(payload.len() as u32).to_le_bytes())?;
            self.file.write_all(&digest)?;
            self.file.write_all(&payload)?;
            self.file.sync_data()
        })();
        if result.is_err() {
            self.blocked = true;
            return Err(BatchJournalError::Io);
        }
        let applied = self.apply(event);
        if applied.is_err() {
            self.blocked = true;
        }
        applied
    }
    pub fn reserve(&mut self, key: BatchRecordKey) -> Result<(), BatchJournalError> {
        if self.states.contains_key(&key) || self.packed_terminal.find(&key)? {
            return Err(BatchJournalError::Duplicate);
        }
        if self.total_registered >= MAX_ENTRIES {
            return Err(BatchJournalError::Capacity);
        }
        self.append(Event::RecordReserved { key })
    }
    pub fn start(&mut self, key: &BatchRecordKey) -> Result<(), BatchJournalError> {
        self.append(Event::DispatchStarted { key: key.clone() })
    }
    pub fn terminate(
        &mut self,
        key: &BatchRecordKey,
        state: BatchDispatchState,
    ) -> Result<(), BatchJournalError> {
        let state = match state {
            BatchDispatchState::DownstreamReturnedOk => BatchTerminalState::DownstreamReturnedOk,
            BatchDispatchState::OutcomeUnknown => BatchTerminalState::OutcomeUnknown,
            BatchDispatchState::Suppressed => BatchTerminalState::Suppressed,
            _ => return Err(BatchJournalError::Corrupt),
        };
        self.append(Event::DispatchTerminated {
            key: key.clone(),
            state,
        })
    }
    fn terminate_state(
        &mut self,
        key: &BatchRecordKey,
        state: BatchTerminalState,
    ) -> Result<(), BatchJournalError> {
        self.append(Event::DispatchTerminated {
            key: key.clone(),
            state,
        })
    }
    pub fn state(&self, key: &BatchRecordKey) -> Option<BatchDispatchState> {
        self.states.get(key).copied().or_else(|| {
            self.packed_terminal
                .records()
                .into_iter()
                .find(|(candidate, _)| candidate == key)
                .map(|(_, state)| state)
        })
    }
    pub fn packed_terminal_count(&self) -> usize {
        self.packed_terminal.len()
    }
    pub fn active_count(&self) -> usize {
        self.states.len()
    }
    pub fn total_registered_count(&self) -> usize {
        self.total_registered
    }
    pub fn packed_key_bytes(&self) -> usize {
        self.packed_terminal.key_bytes_len()
    }
    pub fn is_blocked(&self) -> bool {
        self.blocked
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn should_checkpoint(&self) -> bool {
        self.file
            .metadata()
            .map(|m| m.len() >= BATCH_CHECKPOINT_THRESHOLD)
            .unwrap_or(true)
    }
    pub fn checkpoint(&mut self, generation: u64) -> Result<(), BatchJournalError> {
        if self.blocked {
            return Err(BatchJournalError::Blocked);
        }
        let snapshot = BatchDispatchCheckpointSnapshot {
            version: BATCH_CHECKPOINT_MAGIC.into(),
            generation,
            records: self
                .states
                .iter()
                .map(|(k, s)| (k.clone(), *s))
                .chain(self.packed_terminal.records())
                .collect(),
            retained_entries: self.total_registered,
        };
        let bytes = serde_json::to_vec(&snapshot).map_err(|_| BatchJournalError::Corrupt)?;
        if bytes.len() > BATCH_SNAPSHOT_MAX {
            self.blocked = true;
            return Err(BatchJournalError::Capacity);
        }
        let digest = Sha256::digest(&bytes);
        let base = self.path.clone();
        let slot = generation % 2;
        let sp = PathBuf::from(format!("{}.ckpt-slot{}.snapshot", base.display(), slot));
        let ep = PathBuf::from(format!("{}.ckpt-slot{}.events", base.display(), slot));
        let mp = PathBuf::from(format!("{}.ckpt-active", base.display()));
        let tp = PathBuf::from(format!("{}.tmp", sp.display()));
        let mut sf = File::create(&tp).map_err(|_| {
            self.blocked = true;
            BatchJournalError::Io
        })?;
        sf.write_all(&(bytes.len() as u32).to_le_bytes())
            .and_then(|_| sf.write_all(&digest))
            .and_then(|_| sf.write_all(&bytes))
            .and_then(|_| sf.sync_all())
            .and_then(|_| std::fs::rename(&tp, &sp))
            .map_err(|_| {
                self.blocked = true;
                BatchJournalError::Io
            })?;
        let old: Vec<_> = self
            .states
            .iter()
            .map(|(key, state)| (key.clone(), *state))
            .chain(self.packed_terminal.records())
            .collect();
        let mut ef = File::create(&ep).map_err(|_| {
            self.blocked = true;
            BatchJournalError::Io
        })?;
        ef.sync_data().map_err(|_| {
            self.blocked = true;
            BatchJournalError::Io
        })?;
        drop(ef);
        self.file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&ep)
            .map_err(|_| {
                self.blocked = true;
                BatchJournalError::Io
            })?;
        self.states.clear();
        self.packed_terminal = PackedBatchTerminalIndex::default();
        self.total_registered = 0;
        for (key, state) in old {
            self.reserve(key.clone())?;
            match state {
                BatchDispatchState::DispatchStarted => self.start(&key)?,
                BatchDispatchState::DownstreamReturnedOk
                | BatchDispatchState::OutcomeUnknown
                | BatchDispatchState::Suppressed => {
                    self.start(&key)?;
                    self.terminate(&key, state)?;
                }
                BatchDispatchState::Pending => {}
            }
        }
        self.append(Event::CheckpointAnchor {
            generation,
            snapshot_sha256: hex::encode(digest),
        })?;
        let manifest = serde_json::to_vec(&serde_json::json!({"version":BATCH_CHECKPOINT_MAGIC,"slot":slot,"generation":generation,"snapshot_sha256":hex::encode(digest)})).map_err(|_| BatchJournalError::Corrupt)?;
        let mt = PathBuf::from(format!("{}.tmp", mp.display()));
        let mut mf = File::create(&mt).map_err(|_| {
            self.blocked = true;
            BatchJournalError::Io
        })?;
        mf.write_all(&manifest)
            .and_then(|_| mf.sync_all())
            .and_then(|_| std::fs::rename(&mt, &mp))
            .map_err(|_| {
                self.blocked = true;
                BatchJournalError::Io
            })?;
        Ok(())
    }

    pub fn migrate_v1(path: impl AsRef<Path>) -> Result<Self, BatchJournalError> {
        let path = path.as_ref().to_path_buf();
        let marker = PathBuf::from(format!("{}.ckpt-migration", path.display()));
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)
            .map_err(|_| BatchJournalError::Io)?
            .sync_all()
            .map_err(|_| BatchJournalError::Io)?;
        let mut journal = Self::open_existing(&path)?;
        journal.checkpoint(1)?;
        drop(journal);
        std::fs::remove_file(&path).map_err(|_| BatchJournalError::Io)?;
        std::fs::remove_file(&marker).map_err(|_| BatchJournalError::Io)?;
        Self::open_existing(&path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn path() -> PathBuf {
        std::env::temp_dir().join(format!(
            "kairo-batch-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn restart_rejects_terminal_record_and_recovers_started_record() {
        let p = path();
        let key = BatchRecordKey::new("b", 0, "s", 1).unwrap();
        let mut journal = BatchDispatchJournal::initialize(&p).unwrap();
        journal.reserve(key.clone()).unwrap();
        journal.start(&key).unwrap();
        drop(journal);
        let mut reopened = BatchDispatchJournal::open_existing(&p).unwrap();
        assert_eq!(
            reopened.state(&key),
            Some(BatchDispatchState::OutcomeUnknown)
        );
        assert_eq!(
            reopened.reserve(key.clone()),
            Err(BatchJournalError::Duplicate)
        );
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn missing_existing_journal_is_fail_closed() {
        assert!(matches!(
            BatchDispatchJournal::open_existing(path()),
            Err(BatchJournalError::Missing)
        ));
    }

    #[test]
    fn persistent_batch_journal_rejects_a_second_writer() {
        let p = path();
        let journal = BatchDispatchJournal::initialize(&p).unwrap();
        assert!(matches!(
            BatchDispatchJournal::open_existing(&p),
            Err(BatchJournalError::WriterBusy)
        ));
        drop(journal);
        assert!(BatchDispatchJournal::open_existing(&p).is_ok());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn checkpoint_reopens_active_slot_and_preserves_key() {
        let p = path();
        let key = BatchRecordKey::new("b", 1, "source", 9).unwrap();
        let mut journal = BatchDispatchJournal::initialize(&p).unwrap();
        journal.reserve(key.clone()).unwrap();
        journal.start(&key).unwrap();
        journal
            .terminate(&key, BatchDispatchState::OutcomeUnknown)
            .unwrap();
        journal.checkpoint(1).unwrap();
        drop(journal);
        let mut reopened = BatchDispatchJournal::open_existing(&p).unwrap();
        assert_eq!(
            reopened.state(&key),
            Some(BatchDispatchState::OutcomeUnknown)
        );
        let _ = std::fs::remove_file(&p);
        for suffix in [
            ".ckpt-active",
            ".ckpt-migration",
            ".ckpt-slot0.snapshot",
            ".ckpt-slot0.events",
            ".ckpt-slot1.snapshot",
            ".ckpt-slot1.events",
        ] {
            let _ = std::fs::remove_file(format!("{}{}", p.display(), suffix));
        }
    }

    #[test]
    fn terminal_records_move_to_packed_index_without_releasing_identity() {
        let p = path();
        let key = BatchRecordKey::new("packed-batch", 2, "source", 11).unwrap();
        let mut journal = BatchDispatchJournal::initialize(&p).unwrap();
        journal.reserve(key.clone()).unwrap();
        journal.start(&key).unwrap();
        journal
            .terminate(&key, BatchDispatchState::OutcomeUnknown)
            .unwrap();

        assert_eq!(journal.active_count(), 0);
        assert_eq!(journal.packed_terminal_count(), 1);
        assert_eq!(journal.total_registered_count(), 1);
        assert!(journal.packed_key_bytes() > 0);
        assert_eq!(
            journal.state(&key),
            Some(BatchDispatchState::OutcomeUnknown)
        );
        assert_eq!(
            journal.reserve(key.clone()),
            Err(BatchJournalError::Duplicate)
        );

        journal.checkpoint(1).unwrap();
        drop(journal);
        let mut reopened = BatchDispatchJournal::open_existing(&p).unwrap();
        assert_eq!(reopened.active_count(), 0);
        assert_eq!(reopened.packed_terminal_count(), 1);
        assert_eq!(reopened.total_registered_count(), 1);
        assert_eq!(
            reopened.state(&key),
            Some(BatchDispatchState::OutcomeUnknown)
        );
        assert_eq!(reopened.reserve(key), Err(BatchJournalError::Duplicate));

        let _ = std::fs::remove_file(&p);
        for suffix in [
            ".ckpt-active",
            ".ckpt-slot0.snapshot",
            ".ckpt-slot0.events",
            ".ckpt-slot1.snapshot",
            ".ckpt-slot1.events",
        ] {
            let _ = std::fs::remove_file(format!("{}{}", p.display(), suffix));
        }
    }
}
