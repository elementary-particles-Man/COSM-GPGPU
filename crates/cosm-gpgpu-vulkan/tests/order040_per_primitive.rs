//! ORDER040 repeated per-layer physical distribution measurement.
//!
//! This reuses the existing exact eight-pipeline resident recorder and public
//! genuine fixtures.  It is a physical test only; no production route or
//! shader ABI is changed.

#[allow(dead_code)]
#[path = "order031_genuine_resident.rs"]
mod resident_harness;

use std::path::PathBuf;

#[test]
#[ignore = "requires physical Vulkan device, genuine public fixtures, and eight explicit SPIR-V assets"]
fn order040_per_primitive_distribution() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture_1280 = root.join(".scratch/ri-023-fixtures/genuine_1280_023.fixture");
    let fixture_4096 = root.join(".scratch/ri-023-fixtures/genuine_4096_023.fixture");
    let repetitions = std::env::var("COSM_ORDER040_REPETITIONS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(5);
    let unit_filter = std::env::var("COSM_ORDER040_UNIT_BYTES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok());
    let queue_family = std::env::var("COSM_ORDER040_QUEUE_FAMILY").unwrap_or_else(|_| "1".into());
    unsafe { std::env::set_var("COSM_ORDER040_QUEUE_FAMILY", queue_family) };
    for (unit_bytes, fixture) in [(1280usize, fixture_1280), (4096usize, fixture_4096)] {
        if unit_filter.is_some_and(|wanted| wanted != unit_bytes) {
            continue;
        }
        unsafe {
            resident_harness::run_order040_distribution(
                &root,
                &fixture,
                unit_bytes,
                512,
                repetitions,
            )
            .unwrap();
        }
    }
    unsafe { std::env::remove_var("COSM_ORDER040_QUEUE_FAMILY") };
}
