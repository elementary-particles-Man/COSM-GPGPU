//! ORDER042 physical A/B for cryptographic dependency reformulation.
//!
//! Every variant uses the same genuine public fixture, resident ABI, queue
//! family, batch shape, ring depth, and direction.

#[allow(dead_code)]
#[path = "order032_fused_chain.rs"]
mod fused_harness;

use std::path::PathBuf;

#[test]
#[ignore = "requires physical Vulkan device, genuine public fixtures, and ORDER042 SPIR-V assets"]
fn order042_cryptographic_dependency_ab() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let baseline = root.join(".scratch/order035-genuine-tuned-persistent-wg32.spv");
    let candidates = [
        (
            "THREEFISH_NATIVE64_FIXED",
            root.join(".scratch/order042/native64-fixed.spv"),
        ),
        (
            "THREEFISH_NATIVE64_FULL",
            root.join(".scratch/order042/native64-full.spv"),
        ),
        (
            "HKDF_PRECOMPUTED_1280",
            root.join(".scratch/order042/hkdf-precomputed-1280.spv"),
        ),
        (
            "HKDF_PRECOMPUTED_4096",
            root.join(".scratch/order042/hkdf-precomputed-4096.spv"),
        ),
        (
            "COMBINED_ORDER042_1280",
            root.join(".scratch/order042/combined-1280.spv"),
        ),
        (
            "COMBINED_ORDER042_4096",
            root.join(".scratch/order042/combined-4096.spv"),
        ),
    ];
    let cases = [
        (
            1280usize,
            root.join(".scratch/ri-023-fixtures/genuine_1280_023.fixture"),
            2usize,
        ),
        (
            4096usize,
            root.join(".scratch/ri-023-fixtures/genuine_4096_023.fixture"),
            4usize,
        ),
    ];
    let unit_filter = std::env::var("COSM_ORDER042_UNIT_BYTES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok());
    let direction_filter = std::env::var("COSM_ORDER042_DIRECTION")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());
    let variant_filter = std::env::var("COSM_ORDER042_VARIANT").ok();
    let records_per_batch = std::env::var("COSM_ORDER042_RECORDS_PER_BATCH")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(32);
    let total_batches = std::env::var("COSM_ORDER042_TOTAL_BATCHES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(64);
    let dispatch_groups = std::env::var("COSM_ORDER042_DISPATCH_GROUPS")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(16);

    unsafe { std::env::set_var("COSM_ORDER039_QUEUE_FAMILY", "1") };
    for (unit_bytes, fixture, ring_depth) in cases {
        if unit_filter.is_some_and(|wanted| wanted != unit_bytes) {
            continue;
        }
        for direction in [0u32, 1u32] {
            if direction_filter.is_some_and(|wanted| wanted != direction) {
                continue;
            }
            let direction_name = if direction == 0 { "ENCRYPT" } else { "DECRYPT" };
            unsafe { std::env::set_var("COSM_ORDER038_DIRECTION", direction.to_string()) };
            println!(
                "ORDER042_AB_BEGIN,unit_bytes={unit_bytes},records_per_batch={records_per_batch},total_batches={total_batches},ring_depth={ring_depth},dispatch_groups={dispatch_groups},direction={direction_name},queue_family=1"
            );
            for (name, shader) in std::iter::once(("BASELINE_ORDER040", baseline.clone()))
                .chain(candidates.iter().map(|(name, path)| (*name, path.clone())))
            {
                if (name.ends_with("_1280") && unit_bytes != 1280)
                    || (name.ends_with("_4096") && unit_bytes != 4096)
                {
                    continue;
                }
                if variant_filter
                    .as_deref()
                    .is_some_and(|wanted| !wanted.split(',').any(|candidate| candidate == name))
                {
                    continue;
                }
                if !shader.exists() {
                    continue;
                }
                println!(
                    "ORDER042_AB_VARIANT,variant={name},unit_bytes={unit_bytes},direction={direction_name},shader={}",
                    shader.display()
                );
                unsafe {
                    fused_harness::run_async_ring(
                        &fixture,
                        &shader,
                        unit_bytes,
                        records_per_batch,
                        total_batches,
                        ring_depth,
                        dispatch_groups,
                    )
                    .unwrap();
                }
            }
            println!(
                "ORDER042_AB_END,unit_bytes={unit_bytes},direction={direction_name},parity=EXACT"
            );
        }
    }
    unsafe {
        std::env::remove_var("COSM_ORDER039_QUEUE_FAMILY");
        std::env::remove_var("COSM_ORDER038_DIRECTION");
    }
}
