//! ORDER046-ADDENDUM-01 physical A/B: synchronous vs decoupled readback.

#[allow(dead_code)]
#[path = "order032_fused_chain.rs"]
mod fused_harness;

use std::path::PathBuf;

#[test]
#[ignore = "requires physical Vulkan device and genuine public fixtures"]
fn order046_decoupled_readback_ab() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let shader_1280 = root.join(".scratch/order044/hkdf-precomputed-1280.spv");
    let shader_4096 = root.join(".scratch/order044/hkdf-precomputed-4096.spv");
    let cases = [
        (1280usize, root.join(".scratch/ri-023-fixtures/genuine_1280_023.fixture"), &shader_1280),
        (4096usize, root.join(".scratch/ri-023-fixtures/genuine_4096_023.fixture"), &shader_4096),
    ];

    unsafe { std::env::set_var("COSM_ORDER039_QUEUE_FAMILY", "1") };
    for (unit_bytes, fixture, shader) in cases {
        for groups in [512u32, 1024u32] {
            let ring_depth = if unit_bytes == 4096 && groups == 1024 {
                // 3 * 70,500,368 = 211,501,104 bytes <= 256 MiB contract.
                3usize
            } else {
                4usize
            };
            let records_per_batch = groups as usize;
            let total_batches = if unit_bytes == 1280 { 8 } else { 4 };
            for direction in [0u32, 1u32] {
                unsafe { std::env::set_var("COSM_ORDER038_DIRECTION", direction.to_string()) };
                println!("ORDER046_AB,mode=SYNC_RING,unit_bytes={unit_bytes},groups={groups},dir={direction}");
                unsafe {
                    fused_harness::run_async_ring(
                        &fixture,
                        shader,
                        unit_bytes,
                        records_per_batch,
                        total_batches,
                        ring_depth,
                        groups,
                    )
                    .unwrap();
                }
                println!("ORDER046_AB,mode=DECOUPLED_RING,unit_bytes={unit_bytes},groups={groups},dir={direction}");
                unsafe {
                    std::env::set_var("COSM_ORDER046_DECOUPLED", "1");
                    fused_harness::run_async_ring(
                        &fixture,
                        shader,
                        unit_bytes,
                        records_per_batch,
                        total_batches,
                        ring_depth,
                        groups,
                    )
                    .unwrap();
                    std::env::remove_var("COSM_ORDER046_DECOUPLED");
                }
            }
        }
    }
    unsafe {
        std::env::remove_var("COSM_ORDER039_QUEUE_FAMILY");
        std::env::remove_var("COSM_ORDER038_DIRECTION");
    }
}
