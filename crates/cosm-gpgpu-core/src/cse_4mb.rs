//! CSE-4MB unit contract and UNIQUE 4 KiB x 1024 chunking/reassembly interface (ORDER-051).
//!
//! Separates cryptographic processing granularity (one 4,194,304-byte unit) from
//! UNIQUE queue granularity (1,024 ordered 4,096-byte chunks). Does NOT turn
//! CSE-4MB into 1,024 independent CSE-4096 operations and does NOT alter the
//! authoritative UNIQUE queue contract or legacy CSE-1280 / CSE-4096 paths.
//!
//! NOTE: This public GPGPU crate defines the verified boundary contract only;
//! private CSE cryptographic primitives and the authoritative UNIQUE queue live
//! in their respective upstream repositories.

use alloc::vec::Vec;

pub const CSE_4MB_UNIT_BYTES: usize = 4 * 1024 * 1024; // 4,194,304
pub const UNIQUE_QUEUE_CHUNK_BYTES: usize = 4 * 1024; // 4,096
pub const CHUNKS_PER_CSE_4MB_UNIT: usize = CSE_4MB_UNIT_BYTES / UNIQUE_QUEUE_CHUNK_BYTES; // 1,024

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkError {
    InvalidUnitLength,
    AllocationFailed,
    InvalidChunkLength,
    InvalidChunkIndex,
    DuplicateChunk,
    MissingChunk,
    UnitIdMismatch,
    IncompleteUnit,
}

/// Zero-copy borrowed view of one ordered 4,096-byte chunk belonging to a CSE-4MB unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UniqueQueueChunk<'a> {
    pub unit_id: u64,
    pub chunk_index: u16,
    pub payload: &'a [u8],
}

/// Split one completed 4,194,304-byte cryptographic unit into exactly 1,024 ordered
/// 4,096-byte chunk views without intermediate payload copies.
pub fn split_cse_4mb_unit<'a>(
    unit_id: u64,
    unit_bytes: &'a [u8],
) -> Result<Vec<UniqueQueueChunk<'a>>, ChunkError> {
    if unit_bytes.len() != CSE_4MB_UNIT_BYTES {
        return Err(ChunkError::InvalidUnitLength);
    }
    let mut chunks = Vec::new();
    chunks
        .try_reserve_exact(CHUNKS_PER_CSE_4MB_UNIT)
        .map_err(|_| ChunkError::AllocationFailed)?;
    for idx in 0..CHUNKS_PER_CSE_4MB_UNIT {
        let start = idx * UNIQUE_QUEUE_CHUNK_BYTES;
        let end = start + UNIQUE_QUEUE_CHUNK_BYTES;
        chunks.push(UniqueQueueChunk {
            unit_id,
            chunk_index: idx as u16,
            payload: &unit_bytes[start..end],
        });
    }
    Ok(chunks)
}

/// Ordered reassembler enforcing exact 1,024-chunk completion before CSE-4MB decryption.
/// Rejects missing, duplicated, out-of-range, wrong-size, or mismatched-unit chunks.
pub struct Cse4MbReassembler {
    unit_id: u64,
    received: [bool; CHUNKS_PER_CSE_4MB_UNIT],
    received_count: usize,
    buffer: Vec<u8>,
}

impl Cse4MbReassembler {
    pub fn try_new(unit_id: u64) -> Result<Self, ChunkError> {
        let mut buffer = Vec::new();
        buffer
            .try_reserve_exact(CSE_4MB_UNIT_BYTES)
            .map_err(|_| ChunkError::AllocationFailed)?;
        buffer.resize(CSE_4MB_UNIT_BYTES, 0u8);
        Ok(Self {
            unit_id,
            received: [false; CHUNKS_PER_CSE_4MB_UNIT],
            received_count: 0,
            buffer,
        })
    }

    #[cfg(test)]
    pub fn new(unit_id: u64) -> Self {
        Self::try_new(unit_id).expect("CSE-4MB reassembly buffer allocation failed")
    }

    pub fn push_chunk(&mut self, chunk: UniqueQueueChunk<'_>) -> Result<(), ChunkError> {
        if chunk.unit_id != self.unit_id {
            return Err(ChunkError::UnitIdMismatch);
        }
        let idx = chunk.chunk_index as usize;
        if idx >= CHUNKS_PER_CSE_4MB_UNIT {
            return Err(ChunkError::InvalidChunkIndex);
        }
        if chunk.payload.len() != UNIQUE_QUEUE_CHUNK_BYTES {
            return Err(ChunkError::InvalidChunkLength);
        }
        if self.received[idx] {
            return Err(ChunkError::DuplicateChunk);
        }
        let start = idx * UNIQUE_QUEUE_CHUNK_BYTES;
        self.buffer[start..start + UNIQUE_QUEUE_CHUNK_BYTES].copy_from_slice(chunk.payload);
        self.received[idx] = true;
        self.received_count += 1;
        Ok(())
    }

    pub fn received_count(&self) -> usize {
        self.received_count
    }

    pub fn is_complete(&self) -> bool {
        self.received_count == CHUNKS_PER_CSE_4MB_UNIT
    }

    /// Consume the reassembler and return the complete ordered 4 MiB unit.
    /// Fails closed if any of the 1,024 chunks is missing.
    pub fn finalize(self) -> Result<Vec<u8>, ChunkError> {
        if self.received_count != CHUNKS_PER_CSE_4MB_UNIT {
            return Err(ChunkError::IncompleteUnit);
        }
        Ok(self.buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_4mb(seed: u8) -> Vec<u8> {
        // Embed the full 16-bit chunk index directly in the first 2 bytes of every
        // chunk plus offset-mixed bytes so all 1,024 chunks are guaranteed distinct.
        let mut out = Vec::with_capacity(CSE_4MB_UNIT_BYTES);
        for chunk_idx in 0..CHUNKS_PER_CSE_4MB_UNIT {
            let id = (chunk_idx as u16).to_le_bytes();
            out.push(id[0] ^ seed);
            out.push(id[1] ^ seed.wrapping_mul(3));
            for off in 2..UNIQUE_QUEUE_CHUNK_BYTES {
                out.push(
                    seed.wrapping_add((chunk_idx as u8).wrapping_mul(17))
                        .wrapping_add((off as u8).wrapping_mul(31))
                        ^ ((chunk_idx >> 8) as u8)
                        ^ ((off >> 8) as u8),
                );
            }
        }
        out
    }

    #[test]
    fn constants_match_order051_contract() {
        assert_eq!(CSE_4MB_UNIT_BYTES, 4_194_304);
        assert_eq!(UNIQUE_QUEUE_CHUNK_BYTES, 4_096);
        assert_eq!(CHUNKS_PER_CSE_4MB_UNIT, 1_024);
        assert_eq!(UNIQUE_QUEUE_CHUNK_BYTES * CHUNKS_PER_CSE_4MB_UNIT, CSE_4MB_UNIT_BYTES);
    }

    #[test]
    fn split_and_out_of_order_reassembly_is_byte_exact() {
        let orig = synthetic_4mb(0x5A);
        let chunks = split_cse_4mb_unit(42, &orig).unwrap();
        assert_eq!(chunks.len(), 1_024);
        // Verify every single one of the 1,024 chunks has a distinct payload.
        let mut seen = alloc::collections::BTreeSet::new();
        for c in &chunks {
            assert!(seen.insert(c.payload), "duplicate synthetic chunk payload");
        }
        assert_eq!(seen.len(), 1_024);

        // Reverse-order reassembly.
        let mut r = Cse4MbReassembler::try_new(42).unwrap();
        for chunk in chunks.iter().copied().rev() {
            r.push_chunk(chunk).unwrap();
        }
        assert!(r.is_complete());
        assert_eq!(r.finalize().unwrap(), orig);

        // Deterministic pseudo-random permutation reassembly (coprime stride).
        let mut r2 = Cse4MbReassembler::try_new(42).unwrap();
        for step in 0..CHUNKS_PER_CSE_4MB_UNIT {
            let idx = (step * 397 + 17) % CHUNKS_PER_CSE_4MB_UNIT;
            r2.push_chunk(chunks[idx]).unwrap();
        }
        assert!(r2.is_complete());
        assert_eq!(r2.finalize().unwrap(), orig);
    }

    #[test]
    fn rejects_invalid_unit_duplicate_missing_and_mismatch() {
        assert_eq!(split_cse_4mb_unit(1, &[0u8; 4096]).unwrap_err(), ChunkError::InvalidUnitLength);
        let orig = synthetic_4mb(0x11);
        let chunks = split_cse_4mb_unit(7, &orig).unwrap();
        let mut r = Cse4MbReassembler::new(7);
        r.push_chunk(chunks[0]).unwrap();
        assert_eq!(r.push_chunk(chunks[0]), Err(ChunkError::DuplicateChunk));
        assert_eq!(
            r.push_chunk(UniqueQueueChunk { unit_id: 8, chunk_index: 1, payload: chunks[1].payload }),
            Err(ChunkError::UnitIdMismatch)
        );
        assert_eq!(
            r.push_chunk(UniqueQueueChunk { unit_id: 7, chunk_index: 1024, payload: chunks[1].payload }),
            Err(ChunkError::InvalidChunkIndex)
        );
        assert_eq!(
            r.push_chunk(UniqueQueueChunk { unit_id: 7, chunk_index: 1, payload: &orig[..128] }),
            Err(ChunkError::InvalidChunkLength)
        );
        assert_eq!(r.finalize().unwrap_err(), ChunkError::IncompleteUnit);
    }
}
