//! Authority-preserving adapter for the legacy CSE layer ABI.
//!
//! The existing CSE shaders consume one storage-buffer record layout and do
//! not consume the public resident-chain push constants.  This module keeps
//! that shader body and ABI intact while producing a resident scheduling and
//! packing contract around it.  It does not derive credentials, select a
//! chain, or execute a kernel.

use alloc::vec::Vec;

use crate::cse_api::{AccelError, Direction, UnitKind, UnitMetadata};
use crate::resident_chain::{Bucket, ResidentPlan, Stage, LAYERS};

pub const LEGACY_HEADER_WORDS: u32 = 4;
pub const GENUINE_CHAIN8_IDS: [u8; LAYERS] = [30, 220, 179, 164, 39, 123, 135, 169];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LegacyLayerLayout {
    pub canonical_id: u8,
    pub material_words: u32,
    pub payload_offset_words: u32,
    /// Words in one material+payload record, excluding the one four-word
    /// batch header at the beginning of the storage buffer.
    pub row_words: u32,
}

impl LegacyLayerLayout {
    /// Material sizes used by the existing per-layer CSE shader ABI.
    ///
    /// The formulas are deliberately explicit and bounded.  A missing
    /// canonical ID is not mapped to a guessed or synthetic kernel.
    pub fn for_id(kind: UnitKind, canonical_id: u8) -> Option<Self> {
        let unit_words = kind.bytes() / 4;
        let material_words = match canonical_id {
            // 16 x 32-byte round keys.
            30 | 164 | 123 => 16 * 32 / 4,
            // 16 x 32-byte keys plus 16 unit-half masks.
            220 => 16 * 32 / 4 + 8 * unit_words,
            // One 32-byte key plus one 16-byte nonce per 16-byte block.
            179 => 32 / 4 + unit_words,
            // Sixteen 64-byte keys plus two 16-byte tweaks per 64-byte half.
            39 => 16 * (64 / 4) + 4 * unit_words,
            // Four 16-byte keys plus forward and inverse u32 routing tables.
            135 => 4 * 16 / 4 + 2 * unit_words,
            // The existing ECC shader ABI reserves the complete 144-byte
            // point workspace, although the generated point is 32 bytes.
            169 => 144 / 4,
            _ => return None,
        };
        let payload_offset_words = LEGACY_HEADER_WORDS.checked_add(material_words)?;
        let row_words = material_words.checked_add(unit_words)?;
        Some(Self {
            canonical_id,
            material_words,
            payload_offset_words,
            row_words,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResidentLayer {
    pub layer_index: u8,
    pub wire_id: u8,
    pub canonical_id: u8,
    pub layout: LegacyLayerLayout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterError {
    Metadata(AccelError),
    InvalidLength,
    Capacity,
    MissingMaterialLayout(u8),
    InconsistentLayer,
}

/// A validated batch plus the complete authority metadata that produced it.
/// `ResidentPlan` is only a scheduling projection and is never the source of
/// the layer tuple or material slot.
pub struct GenuineResidentAdapter {
    kind: UnitKind,
    direction: Direction,
    units: Vec<UnitMetadata>,
    plan: ResidentPlan,
    layers: [ResidentLayer; LAYERS],
}

impl GenuineResidentAdapter {
    pub fn build<F>(
        kind: UnitKind,
        direction: Direction,
        units: &[UnitMetadata],
        input_len: usize,
        max_units: u32,
        mut validate: F,
    ) -> Result<Self, AdapterError>
    where
        F: FnMut(&UnitMetadata) -> Result<(), AccelError>,
    {
        let expected = units
            .len()
            .checked_mul(kind.bytes() as usize)
            .ok_or(AdapterError::Capacity)?;
        if units.is_empty() || expected != input_len {
            return Err(AdapterError::InvalidLength);
        }

        for unit in units {
            unit.validate_shape().map_err(AdapterError::Metadata)?;
            validate(unit).map_err(AdapterError::Metadata)?;
        }

        let first = units.first().ok_or(AdapterError::InvalidLength)?;
        let mut layers = [ResidentLayer {
            layer_index: 0,
            wire_id: 0,
            canonical_id: 0,
            layout: LegacyLayerLayout {
                canonical_id: 0,
                material_words: 0,
                payload_offset_words: 0,
                row_words: 0,
            },
        }; LAYERS];
        for (index, source) in first.layers.iter().enumerate() {
            let layout = LegacyLayerLayout::for_id(kind, source.canonical_id)
                .ok_or(AdapterError::MissingMaterialLayout(source.canonical_id))?;
            layers[index] = ResidentLayer {
                layer_index: source.layer_index,
                wire_id: source.wire_id,
                canonical_id: source.canonical_id,
                layout,
            };
        }
        for unit in units.iter().skip(1) {
            for (index, source) in unit.layers.iter().enumerate() {
                let expected = layers[index];
                if source.layer_index != expected.layer_index
                    || source.wire_id != expected.wire_id
                    || source.canonical_id != expected.canonical_id
                {
                    return Err(AdapterError::InconsistentLayer);
                }
            }
        }

        let plans = units
            .iter()
            .map(UnitMetadata::scheduling_plan)
            .collect::<Vec<_>>();
        let plan = ResidentPlan::build(kind, direction, &plans, max_units).map_err(|error| {
            AdapterError::Metadata(match error {
                crate::resident_chain::PlanError::Empty => AccelError::AuthorityRejected,
                crate::resident_chain::PlanError::Capacity => AccelError::Capacity,
                crate::resident_chain::PlanError::DuplicateId
                | crate::resident_chain::PlanError::InvalidWindow
                | crate::resident_chain::PlanError::InvalidRank => AccelError::InvalidChainPlan,
            })
        })?;

        Ok(Self {
            kind,
            direction,
            units: units.to_vec(),
            plan,
            layers,
        })
    }

    pub fn kind(&self) -> UnitKind {
        self.kind
    }
    pub fn direction(&self) -> Direction {
        self.direction
    }
    pub fn units(&self) -> &[UnitMetadata] {
        &self.units
    }
    pub fn plan(&self) -> &ResidentPlan {
        &self.plan
    }
    pub fn layers(&self) -> &[ResidentLayer; LAYERS] {
        &self.layers
    }

    /// Bytes uploaded once for all legacy stage records.  Later stage changes
    /// are GPU-local copies; they are not host round trips.
    pub fn initial_host_upload_bytes(&self) -> Result<u64, AdapterError> {
        let mut total_words = 0u64;
        for stage in self.plan.stages() {
            for bucket in &stage.buckets {
                let layout = self.layer_layout(bucket)?;
                let records = u64::from(bucket.count);
                total_words = total_words
                    .checked_add(
                        4u64.checked_add(
                            records
                                .checked_mul(u64::from(layout.row_words))
                                .ok_or(AdapterError::Capacity)?,
                        )
                        .ok_or(AdapterError::Capacity)?,
                    )
                    .ok_or(AdapterError::Capacity)?;
            }
        }
        total_words.checked_mul(4).ok_or(AdapterError::Capacity)
    }

    /// GPU-local payload movement required by the separate legacy buffers.
    pub fn gpu_local_payload_copy_bytes(&self) -> Result<u64, AdapterError> {
        let units = u64::try_from(self.units.len()).map_err(|_| AdapterError::Capacity)?;
        units
            .checked_mul(u64::from(self.kind.bytes()))
            .and_then(|bytes| bytes.checked_mul((LAYERS - 1) as u64))
            .ok_or(AdapterError::Capacity)
    }

    pub fn layer_layout(&self, bucket: &Bucket) -> Result<LegacyLayerLayout, AdapterError> {
        let layer = self
            .layers
            .get(bucket.layer_index as usize)
            .ok_or(AdapterError::InconsistentLayer)?;
        if layer.canonical_id != bucket.canonical_id {
            return Err(AdapterError::InconsistentLayer);
        }
        Ok(layer.layout)
    }

    pub fn stage_layout(&self, stage: &Stage) -> Result<LegacyLayerLayout, AdapterError> {
        let first = stage.buckets.first().ok_or(AdapterError::InvalidLength)?;
        let expected = self.layer_layout(first)?;
        for bucket in &stage.buckets[1..] {
            if self.layer_layout(bucket)? != expected {
                return Err(AdapterError::InconsistentLayer);
            }
        }
        Ok(expected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cse_api::Layer;

    fn sample_metadata() -> UnitMetadata {
        UnitMetadata {
            context: [0x5a; 256],
            layers: core::array::from_fn(|index| Layer {
                layer_index: index as u8,
                wire_id: index as u8 + 1,
                canonical_id: GENUINE_CHAIN8_IDS[index],
            }),
            material_slot: 0xfeed,
        }
    }

    #[test]
    fn genuine_layouts_cover_all_requested_ids_and_both_sizes() {
        for kind in [UnitKind::Network1280, UnitKind::Storage4096] {
            for id in GENUINE_CHAIN8_IDS {
                assert!(
                    LegacyLayerLayout::for_id(kind, id).is_some(),
                    "{kind:?}/{id}"
                );
            }
        }
        assert_eq!(
            LegacyLayerLayout::for_id(UnitKind::Network1280, 169)
                .unwrap()
                .material_words,
            36
        );
        assert_eq!(
            LegacyLayerLayout::for_id(UnitKind::Storage4096, 39)
                .unwrap()
                .material_words,
            4352
        );
    }

    #[test]
    fn adapter_retains_full_metadata_and_reverses_only_schedule() {
        let metadata = sample_metadata();
        let adapter = GenuineResidentAdapter::build(
            UnitKind::Network1280,
            Direction::Decrypt,
            core::slice::from_ref(&metadata),
            UnitKind::Network1280.bytes() as usize,
            1,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(adapter.units()[0].context, metadata.context);
        assert_eq!(adapter.units()[0].layers, metadata.layers);
        assert_eq!(adapter.units()[0].material_slot, metadata.material_slot);
        assert_eq!(adapter.layers()[0].wire_id, metadata.layers[0].wire_id);
        assert_eq!(adapter.plan().stages()[0].layer_index, 7);
        assert_eq!(adapter.gpu_local_payload_copy_bytes().unwrap(), 7 * 1280);
    }

    #[test]
    fn adapter_rejects_authority_tampering_and_unknown_kernel_layout() {
        let mut metadata = sample_metadata();
        metadata.layers[0].wire_id ^= 1;
        assert!(matches!(
            GenuineResidentAdapter::build(
                UnitKind::Network1280,
                Direction::Encrypt,
                core::slice::from_ref(&metadata),
                1280,
                1,
                |_| Err(AccelError::InvalidChainPlan),
            ),
            Err(AdapterError::Metadata(AccelError::InvalidChainPlan))
        ));

        metadata = sample_metadata();
        metadata.layers[0].canonical_id = 255;
        assert!(matches!(
            GenuineResidentAdapter::build(
                UnitKind::Network1280,
                Direction::Encrypt,
                core::slice::from_ref(&metadata),
                1280,
                1,
                |_| Ok(()),
            ),
            Err(AdapterError::MissingMaterialLayout(255))
        ));
    }
}
