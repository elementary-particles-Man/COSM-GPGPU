use ash::{vk, Entry, Instance};
use std::ffi::CString;
use std::io::Cursor;
use std::path::{Path, PathBuf};

fn decode_hex(value: &str) -> Vec<u8> {
    (0..value.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&value[i..i + 2], 16).unwrap())
        .collect()
}

fn material_words(unit_bytes: usize) -> usize {
    let unit_words = unit_bytes / 4;
    let nblocks64 = (unit_bytes / 2) / 64;
    let nrecords16 = unit_words / 4;
    let m0 = 0;
    let m1 = m0 + 128;
    let m2 = m1 + 128 + 16 * (unit_words / 2);
    let m3 = m2 + 8 + unit_words;
    let m4 = m3 + 128;
    let m5 = m4 + 16 * (16 + 8 * nblocks64);
    let m6 = m5 + 128;
    let m7 = m6 + 16 + 8 * nrecords16;
    m7 + 36
}

fn fixture_input(path: &Path, unit_bytes: usize, direction: u32) -> Vec<u8> {
    let text = std::fs::read_to_string(path).unwrap();
    let mut lines = text.lines();
    loop {
        let header = lines.next().expect("fixture unit header");
        let fields: Vec<usize> = header
            .split_whitespace()
            .map(|field| field.parse().unwrap())
            .collect();
        let count = fields[3];
        for index in 0..count {
            let row: Vec<_> = lines.next().unwrap().split_whitespace().collect();
            if fields[2] == unit_bytes && index == 0 {
                let material = decode_hex(row[0]);
                let plain = decode_hex(row[1]);
                let cipher = decode_hex(row[2]);
                assert_eq!(material.len(), material_words(unit_bytes) * 4);
                let payload = if direction == 0 { plain } else { cipher };
                let mut input = Vec::with_capacity(16 + material.len() + payload.len());
                input.extend_from_slice(&1u32.to_le_bytes());
                input.extend_from_slice(&(unit_bytes as u32).to_le_bytes());
                input.extend_from_slice(&8u32.to_le_bytes());
                input.extend_from_slice(&direction.to_le_bytes());
                input.extend_from_slice(&material);
                input.extend_from_slice(&payload);
                return input;
            }
        }
    }
}

fn host_memory_type(
    instance: &Instance,
    physical: vk::PhysicalDevice,
    requirements: vk::MemoryRequirements,
) -> u32 {
    let properties = unsafe { instance.get_physical_device_memory_properties(physical) };
    let required = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
    (0..properties.memory_type_count)
        .find(|&index| {
            (requirements.memory_type_bits & (1 << index)) != 0
                && properties.memory_types[index as usize]
                    .property_flags
                    .contains(required)
        })
        .expect("host-visible coherent Vulkan memory")
}

unsafe fn run_shader(shader_path: &Path, input: &[u8]) -> Vec<u8> {
    let entry = Entry::load().unwrap();
    let app_name = CString::new("order033-native64-diff").unwrap();
    let app = vk::ApplicationInfo::builder()
        .application_name(&app_name)
        .engine_name(&app_name)
        .api_version(vk::API_VERSION_1_1);
    let instance = entry
        .create_instance(
            &vk::InstanceCreateInfo::builder().application_info(&app),
            None,
        )
        .unwrap();
    let (physical, queue_family) = instance
        .enumerate_physical_devices()
        .unwrap()
        .into_iter()
        .find_map(|physical| {
            instance
                .get_physical_device_queue_family_properties(physical)
                .iter()
                .enumerate()
                .find(|(_, properties)| properties.queue_flags.contains(vk::QueueFlags::COMPUTE))
                .map(|(index, _)| (physical, index as u32))
        })
        .unwrap();
    let queue_info = [vk::DeviceQueueCreateInfo::builder()
        .queue_family_index(queue_family)
        .queue_priorities(&[1.0])
        .build()];
    let device = instance
        .create_device(
            physical,
            &vk::DeviceCreateInfo::builder().queue_create_infos(&queue_info),
            None,
        )
        .unwrap();
    let queue = device.get_device_queue(queue_family, 0);

    let buffer_info = vk::BufferCreateInfo::builder()
        .size(input.len() as u64)
        .usage(vk::BufferUsageFlags::STORAGE_BUFFER)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let buffer = device.create_buffer(&buffer_info, None).unwrap();
    let requirements = device.get_buffer_memory_requirements(buffer);
    let allocation = vk::MemoryAllocateInfo::builder()
        .allocation_size(requirements.size)
        .memory_type_index(host_memory_type(&instance, physical, requirements));
    let memory = device.allocate_memory(&allocation, None).unwrap();
    device.bind_buffer_memory(buffer, memory, 0).unwrap();
    let mapped = device
        .map_memory(memory, 0, input.len() as u64, vk::MemoryMapFlags::empty())
        .unwrap();
    std::ptr::copy_nonoverlapping(input.as_ptr(), mapped.cast(), input.len());
    device.unmap_memory(memory);

    let bindings = [vk::DescriptorSetLayoutBinding::builder()
        .binding(0)
        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(1)
        .stage_flags(vk::ShaderStageFlags::COMPUTE)
        .build()];
    let descriptor_layout = device
        .create_descriptor_set_layout(
            &vk::DescriptorSetLayoutCreateInfo::builder().bindings(&bindings),
            None,
        )
        .unwrap();
    let layouts = [descriptor_layout];
    let pipeline_layout = device
        .create_pipeline_layout(
            &vk::PipelineLayoutCreateInfo::builder().set_layouts(&layouts),
            None,
        )
        .unwrap();
    let pool_sizes = [vk::DescriptorPoolSize::builder()
        .ty(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(1)
        .build()];
    let pool = device
        .create_descriptor_pool(
            &vk::DescriptorPoolCreateInfo::builder()
                .max_sets(1)
                .pool_sizes(&pool_sizes),
            None,
        )
        .unwrap();
    let set = device
        .allocate_descriptor_sets(
            &vk::DescriptorSetAllocateInfo::builder()
                .descriptor_pool(pool)
                .set_layouts(&layouts),
        )
        .unwrap()[0];
    let descriptor_buffer = [vk::DescriptorBufferInfo::builder()
        .buffer(buffer)
        .offset(0)
        .range(input.len() as u64)
        .build()];
    let writes = [vk::WriteDescriptorSet::builder()
        .dst_set(set)
        .dst_binding(0)
        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
        .buffer_info(&descriptor_buffer)
        .build()];
    device.update_descriptor_sets(&writes, &[]);

    let shader = std::fs::read(shader_path).unwrap();
    let code = ash::util::read_spv(&mut Cursor::new(shader)).unwrap();
    let module = device
        .create_shader_module(&vk::ShaderModuleCreateInfo::builder().code(&code), None)
        .unwrap();
    let name = CString::new("main").unwrap();
    let stage = vk::PipelineShaderStageCreateInfo::builder()
        .stage(vk::ShaderStageFlags::COMPUTE)
        .module(module)
        .name(&name);
    let pipeline = device
        .create_compute_pipelines(
            vk::PipelineCache::null(),
            &[vk::ComputePipelineCreateInfo::builder()
                .stage(stage.build())
                .layout(pipeline_layout)
                .build()],
            None,
        )
        .unwrap()[0];
    device.destroy_shader_module(module, None);
    let command_pool = device
        .create_command_pool(
            &vk::CommandPoolCreateInfo::builder().queue_family_index(queue_family),
            None,
        )
        .unwrap();
    let command = device
        .allocate_command_buffers(
            &vk::CommandBufferAllocateInfo::builder()
                .command_pool(command_pool)
                .level(vk::CommandBufferLevel::PRIMARY)
                .command_buffer_count(1),
        )
        .unwrap()[0];
    device
        .begin_command_buffer(command, &vk::CommandBufferBeginInfo::builder())
        .unwrap();
    device.cmd_bind_pipeline(command, vk::PipelineBindPoint::COMPUTE, pipeline);
    device.cmd_bind_descriptor_sets(
        command,
        vk::PipelineBindPoint::COMPUTE,
        pipeline_layout,
        0,
        &[set],
        &[],
    );
    device.cmd_dispatch(command, 1, 1, 1);
    device.end_command_buffer(command).unwrap();
    let fence = device
        .create_fence(&vk::FenceCreateInfo::default(), None)
        .unwrap();
    let command_buffers = [command];
    let submit = [vk::SubmitInfo::builder()
        .command_buffers(&command_buffers)
        .build()];
    device.queue_submit(queue, &submit, fence).unwrap();
    device.wait_for_fences(&[fence], true, u64::MAX).unwrap();
    let mapped = device
        .map_memory(memory, 0, input.len() as u64, vk::MemoryMapFlags::empty())
        .unwrap();
    let mut output = vec![0u8; input.len()];
    std::ptr::copy_nonoverlapping(
        mapped.cast_const().cast(),
        output.as_mut_ptr(),
        output.len(),
    );
    device.unmap_memory(memory);

    device.device_wait_idle().unwrap();
    device.destroy_fence(fence, None);
    device.free_command_buffers(command_pool, &[command]);
    device.destroy_command_pool(command_pool, None);
    device.destroy_pipeline(pipeline, None);
    device.destroy_descriptor_pool(pool, None);
    device.destroy_pipeline_layout(pipeline_layout, None);
    device.destroy_descriptor_set_layout(descriptor_layout, None);
    device.destroy_buffer(buffer, None);
    device.free_memory(memory, None);
    device.destroy_device(None);
    instance.destroy_instance(None);
    output
}

#[test]
#[ignore = "physical Vulkan probe"]
fn order033_native64_threefish_only_differential() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture = root.join(".scratch/ri-023-fixtures/genuine_1280_023.fixture");
    let split = root.join(".scratch/order033-threefish-split32-only.spv");
    let native = root.join(".scratch/order033-threefish-native64-only.spv");
    for direction in [0u32, 1u32] {
        let input = fixture_input(&fixture, 1280, direction);
        let split_output = unsafe { run_shader(&split, &input) };
        let native_output = unsafe { run_shader(&native, &input) };
        let offset = (4 + material_words(1280)) * 4;
        let split_payload = &split_output[offset..offset + 1280];
        let native_payload = &native_output[offset..offset + 1280];
        println!(
            "ORDER033_THREEFISH_ONLY_AB,direction={},equal={},split_prefix={:02x?},native_prefix={:02x?}",
            if direction == 0 { "ENCRYPT" } else { "DECRYPT" },
            split_payload == native_payload,
            &split_payload[..32],
            &native_payload[..32]
        );
        assert_eq!(split_payload, native_payload);
    }
}
