use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use eframe::wgpu;

use crate::physics::{ContinuumWorld, GpuMaterial, GpuParticle};
use crate::platform::Instant;

pub const MAX_WEBGPU_PARTICLES: usize = 65_536;
const HASH_BUCKETS: usize = 131_072;
const GRAV_CELLS: usize = 1_024;
const GRAV_SLOTS: usize = GRAV_CELLS * 2;
const WORKGROUP_SIZE: u32 = 256;
const MAX_BATCH_SUBSTEPS: usize = 16;
const PUSH_STRIDE: u64 = 256;

const WGSL_CLEAR_GRID: &str = include_str!(concat!(env!("OUT_DIR"), "/clear_grid.comp.wgsl"));
const WGSL_BUILD_GRID_EOS: &str =
    include_str!(concat!(env!("OUT_DIR"), "/build_grid_eos.comp.wgsl"));
const WGSL_CONTINUUM_FORCES: &str =
    include_str!(concat!(env!("OUT_DIR"), "/continuum_forces.comp.wgsl"));
const WGSL_INTEGRATE_PLASTICITY: &str =
    include_str!(concat!(env!("OUT_DIR"), "/integrate_plasticity.comp.wgsl"));
const WGSL_GRAV_CLEAR: &str = include_str!(concat!(env!("OUT_DIR"), "/grav_clear.comp.wgsl"));
const WGSL_GRAV_BIN: &str = include_str!(concat!(env!("OUT_DIR"), "/grav_bin.comp.wgsl"));
const WGSL_GRAV_FORCE: &str = include_str!(concat!(env!("OUT_DIR"), "/grav_force.comp.wgsl"));

#[derive(Clone, Copy)]
enum SlotKind {
    StorageRw,
    StorageRo,
    PushUniformDyn,
}

struct ComputeStage {
    pipeline: wgpu::ComputePipeline,
    bind_group: wgpu::BindGroup,
    uses_push: bool,
}

#[allow(clippy::too_many_arguments)]
fn build_stage(
    device: &wgpu::Device,
    label: &str,
    wgsl: &str,
    slots: &[(u32, SlotKind)],
    particles_buf: &wgpu::Buffer,
    materials_buf: &wgpu::Buffer,
    scratch_buf: &wgpu::Buffer,
    grid_head_buf: &wgpu::Buffer,
    grid_next_buf: &wgpu::Buffer,
    grav_grid_buf: &wgpu::Buffer,
    push_buf: &wgpu::Buffer,
) -> ComputeStage {
    let entries: Vec<wgpu::BindGroupLayoutEntry> = slots
        .iter()
        .map(|&(binding, kind)| {
            let ty = match kind {
                SlotKind::StorageRw => wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                SlotKind::StorageRo => wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                SlotKind::PushUniformDyn => wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: std::num::NonZeroU64::new(48),
                },
            };
            wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty,
                count: None,
            }
        })
        .collect();

    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &entries,
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[&bgl],
        push_constant_ranges: &[],
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(&pl),
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });

    let bg_entries: Vec<wgpu::BindGroupEntry<'_>> = slots
        .iter()
        .map(|&(binding, kind)| {
            let resource = match (binding, kind) {
                (0, _) => particles_buf.as_entire_binding(),
                (1, _) => materials_buf.as_entire_binding(),
                (2, _) => scratch_buf.as_entire_binding(),
                (3, _) => grid_head_buf.as_entire_binding(),
                (4, _) => grid_next_buf.as_entire_binding(),
                (5, _) => grav_grid_buf.as_entire_binding(),
                (6, SlotKind::PushUniformDyn) => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: push_buf,
                    offset: 0,
                    size: std::num::NonZeroU64::new(48),
                }),
                _ => particles_buf.as_entire_binding(),
            };
            wgpu::BindGroupEntry { binding, resource }
        })
        .collect();
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout: &bgl,
        entries: &bg_entries,
    });

    ComputeStage {
        pipeline,
        bind_group,
        uses_push: slots
            .iter()
            .any(|(_, k)| matches!(k, SlotKind::PushUniformDyn)),
    }
}

fn pack_f32_slice<T>(dst: &mut [u8], words: &[T], unpack_words: impl Fn(&T, &mut [u32])) {
    let mut tmp = [0u32; 32];
    for (i, item) in words.iter().enumerate() {
        unpack_words(item, &mut tmp);
        let base = i * 128;
        for (k, w) in tmp.iter().enumerate() {
            dst[base + k * 4..base + k * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
    }
}

fn gpu_particle_to_words(p: &GpuParticle, out: &mut [u32; 32]) {
    let mut k = 0usize;
    for arr in [
        p.pos_vel, p.acc_xsph, p.thermo, p.stress, p.mech, p.det_aux, p.grav_pad,
    ] {
        for v in arr {
            out[k] = v.to_bits();
            k += 1;
        }
    }
    for v in p.meta {
        out[k] = v;
        k += 1;
    }
}

fn words_to_gpu_particle(bytes: &[u8]) -> GpuParticle {
    let f = |idx: usize| -> f32 {
        let o = idx * 4;
        f32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]])
    };
    let u = |idx: usize| -> u32 {
        let o = idx * 4;
        u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]])
    };
    GpuParticle {
        pos_vel: [f(0), f(1), f(2), f(3)],
        acc_xsph: [f(4), f(5), f(6), f(7)],
        thermo: [f(8), f(9), f(10), f(11)],
        stress: [f(12), f(13), f(14), f(15)],
        mech: [f(16), f(17), f(18), f(19)],
        det_aux: [f(20), f(21), f(22), f(23)],
        grav_pad: [f(24), f(25), f(26), f(27)],
        meta: [u(28), u(29), u(30), u(31)],
    }
}

fn pack_push_consts(
    world: &ContinuumWorld,
    num_particles: u32,
    step_index: u32,
    dt: f32,
    grav_domain: [f32; 4],
) -> [u8; 48] {
    let words: [u32; 12] = [
        num_particles,
        step_index,
        dt.to_bits(),
        world.dx.to_bits(),
        world.h.to_bits(),
        world.cutoff.to_bits(),
        world.grid_cell_size.to_bits(),
        world.down_gravity.to_bits(),
        grav_domain[0].to_bits(),
        grav_domain[1].to_bits(),
        grav_domain[2].to_bits(),
        grav_domain[3].to_bits(),
    ];
    let mut out = [0u8; 48];
    for (k, w) in words.iter().enumerate() {
        out[k * 4..k * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

struct CompletedBatch {
    bytes: Vec<u8>,
    substeps: usize,
    dt: f32,
    n: usize,
    epoch: u64,
    elapsed_ms: f32,
}

pub struct WebGpuPhysicsEngine {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub device_name: String,

    particles_buf: wgpu::Buffer,
    staging_buf: wgpu::Buffer,
    push_buf: wgpu::Buffer,

    st_clear_grid: ComputeStage,
    st_build_grid_eos: ComputeStage,
    st_continuum_forces: ComputeStage,
    st_integrate_plasticity: ComputeStage,
    st_grav_clear: ComputeStage,
    st_grav_bin: ComputeStage,
    st_grav_force: ComputeStage,

    upload_scratch: Vec<GpuParticle>,
    upload_bytes: Vec<u8>,
    synced_len: usize,
    prev_self_grav: bool,
    in_flight: bool,
    completed: Rc<RefCell<Option<Option<CompletedBatch>>>>,
}

impl WebGpuPhysicsEngine {
    pub fn from_render_state(rs: &eframe::egui_wgpu::RenderState) -> Option<Self> {
        let info = rs.adapter.get_info();
        if info.backend != wgpu::Backend::BrowserWebGpu {
            return None;
        }
        let device = rs.device.clone();
        let queue = rs.queue.clone();

        let p_bytes = (MAX_WEBGPU_PARTICLES * 128) as u64;
        let particles_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim_particles"),
            size: p_bytes,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim_staging_read"),
            size: p_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let materials_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim_materials"),
            size: (34 * 128) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mats = GpuMaterial::table();
        let mut mat_bytes = vec![0u8; 34 * 128];
        pack_f32_slice(&mut mat_bytes, &mats, |m, out| {
            let mut k = 0usize;
            for arr in [
                m.eos, m.strength, m.fracture, m.energetic, m.flags, m.jwl_ab, m.jc_jwl, m.gravity,
            ] {
                for v in arr {
                    out[k] = v.to_bits();
                    k += 1;
                }
            }
        });
        queue.write_buffer(&materials_buf, 0, &mat_bytes);

        let scratch_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim_scratch"),
            size: (MAX_WEBGPU_PARTICLES * 64) as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let grid_head_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim_grid_head"),
            size: (HASH_BUCKETS * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let grid_next_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim_grid_next"),
            size: (MAX_WEBGPU_PARTICLES * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let grav_grid_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim_grav_grid"),
            size: (GRAV_SLOTS * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let push_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim_push_consts"),
            size: PUSH_STRIDE * MAX_BATCH_SUBSTEPS as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bufs = (
            &particles_buf,
            &materials_buf,
            &scratch_buf,
            &grid_head_buf,
            &grid_next_buf,
            &grav_grid_buf,
            &push_buf,
        );
        let mk = |lbl: &str, wgsl: &str, slots: &[(u32, SlotKind)]| {
            build_stage(
                &device, lbl, wgsl, slots, bufs.0, bufs.1, bufs.2, bufs.3, bufs.4, bufs.5, bufs.6,
            )
        };

        let st_clear_grid = mk("clear_grid", WGSL_CLEAR_GRID, &[(3, SlotKind::StorageRw)]);
        let st_build_grid_eos = mk(
            "build_grid_eos",
            WGSL_BUILD_GRID_EOS,
            &[
                (0, SlotKind::StorageRw),
                (1, SlotKind::StorageRo),
                (3, SlotKind::StorageRw),
                (4, SlotKind::StorageRw),
                (6, SlotKind::PushUniformDyn),
            ],
        );
        let st_continuum_forces = mk(
            "continuum_forces",
            WGSL_CONTINUUM_FORCES,
            &[
                (0, SlotKind::StorageRo),
                (1, SlotKind::StorageRo),
                (2, SlotKind::StorageRw),
                (3, SlotKind::StorageRo),
                (4, SlotKind::StorageRo),
                (5, SlotKind::StorageRo),
                (6, SlotKind::PushUniformDyn),
            ],
        );
        let st_integrate_plasticity = mk(
            "integrate_plasticity",
            WGSL_INTEGRATE_PLASTICITY,
            &[
                (0, SlotKind::StorageRw),
                (1, SlotKind::StorageRo),
                (2, SlotKind::StorageRo),
                (6, SlotKind::PushUniformDyn),
            ],
        );
        let st_grav_clear = mk("grav_clear", WGSL_GRAV_CLEAR, &[(5, SlotKind::StorageRw)]);
        let st_grav_bin = mk(
            "grav_bin",
            WGSL_GRAV_BIN,
            &[
                (0, SlotKind::StorageRo),
                (1, SlotKind::StorageRo),
                (5, SlotKind::StorageRw),
                (6, SlotKind::PushUniformDyn),
            ],
        );
        let st_grav_force = mk(
            "grav_force",
            WGSL_GRAV_FORCE,
            &[
                (0, SlotKind::StorageRw),
                (1, SlotKind::StorageRo),
                (5, SlotKind::StorageRo),
                (6, SlotKind::PushUniformDyn),
            ],
        );

        let dev_name = if info.name.is_empty() {
            "WebGPU Compute".to_string()
        } else {
            info.name
        };

        Some(Self {
            device,
            queue,
            device_name: dev_name,
            particles_buf,
            staging_buf,
            push_buf,
            st_clear_grid,
            st_build_grid_eos,
            st_continuum_forces,
            st_integrate_plasticity,
            st_grav_clear,
            st_grav_bin,
            st_grav_force,
            upload_scratch: Vec::new(),
            upload_bytes: Vec::new(),
            synced_len: 0,
            prev_self_grav: false,
            in_flight: false,
            completed: Rc::new(RefCell::new(None)),
        })
    }

    pub fn is_in_flight(&self) -> bool {
        self.in_flight
    }

    /// Collect finished async GPU compute batch without overwriting newer CPU edits.
    pub fn poll_completed(&mut self, world: &mut ContinuumWorld) -> Option<f32> {
        let res = self.completed.borrow_mut().take()?;
        self.in_flight = false;
        let batch = res?;
        if world.gpu_dirty || world.state_epoch != batch.epoch || world.len().min(MAX_WEBGPU_PARTICLES) != batch.n {
            return None;
        }
        let mut unpacked = Vec::with_capacity(batch.n);
        for k in 0..batch.n {
            unpacked.push(words_to_gpu_particle(&batch.bytes[k * 128..(k + 1) * 128]));
        }
        world.import_gpu_particles(&unpacked, batch.substeps, batch.dt);
        Some(batch.elapsed_ms)
    }

    pub fn submit_batch(
        &mut self,
        world: &mut ContinuumWorld,
        substeps: usize,
        dt: f32,
        ctx: &egui::Context,
    ) {
        let n = world.len().min(MAX_WEBGPU_PARTICLES);
        let substeps = substeps.clamp(1, MAX_BATCH_SUBSTEPS);
        if n == 0 || self.in_flight {
            return;
        }

        let self_grav_active = world.self_gravity && world.grav_g > 0.0;
        if self.prev_self_grav && !self_grav_active {
            world.gpu_dirty = true;
        }
        self.prev_self_grav = self_grav_active;

        if world.gpu_dirty || self.synced_len != n {
            self.upload_scratch.resize(n, GpuParticle::default());
            world.export_gpu_particles(&mut self.upload_scratch);
            self.upload_bytes.resize(n * 128, 0);
            pack_f32_slice(&mut self.upload_bytes, &self.upload_scratch, |p, out| {
                let mut arr = [0u32; 32];
                gpu_particle_to_words(p, &mut arr);
                out.copy_from_slice(&arr);
            });
            self.queue
                .write_buffer(&self.particles_buf, 0, &self.upload_bytes);
            self.synced_len = n;
        }

        let grav_domain = world.gravity_domain_params();
        let mut push_all = vec![0u8; substeps * PUSH_STRIDE as usize];
        for s in 0..substeps {
            let step_idx = (world.step_count + s as u64).min(u32::MAX as u64) as u32;
            let bytes = pack_push_consts(world, n as u32, step_idx, dt, grav_domain);
            let off = s * PUSH_STRIDE as usize;
            push_all[off..off + 48].copy_from_slice(&bytes);
        }
        self.queue.write_buffer(&self.push_buf, 0, &push_all);

        let groups_clear = (HASH_BUCKETS as u32).div_ceil(WORKGROUP_SIZE);
        let groups_grav_clear = (GRAV_SLOTS as u32).div_ceil(WORKGROUP_SIZE);
        let groups_pts = (n as u32).div_ceil(WORKGROUP_SIZE);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("rssim_compute"),
            });
        for s in 0..substeps {
            let dyn_off = (s as u64 * PUSH_STRIDE) as u32;
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("rssim_substep"),
                timestamp_writes: None,
            });
            let mut dispatch = |st: &ComputeStage, gx: u32| {
                pass.set_pipeline(&st.pipeline);
                if st.uses_push {
                    pass.set_bind_group(0, &st.bind_group, &[dyn_off]);
                } else {
                    pass.set_bind_group(0, &st.bind_group, &[]);
                }
                pass.dispatch_workgroups(gx, 1, 1);
            };
            dispatch(&self.st_clear_grid, groups_clear);
            dispatch(&self.st_build_grid_eos, groups_pts);
            if self_grav_active && (s == 0 || s % 8 == 0) {
                dispatch(&self.st_grav_clear, groups_grav_clear);
                dispatch(&self.st_grav_bin, groups_pts);
                dispatch(&self.st_grav_force, groups_pts);
            }
            dispatch(&self.st_continuum_forces, groups_pts);
            dispatch(&self.st_integrate_plasticity, groups_pts);
        }

        let copy_bytes = (n * 128) as u64;
        encoder.copy_buffer_to_buffer(&self.particles_buf, 0, &self.staging_buf, 0, copy_bytes);
        self.queue.submit(Some(encoder.finish()));

        self.in_flight = true;
        let epoch = world.state_epoch;
        let started = Instant::now();
        let completed_ref = self.completed.clone();
        let staging_c = self.staging_buf.clone();
        let ctx_c = ctx.clone();

        self.staging_buf
            .slice(..copy_bytes)
            .map_async(wgpu::MapMode::Read, move |res| {
                if res.is_ok() {
                    let view = staging_c.slice(..copy_bytes).get_mapped_range();
                    let bytes = view.to_vec();
                    drop(view);
                    staging_c.unmap();
                    *completed_ref.borrow_mut() = Some(Some(CompletedBatch {
                        bytes,
                        substeps,
                        dt,
                        n,
                        epoch,
                        elapsed_ms: started.elapsed().as_secs_f32() * 1000.0,
                    }));
                } else {
                    *completed_ref.borrow_mut() = Some(None);
                }
                ctx_c.request_repaint();
            });
    }
}
