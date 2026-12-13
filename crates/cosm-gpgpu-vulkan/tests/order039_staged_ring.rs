//! ORDER039 explicit device-local compute and host-visible staging path.
//!
//! This is a physical test only.  It preserves the existing verified shader
//! ABI and uses the genuine public Mail-derived fixture; it does not route
//! production secrets or alter the production Vulkan backend.

#[allow(dead_code)]
#[path = "order032_fused_chain.rs"]
mod fused_harness;

use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

fn cpu_snapshot() -> Vec<(String, u64, u64)> {
    let contents = match std::fs::read_to_string("/proc/stat") {
        Ok(contents) => contents,
        Err(_) => return Vec::new(),
    };
    contents
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let name = fields.next()?;
            if name != "cpu"
                && !name
                    .strip_prefix("cpu")?
                    .chars()
                    .all(|c| c.is_ascii_digit())
            {
                return None;
            }
            let values = fields
                .map(str::parse::<u64>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            let total = values.iter().copied().sum::<u64>();
            let idle = values.get(3).copied().unwrap_or(0) + values.get(4).copied().unwrap_or(0);
            Some((name.to_owned(), total, idle))
        })
        .collect()
}

fn gpu_busy_percent() -> Option<u64> {
    [
        "/sys/class/drm/card0/device/gpu_busy_percent",
        "/sys/class/drm/renderD128/device/gpu_busy_percent",
    ]
    .into_iter()
    .find_map(|path| std::fs::read_to_string(path).ok()?.trim().parse().ok())
}

fn start_sampler() -> (Arc<AtomicBool>, JoinHandle<()>) {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        let mut previous = cpu_snapshot();
        while !thread_stop.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(50));
            let current = cpu_snapshot();
            let mut aggregate = None;
            let mut active_cores = 0usize;
            let mut max_core = 0.0f64;
            for (name, old_total, old_idle) in &previous {
                let Some((_, new_total, new_idle)) = current
                    .iter()
                    .find(|(current_name, _, _)| current_name == name)
                else {
                    continue;
                };
                if *new_total <= *old_total || *new_idle < *old_idle {
                    continue;
                }
                let total_delta = new_total - old_total;
                let busy_delta = total_delta.saturating_sub(new_idle - old_idle);
                let percent = 100.0 * busy_delta as f64 / total_delta as f64;
                if name == "cpu" {
                    aggregate = Some(percent);
                } else {
                    if percent >= 50.0 {
                        active_cores += 1;
                    }
                    max_core = max_core.max(percent);
                }
            }
            previous = current;
            println!(
                "ORDER039_RESOURCE_SAMPLE,gpu_busy_percent={},cpu_aggregate_percent={},cpu_active_core_count={active_cores},cpu_max_core_percent={max_core:.3}",
                gpu_busy_percent()
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "UNKNOWN".to_owned()),
                aggregate
                    .map(|value| format!("{value:.3}"))
                    .unwrap_or_else(|| "UNKNOWN".to_owned()),
            );
        }
    });
    (stop, handle)
}

#[test]
#[ignore = "requires physical Vulkan device, genuine public fixtures, and tuned persistent SPIR-V"]
fn order039_staged_ring_genuine_backlog() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture_1280 = root.join(".scratch/ri-023-fixtures/genuine_1280_023.fixture");
    let fixture_4096 = root.join(".scratch/ri-023-fixtures/genuine_4096_023.fixture");
    let shader = root.join(".scratch/order035-genuine-tuned-persistent-wg32.spv");
    let ring_depths = [2usize, 4, 8, 16];
    let unit_filter = std::env::var("COSM_ORDER039_UNIT_BYTES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok());
    let ring_filter = std::env::var("COSM_ORDER039_RING_DEPTH")
        .ok()
        .and_then(|value| value.parse::<usize>().ok());
    let direction_filter = std::env::var("COSM_ORDER039_DIRECTION")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());
    let (stop, sampler) = start_sampler();

    for (unit_bytes, fixture) in [(1280usize, fixture_1280), (4096usize, fixture_4096)] {
        if unit_filter.is_some_and(|wanted| wanted != unit_bytes) {
            continue;
        }
        for ring_depth in ring_depths {
            if ring_filter.is_some_and(|wanted| wanted != ring_depth) {
                continue;
            }
            for direction in [0u32, 1u32] {
                if direction_filter.is_some_and(|wanted| wanted != direction) {
                    continue;
                }
                unsafe { std::env::set_var("COSM_ORDER039_DIRECTION", direction.to_string()) };
                println!(
                    "ORDER039_BEGIN,unit_bytes={unit_bytes},records_per_batch=32,total_batches=64,ring_depth={ring_depth},dispatch_groups=16,direction={}",
                    if direction == 0 { "ENCRYPT" } else { "DECRYPT" }
                );
                unsafe {
                    fused_harness::run_staged_async_ring(
                        &fixture, &shader, unit_bytes, 32, 64, ring_depth, 16,
                    )
                    .unwrap();
                }
                println!(
                    "ORDER039_END,unit_bytes={unit_bytes},ring_depth={ring_depth},direction={},parity=EXACT",
                    if direction == 0 { "ENCRYPT" } else { "DECRYPT" }
                );
            }
        }
    }
    unsafe { std::env::remove_var("COSM_ORDER039_DIRECTION") };
    stop.store(true, Ordering::Relaxed);
    sampler.join().unwrap();
}
