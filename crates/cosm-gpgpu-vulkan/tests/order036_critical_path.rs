//! ORDER036 genuine-CSE critical-path and concurrency measurements.
//!
//! The monolithic and persistent shaders use the same public genuine CSE
//! storage-buffer ABI.  This test only exercises isolated public fixtures; it
//! does not select a production backend or route protected material.

#[path = "order032_fused_chain.rs"]
mod fused_harness;

use std::path::PathBuf;
use std::sync::{atomic::{AtomicBool, Ordering}, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

fn cpu_stat() -> Option<(u64, u64)> {
    let contents = std::fs::read_to_string("/proc/stat").ok()?;
    let line = contents
        .lines()
        .find(|line| line.starts_with("cpu "))?;
    let mut fields = line.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let values = fields
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let total = values.iter().copied().sum::<u64>();
    let idle = values.get(3).copied().unwrap_or(0) + values.get(4).copied().unwrap_or(0);
    Some((total, idle))
}

fn gpu_busy_percent() -> Option<u64> {
    [
        "/sys/class/drm/card0/device/gpu_busy_percent",
        "/sys/class/drm/renderD128/device/gpu_busy_percent",
    ]
    .into_iter()
    .find_map(|path| std::fs::read_to_string(path).ok()?.trim().parse().ok())
}

fn start_resource_sampler() -> (Arc<AtomicBool>, JoinHandle<()>) {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        let mut previous = cpu_stat();
        while !thread_stop.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(20));
            let current = cpu_stat();
            let cpu_percent = match (previous, current) {
                (Some((old_total, old_idle)), Some((new_total, new_idle)))
                    if new_total > old_total && new_idle >= old_idle =>
                {
                    let total_delta = new_total - old_total;
                    let busy_delta = total_delta.saturating_sub(new_idle - old_idle);
                    Some(100.0 * busy_delta as f64 / total_delta as f64)
                }
                _ => None,
            };
            previous = current;
            if let Some(gpu_busy) = gpu_busy_percent() {
                println!(
                    "ORDER036_RESOURCE_SAMPLE,gpu_busy_percent={gpu_busy},cpu_util_percent={}",
                    cpu_percent
                        .map(|value| format!("{value:.3}"))
                        .unwrap_or_else(|| "UNKNOWN".to_owned())
                );
            }
        }
    });
    (stop, handle)
}

fn set_dispatch_groups(value: Option<usize>) {
    unsafe {
        match value {
            Some(groups) => std::env::set_var("COSM_ORDER035_DISPATCH_GROUPS", groups.to_string()),
            None => std::env::remove_var("COSM_ORDER035_DISPATCH_GROUPS"),
        }
    }
}

#[test]
#[ignore = "requires physical Vulkan device, genuine public fixtures, and ORDER032/ORDER035 SPIR-V"]
fn order036_genuine_single_latency_and_concurrency() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture_1280 = root.join(".scratch/ri-023-fixtures/genuine_1280_023.fixture");
    let fixture_4096 = root.join(".scratch/ri-023-fixtures/genuine_4096_023.fixture");
    let monolithic = root.join(".scratch/order032/cse_genuine_chain8_wg32.spv");
    let persistent = root.join(".scratch/order035-genuine-persistent-wg32.spv");
    let tuned_persistent = root.join(".scratch/order035-genuine-tuned-persistent-wg32.spv");
    let (stop, sampler) = start_resource_sampler();

    for (unit_bytes, fixture) in [(1280usize, fixture_1280), (4096usize, fixture_4096)] {
        println!(
            "ORDER036_SINGLE_BEGIN,unit_bytes={unit_bytes},variant=MONOLITHIC,groups=1"
        );
        set_dispatch_groups(None);
        unsafe {
            fused_harness::run_repeated_saturation(&fixture, &monolithic, unit_bytes, 1)
                .unwrap();
        }
        println!(
            "ORDER036_SINGLE_END,unit_bytes={unit_bytes},variant=MONOLITHIC,parity=EXACT"
        );

        println!(
            "ORDER036_SINGLE_BEGIN,unit_bytes={unit_bytes},variant=BOUNDED_PERSISTENT,groups=1"
        );
        set_dispatch_groups(Some(1));
        unsafe {
            fused_harness::run_repeated_saturation(&fixture, &persistent, unit_bytes, 1)
                .unwrap();
        }
        println!(
            "ORDER036_SINGLE_END,unit_bytes={unit_bytes},variant=BOUNDED_PERSISTENT,parity=EXACT"
        );

        for count in [16usize, 64, 128, 256] {
            let groups = count.min(128);
            println!(
                "ORDER036_CONCURRENCY_BEGIN,unit_bytes={unit_bytes},count={count},dispatch_groups={groups},variant=TUNED_BOUNDED_PERSISTENT"
            );
            set_dispatch_groups(Some(groups));
            unsafe {
                fused_harness::run_repeated_saturation(
                    &fixture,
                    &tuned_persistent,
                    unit_bytes,
                    count,
                )
                .unwrap();
            }
            println!(
                "ORDER036_CONCURRENCY_END,unit_bytes={unit_bytes},count={count},dispatch_groups={groups},parity=EXACT"
            );
        }
    }

    set_dispatch_groups(None);
    stop.store(true, Ordering::Relaxed);
    sampler.join().unwrap();
}
