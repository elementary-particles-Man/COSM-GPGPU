//! ORDER041 physical A/B for cryptographic kernel candidates.
//!
//! Every variant uses the same genuine public fixture, resident ABI, queue
//! family, batch shape, ring depth, and direction.  This is an ignored
//! research test; it does not change backend selection or production routing.

#[allow(dead_code)]
#[path = "order032_fused_chain.rs"]
mod fused_harness;

use std::path::PathBuf;

#[test]
#[ignore = "requires physical Vulkan device, genuine public fixtures, and ORDER041 SPIR-V assets"]
fn order041_cryptographic_kernel_ab() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let baseline = root.join(".scratch/order035-genuine-tuned-persistent-wg32.spv");
    let candidates = [
        (
            "ID39_PARITY_BROADCAST_ID164_UNROLL",
            root.join(".scratch/order041/id39-parity-id164-unroll.spv"),
        ),
        (
            "ID39_NATIVE64_OUTPUT",
            root.join(".scratch/order041/native64-output.spv"),
        ),
        (
            "ID39_NATIVE64_PARITY_ID164_UNROLL",
            root.join(".scratch/order041/native64-parity-unroll.spv"),
        ),
        (
            "ID164_FIXED_1280",
            root.join(".scratch/order041/id164-fixed-1280.spv"),
        ),
        (
            "ID164_FIXED_4096",
            root.join(".scratch/order041/id164-fixed-4096.spv"),
        ),
        (
            "ID39_PARITY_ID164_FIXED_1280",
            root.join(".scratch/order041/parity-fixed-1280.spv"),
        ),
        (
            "ID39_PARITY_ID164_FIXED_4096",
            root.join(".scratch/order041/parity-fixed-4096.spv"),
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
    let unit_filter = std::env::var("COSM_ORDER041_UNIT_BYTES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok());
    let direction_filter = std::env::var("COSM_ORDER041_DIRECTION")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());
    let variant_filter = std::env::var("COSM_ORDER041_VARIANT").ok();
    let include_failed_native64 =
        std::env::var_os("COSM_ORDER041_INCLUDE_FAILED_NATIVE64").is_some();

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
                "ORDER041_AB_BEGIN,unit_bytes={unit_bytes},records_per_batch=32,total_batches=64,ring_depth={ring_depth},dispatch_groups=16,direction={direction_name},queue_family=1"
            );
            for (name, shader) in std::iter::once(("BASELINE_ORDER040", baseline.clone()))
                .chain(candidates.iter().map(|(name, path)| (*name, path.clone())))
            {
                if name.contains("NATIVE64") && !include_failed_native64 {
                    continue;
                }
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
                println!(
                    "ORDER041_AB_VARIANT,variant={name},unit_bytes={unit_bytes},direction={direction_name},shader={}",
                    shader.display()
                );
                unsafe {
                    fused_harness::run_async_ring(
                        &fixture, &shader, unit_bytes, 32, 64, ring_depth, 16,
                    )
                    .unwrap();
                }
            }
            println!(
                "ORDER041_AB_END,unit_bytes={unit_bytes},direction={direction_name},parity=EXACT"
            );
        }
    }
    unsafe {
        std::env::remove_var("COSM_ORDER039_QUEUE_FAMILY");
        std::env::remove_var("COSM_ORDER038_DIRECTION");
    }
}
