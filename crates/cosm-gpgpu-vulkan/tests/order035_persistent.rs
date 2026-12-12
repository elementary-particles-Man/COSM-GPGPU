//! ORDER035 bounded-persistent genuine CSE candidate.
//!
//! This test uses the public genuine Mail-derived fixtures and the existing
//! verified harness. It varies the number of resident workgroups while the
//! shader performs a finite workgroup-stride loop. It does not modify the
//! production protected route or admit secret material.

#[path = "order032_fused_chain.rs"]
mod fused_harness;

#[test]
#[ignore = "physical bounded-persistent genuine CSE sweep"]
fn order035_bounded_persistent_genuine_cse_sweep() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture_1280 = root.join(".scratch/ri-023-fixtures/genuine_1280_023.fixture");
    let fixture_4096 = root.join(".scratch/ri-023-fixtures/genuine_4096_023.fixture");
    let shaders = [
        (32u32, root.join(".scratch/order035-genuine-persistent-wg32.spv")),
        (64u32, root.join(".scratch/order035-genuine-persistent-wg64.spv")),
    ];
    let active_workgroups = [16usize, 32, 64, 128, 256, 512];

    for (_wg, shader) in shaders {
        for (unit_bytes, fixture) in [(1280usize, &fixture_1280), (4096usize, &fixture_4096)] {
            for &dispatch_groups in &active_workgroups {
                unsafe {
                    std::env::set_var(
                        "COSM_ORDER035_DISPATCH_GROUPS",
                        dispatch_groups.to_string(),
                    );
                }
                println!(
                    "ORDER035_PERSISTENT_BEGIN,unit_bytes={unit_bytes},dispatch_groups={dispatch_groups},shader={}",
                    shader.display()
                );
                let result = unsafe {
                    fused_harness::run_repeated_saturation(
                        fixture,
                        &shader,
                        unit_bytes,
                        512,
                    )
                };
                unsafe { std::env::remove_var("COSM_ORDER035_DISPATCH_GROUPS") };
                result.unwrap();
                println!(
                    "ORDER035_PERSISTENT_END,unit_bytes={unit_bytes},dispatch_groups={dispatch_groups},parity=EXACT"
                );
            }
        }
    }
}

#[test]
#[ignore = "physical tuned bounded-persistent genuine CSE sweep"]
fn order035_tuned_bounded_persistent_genuine_cse_sweep() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture_1280 = root.join(".scratch/ri-023-fixtures/genuine_1280_023.fixture");
    let fixture_4096 = root.join(".scratch/ri-023-fixtures/genuine_4096_023.fixture");
    let shaders = [
        (32u32, root.join(".scratch/order035-genuine-tuned-persistent-wg32.spv")),
        (64u32, root.join(".scratch/order035-genuine-tuned-persistent-wg64.spv")),
    ];
    let active_workgroups = [128usize, 256, 512];

    for (_wg, shader) in shaders {
        for (unit_bytes, fixture) in [(1280usize, &fixture_1280), (4096usize, &fixture_4096)] {
            for &dispatch_groups in &active_workgroups {
                unsafe {
                    std::env::set_var(
                        "COSM_ORDER035_DISPATCH_GROUPS",
                        dispatch_groups.to_string(),
                    );
                }
                println!(
                    "ORDER035_TUNED_PERSISTENT_BEGIN,unit_bytes={unit_bytes},dispatch_groups={dispatch_groups},shader={}",
                    shader.display()
                );
                let result = unsafe {
                    fused_harness::run_repeated_saturation(
                        fixture,
                        &shader,
                        unit_bytes,
                        512,
                    )
                };
                unsafe { std::env::remove_var("COSM_ORDER035_DISPATCH_GROUPS") };
                result.unwrap();
                println!(
                    "ORDER035_TUNED_PERSISTENT_END,unit_bytes={unit_bytes},dispatch_groups={dispatch_groups},parity=EXACT"
                );
            }
        }
    }
}

#[test]
#[ignore = "physical tuned persistent steady-state genuine CSE sweep"]
fn order035_tuned_persistent_steady_state_sweep() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture_1280 = root.join(".scratch/ri-023-fixtures/genuine_1280_023.fixture");
    let fixture_4096 = root.join(".scratch/ri-023-fixtures/genuine_4096_023.fixture");
    let shader = root.join(".scratch/order035-genuine-tuned-persistent-wg32.spv");

    for count in [1024usize, 2048, 4096, 8192] {
        for &dispatch_groups in &[256usize, 512] {
            unsafe {
                std::env::set_var(
                    "COSM_ORDER035_DISPATCH_GROUPS",
                    dispatch_groups.to_string(),
                );
            }
            println!(
                "ORDER035_STEADY_BEGIN,unit_bytes=1280,count={count},dispatch_groups={dispatch_groups},shader={}",
                shader.display()
            );
            let result = unsafe {
                fused_harness::run_repeated_saturation(
                    &fixture_1280,
                    &shader,
                    1280,
                    count,
                )
            };
            unsafe { std::env::remove_var("COSM_ORDER035_DISPATCH_GROUPS") };
            result.unwrap();
            println!(
                "ORDER035_STEADY_END,unit_bytes=1280,count={count},dispatch_groups={dispatch_groups},parity=EXACT"
            );
        }
    }
    for count in [1024usize, 2048, 3072, 3584] {
        for &dispatch_groups in &[512usize, 1024] {
            unsafe {
                std::env::set_var(
                    "COSM_ORDER035_DISPATCH_GROUPS",
                    dispatch_groups.to_string(),
                );
            }
            println!(
                "ORDER035_STEADY_BEGIN,unit_bytes=4096,count={count},dispatch_groups={dispatch_groups},shader={}",
                shader.display()
            );
            let result = unsafe {
                fused_harness::run_repeated_saturation(
                    &fixture_4096,
                    &shader,
                    4096,
                    count,
                )
            };
            unsafe { std::env::remove_var("COSM_ORDER035_DISPATCH_GROUPS") };
            result.unwrap();
            println!(
                "ORDER035_STEADY_END,unit_bytes=4096,count={count},dispatch_groups={dispatch_groups},parity=EXACT"
            );
        }
    }
}
