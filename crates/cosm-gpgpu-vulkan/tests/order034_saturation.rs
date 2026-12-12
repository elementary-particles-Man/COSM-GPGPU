//! ORDER034 physical saturation sweep for independent genuine CSE records.
//!
//! This is an ignored public-fixture benchmark. It repeats already verified
//! Mail-derived records only to vary independent batch width; it does not
//! create a production route, select a chain, or admit protected material.

#[path = "order032_fused_chain.rs"]
mod fused_harness;

#[test]
#[ignore = "physical Vulkan saturation sweep"]
fn order034_physical_saturation_sweep() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture_1280 = root.join(".scratch/ri-023-fixtures/genuine_1280_023.fixture");
    let fixture_4096 = root.join(".scratch/ri-023-fixtures/genuine_4096_023.fixture");
    let shader = root.join(".scratch/order033-threefish-tuned-wg32.spv");

    for count in [1024usize, 2048, 4096, 8192] {
        unsafe {
            fused_harness::run_repeated_saturation(
                &fixture_1280,
                &shader,
                1280,
                count,
            )
            .unwrap();
        }
    }
    for count in [1024usize, 2048, 3072, 3584] {
        unsafe {
            fused_harness::run_repeated_saturation(
                &fixture_4096,
                &shader,
                4096,
                count,
            )
            .unwrap();
        }
    }
}
