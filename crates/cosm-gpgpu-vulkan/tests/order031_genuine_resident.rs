//! ORDER 031 physical harness for the existing one-storage-buffer CSE shaders.
//!
//! This is an ignored, explicit-path test.  It owns only test resources and
//! calls the library's resident recorder; it is not a production CSE route.

use ash::{vk, Device, Entry, Instance};
use cosm_gpgpu_core::genuine_resident::{
    GenuineResidentAdapter, LegacyLayerLayout, GENUINE_CHAIN8_IDS,
};
use cosm_gpgpu_core::resident_chain::{Direction, ResidentPlan, UnitKind, UnitPlan, LAYERS};
use cosm_gpgpu_vulkan::resident_chain::{
    record_legacy_with_timestamps, LegacyBoundDispatch, LegacyPayloadCopy,
};
use std::ffi::CString;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Instant;

const IDS: [u8; LAYERS] = GENUINE_CHAIN8_IDS;

struct Record {
    material: Vec<u8>,
    plain: Vec<u8>,
    cipher: Vec<u8>,
}

struct Group {
    unit_bytes: usize,
    records: Vec<Record>,
}

struct GpuBuffer {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    size: vk::DeviceSize,
}

impl GpuBuffer {
    unsafe fn destroy(self, device: &Device) {
        device.destroy_buffer(self.buffer, None);
        device.free_memory(self.memory, None);
    }
}

fn hex(s: &str) -> Vec<u8> {
    assert!(s.len() % 2 == 0 && s.is_ascii());
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn parse_fixture(path: &Path, wanted_bytes: usize) -> Vec<Group> {
    let text = std::fs::read_to_string(path).unwrap();
    let mut lines = text.lines();
    let mut groups = Vec::new();
    while let Some(header) = lines.next() {
        if header.trim().is_empty() {
            continue;
        }
        let fields: Vec<usize> = header
            .split_whitespace()
            .map(|field| field.parse().unwrap())
            .collect();
        assert_eq!(fields.len(), 4);
        assert_eq!(fields[0], 880);
        assert_eq!(fields[1], 8);
        let unit_bytes = fields[2];
        let count = fields[3];
        let records = (0..count)
            .map(|_| {
                let fields: Vec<_> = lines.next().unwrap().split_whitespace().collect();
                assert_eq!(fields.len(), 3);
                Record {
                    material: hex(fields[0]),
                    plain: hex(fields[1]),
                    cipher: hex(fields[2]),
                }
            })
            .collect();
        if unit_bytes == wanted_bytes {
            groups.push(Group {
                unit_bytes,
                records,
            });
        }
    }
    assert!(!groups.is_empty(), "fixture has no requested unit size");
    groups
}

fn shader_path(root: &Path, id: u8) -> PathBuf {
    let relative = match id {
        30 => ".scratch/ft04-shake/cse_layer_coop_wg32.spv",
        220 => ".scratch/ft04-hkdf/cse_aes256_wg32.spv",
        179 => ".scratch/ft04-scrub/cse_aes_ctr_wg32.spv",
        164 => ".scratch/ft04-hkdf/cse_sha3_lane_wg32.spv",
        39 => ".scratch/ft04-cat19/cse_id39_wg32.spv",
        123 => ".scratch/ft04-cat18/cse_sha256_hkdf_wg32.spv",
        135 => ".scratch/ft04-cat19/cse_id135_wg32.spv",
        169 => ".scratch/ft04-hkdf/cse_ecc_sub32.spv",
        _ => panic!("unexpected CSE id {id}"),
    };
    root.join(relative)
}

fn primitive_rate(id: u8) -> u32 {
    match id {
        30 | 220 | 179 => 16u32.max(match id {
            30 => 168,
            _ => 16,
        }),
        164 => 72,
        39 | 123 => 64,
        135 => 16,
        169 => 32,
        _ => unreachable!(),
    }
}

fn stage_bytes(
    stage: usize,
    logical_layer: usize,
    direction: Direction,
    records: &[Record],
    unit_bytes: usize,
    material_ranges: &[(usize, usize)],
) -> Vec<u8> {
    let id = IDS[logical_layer];
    let (material_start, material_len) = material_ranges[logical_layer];
    let mut out = Vec::new();
    out.extend_from_slice(&(records.len() as u32).to_le_bytes());
    out.extend_from_slice(&(unit_bytes as u32).to_le_bytes());
    out.extend_from_slice(&primitive_rate(id).to_le_bytes());
    out.extend_from_slice(&(matches!(direction, Direction::Decrypt) as u32).to_le_bytes());
    for record in records {
        out.extend_from_slice(&record.material[material_start..material_start + material_len]);
        let payload: &[u8] = if stage == 0 {
            match direction {
                Direction::Encrypt => record.plain.as_slice(),
                Direction::Decrypt => record.cipher.as_slice(),
            }
        } else {
            &[]
        };
        if payload.is_empty() {
            out.resize(out.len() + unit_bytes, 0);
        } else {
            out.extend_from_slice(payload);
        }
    }
    out
}

fn memory_type(
    instance: &Instance,
    physical_device: vk::PhysicalDevice,
    requirements: vk::MemoryRequirements,
) -> u32 {
    let props = unsafe { instance.get_physical_device_memory_properties(physical_device) };
    let required = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
    (0..props.memory_type_count)
        .find(|&index| {
            (requirements.memory_type_bits & (1 << index)) != 0
                && props.memory_types[index as usize]
                    .property_flags
                    .contains(required)
        })
        .expect("host-visible coherent Vulkan memory")
}

unsafe fn create_buffer(
    instance: &Instance,
    device: &Device,
    physical_device: vk::PhysicalDevice,
    bytes: &[u8],
) -> GpuBuffer {
    assert_eq!(bytes.len() % 4, 0);
    let info = vk::BufferCreateInfo::builder()
        .size(bytes.len() as u64)
        .usage(
            vk::BufferUsageFlags::STORAGE_BUFFER
                | vk::BufferUsageFlags::TRANSFER_SRC
                | vk::BufferUsageFlags::TRANSFER_DST,
        )
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let buffer = device.create_buffer(&info, None).unwrap();
    let requirements = device.get_buffer_memory_requirements(buffer);
    let allocation = vk::MemoryAllocateInfo::builder()
        .allocation_size(requirements.size)
        .memory_type_index(memory_type(instance, physical_device, requirements));
    let memory = device.allocate_memory(&allocation, None).unwrap();
    device.bind_buffer_memory(buffer, memory, 0).unwrap();
    let mapped = device
        .map_memory(memory, 0, bytes.len() as u64, vk::MemoryMapFlags::empty())
        .unwrap();
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), mapped.cast(), bytes.len());
    device.unmap_memory(memory);
    GpuBuffer {
        buffer,
        memory,
        size: bytes.len() as u64,
    }
}

unsafe fn read_buffer(device: &Device, buffer: &GpuBuffer) -> Vec<u8> {
    let mapped = device
        .map_memory(buffer.memory, 0, buffer.size, vk::MemoryMapFlags::empty())
        .unwrap();
    let mut out = vec![0u8; buffer.size as usize];
    std::ptr::copy_nonoverlapping(mapped.cast_const().cast(), out.as_mut_ptr(), out.len());
    device.unmap_memory(buffer.memory);
    out
}

fn units_for_count(count: usize) -> Vec<UnitPlan> {
    (0..count)
        .map(|_| UnitPlan { canonical_ids: IDS })
        .collect()
}

fn material_ranges(unit_bytes: usize, material_len: usize) -> Vec<(usize, usize)> {
    let kind = if unit_bytes == 1280 {
        UnitKind::Network1280
    } else {
        UnitKind::Storage4096
    };
    let mut offset = 0usize;
    let ranges = IDS
        .iter()
        .map(|&id| {
            let words = LegacyLayerLayout::for_id(kind, id).unwrap().material_words as usize;
            let range = (offset, words * 4);
            offset += words * 4;
            range
        })
        .collect::<Vec<_>>();
    assert_eq!(offset, material_len);
    ranges
}

unsafe fn run_group(
    root: &Path,
    group: &Group,
    direction: Direction,
) -> Result<(), Box<dyn std::error::Error>> {
    let count = group.records.len();
    let kind = if group.unit_bytes == 1280 {
        UnitKind::Network1280
    } else {
        UnitKind::Storage4096
    };
    let metadata = cosm_gpgpu_core::cse_api::UnitMetadata {
        context: [0x5a; 256],
        layers: std::array::from_fn(|index| cosm_gpgpu_core::cse_api::Layer {
            layer_index: index as u8,
            wire_id: index as u8 + 1,
            canonical_id: IDS[index],
        }),
        material_slot: 0xfeed,
    };
    let adapter = GenuineResidentAdapter::build(
        kind,
        direction,
        &vec![metadata; count],
        count * group.unit_bytes,
        count as u32,
        |_| Ok(()),
    )
    .unwrap();
    let plan = ResidentPlan::build(kind, direction, &units_for_count(count), count as u32).unwrap();
    let material_ranges = material_ranges(group.unit_bytes, group.records[0].material.len());
    let host_bytes = adapter.initial_host_upload_bytes().unwrap();
    assert_eq!(
        host_bytes as usize,
        (0..LAYERS)
            .map(|stage| {
                let (_, material_len) = material_ranges[stage];
                16 + (material_len + group.unit_bytes) * count
            })
            .sum::<usize>()
    );

    let entry = Entry::load()?;
    let app_name = CString::new("cosm-order031")?;
    let engine_name = CString::new("cosm-gpgpu")?;
    let app = vk::ApplicationInfo::builder()
        .application_name(app_name.as_c_str())
        .engine_name(engine_name.as_c_str())
        .api_version(vk::API_VERSION_1_0);
    let instance = entry.create_instance(
        &vk::InstanceCreateInfo::builder().application_info(&app),
        None,
    )?;
    let queue_family_override = std::env::var("COSM_ORDER040_QUEUE_FAMILY")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());
    let physical = instance
        .enumerate_physical_devices()?
        .into_iter()
        .find_map(|device| {
            instance
                .get_physical_device_queue_family_properties(device)
                .iter()
                .enumerate()
                .find(|(index, props)| {
                    props.queue_flags.contains(vk::QueueFlags::COMPUTE)
                        && queue_family_override
                            .map(|wanted| *index as u32 == wanted)
                            .unwrap_or(true)
                })
                .map(|(index, _)| (device, index as u32))
        })
        .ok_or("no compute Vulkan device")?;
    println!(
        "ORDER040_ACTUAL_QUEUE,queue_family_index={},queue_flags={:?}",
        physical.1,
        instance.get_physical_device_queue_family_properties(physical.0)[physical.1 as usize]
            .queue_flags
    );
    let queue_info = [vk::DeviceQueueCreateInfo::builder()
        .queue_family_index(physical.1)
        .queue_priorities(&[1.0])
        .build()];
    let device = instance
        .create_device(
            physical.0,
            &vk::DeviceCreateInfo::builder().queue_create_infos(&queue_info),
            None,
        )
        .unwrap();
    let queue = device.get_device_queue(physical.1, 0);

    let descriptor_binding = [vk::DescriptorSetLayoutBinding::builder()
        .binding(0)
        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(1)
        .stage_flags(vk::ShaderStageFlags::COMPUTE)
        .build()];
    let descriptor_layout = device.create_descriptor_set_layout(
        &vk::DescriptorSetLayoutCreateInfo::builder().bindings(&descriptor_binding),
        None,
    )?;
    let set_layouts = [descriptor_layout];
    let pipeline_layout = device.create_pipeline_layout(
        &vk::PipelineLayoutCreateInfo::builder().set_layouts(&set_layouts),
        None,
    )?;

    let stage_data = (0..LAYERS)
        .map(|stage| {
            let logical_layer = if matches!(direction, Direction::Encrypt) {
                stage
            } else {
                LAYERS - 1 - stage
            };
            stage_bytes(
                stage,
                logical_layer,
                direction,
                &group.records,
                group.unit_bytes,
                &material_ranges,
            )
        })
        .collect::<Vec<_>>();
    let buffers = stage_data
        .iter()
        .map(|data| create_buffer(&instance, &device, physical.0, data))
        .collect::<Vec<_>>();

    let pool_sizes = [vk::DescriptorPoolSize::builder()
        .ty(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(LAYERS as u32)
        .build()];
    let descriptor_pool = device.create_descriptor_pool(
        &vk::DescriptorPoolCreateInfo::builder()
            .max_sets(LAYERS as u32)
            .pool_sizes(&pool_sizes),
        None,
    )?;
    let layouts = [descriptor_layout; LAYERS];
    let descriptor_sets = device.allocate_descriptor_sets(
        &vk::DescriptorSetAllocateInfo::builder()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&layouts),
    )?;
    for stage in 0..LAYERS {
        let info = [vk::DescriptorBufferInfo::builder()
            .buffer(buffers[stage].buffer)
            .offset(0)
            .range(buffers[stage].size)
            .build()];
        let write = [vk::WriteDescriptorSet::builder()
            .dst_set(descriptor_sets[stage])
            .dst_binding(0)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .buffer_info(&info)
            .build()];
        device.update_descriptor_sets(&write, &[]);
    }

    let mut pipelines = Vec::with_capacity(LAYERS);
    for id in IDS {
        let bytes = std::fs::read(shader_path(root, id))?;
        let code = ash::util::read_spv(&mut Cursor::new(bytes))?;
        let module = device
            .create_shader_module(&vk::ShaderModuleCreateInfo::builder().code(&code), None)?;
        let name = CString::new("main")?;
        let stage = vk::PipelineShaderStageCreateInfo::builder()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(module)
            .name(&name);
        let result = device.create_compute_pipelines(
            vk::PipelineCache::null(),
            &[vk::ComputePipelineCreateInfo::builder()
                .stage(stage.build())
                .layout(pipeline_layout)
                .build()],
            None,
        );
        device.destroy_shader_module(module, None);
        pipelines.push(result.map_err(|(_, error)| error)?[0]);
    }

    let query_info = vk::QueryPoolCreateInfo::builder()
        .query_type(vk::QueryType::TIMESTAMP)
        .query_count((LAYERS * 2) as u32);
    let query_pool = device.create_query_pool(&query_info, None)?;
    let command_pool = device.create_command_pool(
        &vk::CommandPoolCreateInfo::builder()
            .queue_family_index(physical.1)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
        None,
    )?;
    let command = device.allocate_command_buffers(
        &vk::CommandBufferAllocateInfo::builder()
            .command_pool(command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1),
    )?[0];
    let copy_region_sets = (0..LAYERS)
        .map(|stage| {
            if stage == 0 {
                Vec::new()
            } else {
                let previous = LegacyLayerLayout::for_id(
                    kind,
                    IDS[if matches!(direction, Direction::Encrypt) {
                        stage - 1
                    } else {
                        LAYERS - stage
                    }],
                )
                .unwrap();
                let current = LegacyLayerLayout::for_id(
                    kind,
                    IDS[if matches!(direction, Direction::Encrypt) {
                        stage
                    } else {
                        LAYERS - 1 - stage
                    }],
                )
                .unwrap();
                (0..count)
                    .map(|unit| LegacyPayloadCopy {
                        source_offset_bytes: 16
                            + unit as u64 * u64::from(previous.row_words * 4)
                            + u64::from(previous.material_words * 4),
                        destination_offset_bytes: 16
                            + unit as u64 * u64::from(current.row_words * 4)
                            + u64::from(current.material_words * 4),
                        bytes: group.unit_bytes as u64,
                    })
                    .collect()
            }
        })
        .collect::<Vec<Vec<_>>>();
    let mut bindings = Vec::with_capacity(LAYERS);
    for stage in 0..LAYERS {
        let logical_layer = plan.stages()[stage].layer_index as usize;
        let layout = LegacyLayerLayout::for_id(kind, IDS[logical_layer]).unwrap();
        bindings.push(vec![LegacyBoundDispatch {
            pipeline: pipelines[logical_layer],
            layout: pipeline_layout,
            descriptors: descriptor_sets[stage],
            groups_x: count as u32,
            buffer: buffers[stage].buffer,
            payload_offset_bytes: 16 + u64::from(layout.material_words * 4),
            copy_source: if stage == 0 {
                None
            } else {
                Some(buffers[stage - 1].buffer)
            },
            copy_bytes: if stage == 0 {
                0
            } else {
                (count * group.unit_bytes) as u64
            },
            copy_regions: copy_region_sets[stage].as_slice(),
        }]);
    }
    let layout_array =
        std::array::from_fn(|index| LegacyLayerLayout::for_id(kind, IDS[index]).unwrap());
    device.begin_command_buffer(command, &vk::CommandBufferBeginInfo::builder())?;
    device.cmd_reset_query_pool(command, query_pool, 0, (LAYERS * 2) as u32);
    let recorded = record_legacy_with_timestamps(
        &device,
        command,
        &plan,
        &bindings,
        &layout_array,
        Some((query_pool, 0)),
    )
    .unwrap();
    assert_eq!(recorded, LAYERS as u32);
    device.end_command_buffer(command)?;
    let fence = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
    let command_buffers = [command];
    let submit = [vk::SubmitInfo::builder()
        .command_buffers(&command_buffers)
        .build()];
    let host_start = Instant::now();
    device.queue_submit(queue, &submit, fence)?;
    device.wait_for_fences(&[fence], true, u64::MAX)?;
    let end_to_end_ns = host_start.elapsed().as_nanos();
    let properties = instance.get_physical_device_properties(physical.0);
    let mut timestamps = [0u64; LAYERS * 2];
    device.get_query_pool_results(
        query_pool,
        0,
        timestamps.len() as u32,
        &mut timestamps,
        vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
    )?;
    let period = properties.limits.timestamp_period as f64;
    for stage in 0..LAYERS {
        let gpu_ns = ((timestamps[stage * 2 + 1].wrapping_sub(timestamps[stage * 2]) as f64)
            * period)
            .round() as u128;
        println!(
            "ORDER031_RESIDENT_LAYER,variant=DISTINCT_PIPELINES,unit_bytes={},count={},direction={:?},layer={},gpu_ns={}",
            group.unit_bytes, count, direction, plan.stages()[stage].layer_index, gpu_ns
        );
    }
    let final_bytes = read_buffer(&device, buffers.last().unwrap());
    for (unit, record) in group.records.iter().enumerate() {
        let payload_offset = 16
            + unit
                * (layout_array[plan.stages()[LAYERS - 1].layer_index as usize].row_words as usize
                    * 4)
            + layout_array[plan.stages()[LAYERS - 1].layer_index as usize].material_words as usize
                * 4;
        let expected = match direction {
            Direction::Encrypt => &record.cipher,
            Direction::Decrypt => &record.plain,
        };
        let actual = &final_bytes[payload_offset..payload_offset + group.unit_bytes];
        if actual != expected {
            let first_diff = actual
                .iter()
                .zip(expected)
                .position(|(actual, expected)| actual != expected);
            panic!(
                "resident parity mismatch unit={} first_diff={first_diff:?} actual_prefix={:02x?} expected_prefix={:02x?}",
                unit,
                &actual[..actual.len().min(16)],
                &expected[..expected.len().min(16)]
            );
        }
    }
    let gpu_ns =
        ((timestamps[LAYERS * 2 - 1].wrapping_sub(timestamps[0]) as f64) * period).round() as u128;
    let throughput = if gpu_ns == 0 {
        0.0
    } else {
        (count * group.unit_bytes) as f64 * 1_000_000_000.0 / gpu_ns as f64
    };
    println!(
        "ORDER031_RESIDENT_AB,variant=DISTINCT_PIPELINES,unit_bytes={},count={},direction={:?},per_layer_gpu_ns=MEASURED,end_to_end_ns={},throughput_bytes_s={:.3},host_transfer_bytes={},intermediate_host_transfer_bytes=0,vgpr=UNAVAILABLE,sgpr=UNAVAILABLE,spill=UNAVAILABLE,scratch=UNAVAILABLE",
        group.unit_bytes, count, direction, end_to_end_ns, throughput, host_bytes
    );

    device.device_wait_idle()?;
    device.destroy_fence(fence, None);
    device.free_command_buffers(command_pool, &[command]);
    device.destroy_command_pool(command_pool, None);
    device.destroy_query_pool(query_pool, None);
    for pipeline in pipelines {
        device.destroy_pipeline(pipeline, None);
    }
    device.destroy_descriptor_pool(descriptor_pool, None);
    for buffer in buffers {
        buffer.destroy(&device);
    }
    device.destroy_pipeline_layout(pipeline_layout, None);
    device.destroy_descriptor_set_layout(descriptor_layout, None);
    device.destroy_device(None);
    instance.destroy_instance(None);
    Ok(())
}

/// Repeat the existing exact distinct-pipeline recorder under a new
/// distribution-measurement contract.  The helper is intentionally exposed
/// only to the ORDER040 test module; it does not alter the production Vulkan
/// backend or select a production route.
pub unsafe fn run_order040_distribution(
    root: &Path,
    fixture: &Path,
    unit_bytes: usize,
    count: usize,
    repetitions: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    if repetitions == 0 || count == 0 {
        return Err("ORDER040 repetitions and count must be non-zero".into());
    }
    let groups = parse_fixture(fixture, unit_bytes);
    let group = groups
        .iter()
        .find(|group| group.records.len() == count)
        .ok_or_else(|| format!("fixture has no count={count} group for unit={unit_bytes}"))?;
    for sample in 0..repetitions {
        for direction in [Direction::Encrypt, Direction::Decrypt] {
            println!(
                "ORDER040_SAMPLE_BEGIN,unit_bytes={unit_bytes},count={count},sample={sample},direction={direction:?}"
            );
            run_group(root, group, direction)?;
            println!(
                "ORDER040_SAMPLE_END,unit_bytes={unit_bytes},count={count},sample={sample},direction={direction:?},parity=EXACT"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires the RX 7600 XT, genuine public fixture, and eight explicit SPIR-V assets"]
fn order031_genuine_resident_legacy_abi_physical() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture = std::env::var_os("COSM_ORDER031_FIXTURE")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".scratch/ri-022/mail-fixtures/mail_genuine_chain8.fixture"));
    let unit_bytes = std::env::var("COSM_ORDER031_UNIT_BYTES")
        .ok()
        .map(|value| value.parse().unwrap())
        .unwrap_or(1280);
    assert!(matches!(unit_bytes, 1280 | 4096));
    for group in parse_fixture(&fixture, unit_bytes) {
        for direction in [Direction::Encrypt, Direction::Decrypt] {
            unsafe { run_group(&root, &group, direction).unwrap() };
        }
    }
}
