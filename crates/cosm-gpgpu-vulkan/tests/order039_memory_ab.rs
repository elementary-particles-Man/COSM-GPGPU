//! ORDER039 A/B: host-visible compute storage versus device-local compute with
//! separate persistent host-visible staging buffers.
//!
//! Both paths use the same genuine public fixture, shader, queue family,
//! dispatch shape, ring depth, and validation scope.  This is an ignored
//! physical test and does not alter the production backend or route secrets.

#[allow(dead_code)]
#[path = "order032_fused_chain.rs"]
mod fused_harness;

use std::path::PathBuf;

#[test]
#[ignore = "requires physical Vulkan device, genuine public fixtures, and tuned persistent SPIR-V"]
fn order039_host_visible_vs_staged_ab() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let shader = root.join(".scratch/order035-genuine-tuned-persistent-wg32.spv");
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
    let unit_filter = std::env::var("COSM_ORDER039_AB_UNIT_BYTES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok());
    let direction_filter = std::env::var("COSM_ORDER039_AB_DIRECTION")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());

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
            println!(
                "ORDER039_AB_BEGIN,unit_bytes={unit_bytes},records_per_batch=32,total_batches=64,ring_depth={ring_depth},dispatch_groups=16,direction={direction_name},queue_family=1"
            );

            unsafe { std::env::set_var("COSM_ORDER038_DIRECTION", direction.to_string()) };
            println!(
                "ORDER039_AB_VARIANT,variant=HOST_VISIBLE_COMPUTE,unit_bytes={unit_bytes},direction={direction_name}"
            );
            unsafe {
                fused_harness::run_async_ring(
                    &fixture, &shader, unit_bytes, 32, 64, ring_depth, 16,
                )
                .unwrap();
            }

            unsafe { std::env::set_var("COSM_ORDER039_DIRECTION", direction.to_string()) };
            println!(
                "ORDER039_AB_VARIANT,variant=DEVICE_LOCAL_STAGED,unit_bytes={unit_bytes},direction={direction_name}"
            );
            unsafe {
                fused_harness::run_staged_async_ring(
                    &fixture, &shader, unit_bytes, 32, 64, ring_depth, 16,
                )
                .unwrap();
            }
            println!(
                "ORDER039_AB_END,unit_bytes={unit_bytes},ring_depth={ring_depth},direction={direction_name},queue_family=1,parity=EXACT"
            );
        }
    }
    unsafe {
        std::env::remove_var("COSM_ORDER039_QUEUE_FAMILY");
        std::env::remove_var("COSM_ORDER038_DIRECTION");
        std::env::remove_var("COSM_ORDER039_DIRECTION");
    }
}
