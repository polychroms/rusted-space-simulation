use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use eframe::wgpu;

use crate::physics::GpuMaterial;
use crate::physics3d::{ContinuumWorld3D, GpuParticle3D};
use crate::platform::Instant;

pub const MAX_WEBGPU_PARTICLES_3D: usize = 49_152;
const HASH_BUCKETS: usize = 131_072;
const GRAV_CELLS_3D: usize = 4_096;
const GRAV_SLOTS_3D: usize = GRAV_CELLS_3D * 2;
const WORKGROUP_SIZE: u32 = 256;
const MAX_BATCH_SUBSTEPS: usize = 16;
const PUSH_STRIDE: u64 = 256;
const PARTICLE_BYTES: usize = 144;

const WGSL_CLEAR_GRID: &str = include_str!(concat!(env!("OUT_DIR"), "/clear_grid.comp.wgsl"));
const WGSL_BUILD_GRID_EOS_3D: &str =
    include_str!(concat!(env!("OUT_DIR"), "/build_grid_eos_3d.comp.wgsl"));
const WGSL_CONTINUUM_FORCES_3D: &str =
    include_str!(concat!(env!("OUT_DIR"), "/continuum_forces_3d.comp.wgsl"));
const WGSL_INTEGRATE_PLASTICITY_3D: &str = include_str!(concat!(
    env!("OUT_DIR"),
    "/integrate_plasticity_3d.comp.wgsl"
));
const WGSL_GRAV_CLEAR_3D: &str =
    include_str!(concat!(env!("OUT_DIR"), "/grav_clear_3d.comp.wgsl"));
const WGSL_GRAV_BIN_3D: &str = include_str!(concat!(env!("OUT_DIR"), "/grav_bin_3d.comp.wgsl"));
const WGSL_GRAV_FORCE_3D: &str =
    include_str!(concat!(env!("OUT_DIR"), "/grav_force_3d.comp.wgsl"));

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
                    min_binding_size: std::num::NonZeroU64::new(64),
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
                    size: std::num::NonZeroU64::new(64),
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

fn pack_particle_3d(p: &GpuParticle3D, dst: &mut [u8]) {
    let mut k = 0usize;
    for arr in [
        p.pos_mass,
        p.vel_rho,
        p.acc_rho0,
        p.xsph_e,
        p.stress_a,
        p.stress_b,
        p.thermo_det,
        p.grav_shock,
    ] {
        for v in arr {
            dst[k * 4..k * 4 + 4].copy_from_slice(&v.to_bits().to_le_bytes());
            k += 1;
        }
    }
    for v in p.meta {
        dst[k * 4..k * 4 + 4].copy_from_slice(&v.to_le_bytes());
        k += 1;
    }
}

fn unpack_particle_3d(bytes: &[u8]) -> GpuParticle3D {
    let f = |idx: usize| -> f32 {
        let o = idx * 4;
        f32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]])
    };
    let u = |idx: usize| -> u32 {
        let o = idx * 4;
        u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]])
    };
    GpuParticle3D {
        pos_mass: [f(0), f(1), f(2), f(3)],
        vel_rho: [f(4), f(5), f(6), f(7)],
        acc_rho0: [f(8), f(9), f(10), f(11)],
        xsph_e: [f(12), f(13), f(14), f(15)],
        stress_a: [f(16), f(17), f(18), f(19)],
        stress_b: [f(20), f(21), f(22), f(23)],
        thermo_det: [f(24), f(25), f(26), f(27)],
        grav_shock: [f(28), f(29), f(30), f(31)],
        meta: [u(32), u(33), u(34), u(35)],
    }
}

fn pack_push_consts_3d(
    world: &ContinuumWorld3D,
    num_particles: u32,
    step_index: u32,
    dt: f32,
    grav_min_span: [f32; 4],
    grav_g: f32,
) -> [u8; 64] {
    let words: [u32; 16] = [
        num_particles,
        step_index,
        dt.to_bits(),
        world.dx.to_bits(),
        world.h.to_bits(),
        world.cutoff.to_bits(),
        world.grid_cell_size.to_bits(),
        world.down_gravity.to_bits(),
        grav_min_span[0].to_bits(),
        grav_min_span[1].to_bits(),
        grav_min_span[2].to_bits(),
        grav_min_span[3].to_bits(),
        grav_g.to_bits(),
        0,
        0,
        0,
    ];
    let mut out = [0u8; 64];
    for (k, w) in words.iter().enumerate() {
        out[k * 4..k * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

struct CompletedBatch3D {
    bytes: Vec<u8>,
    substeps: usize,
    dt: f32,
    n: usize,
    epoch: u64,
    elapsed_ms: f32,
}

pub struct WebGpuPhysicsEngine3D {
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

    upload_scratch: Vec<GpuParticle3D>,
    upload_bytes: Vec<u8>,
    synced_len: usize,
    prev_self_grav: bool,
    in_flight: bool,
    completed: Rc<RefCell<Option<Option<CompletedBatch3D>>>>,
}

impl WebGpuPhysicsEngine3D {
    pub fn from_render_state(rs: &eframe::egui_wgpu::RenderState) -> Option<Self> {
        let info = rs.adapter.get_info();
        if info.backend != wgpu::Backend::BrowserWebGpu {
            return None;
        }
        let device = rs.device.clone();
        let queue = rs.queue.clone();

        let p_bytes = (MAX_WEBGPU_PARTICLES_3D * PARTICLE_BYTES) as u64;
        let particles_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim3d_particles"),
            size: p_bytes,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim3d_staging_read"),
            size: p_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let materials_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim3d_materials"),
            size: (34 * 128) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mats = GpuMaterial::table();
        let mut mat_bytes = vec![0u8; 34 * 128];
        for (i, m) in mats.iter().enumerate() {
            let mut k = 0usize;
            for arr in [
                m.eos,
                m.strength,
                m.fracture,
                m.energetic,
                m.flags,
                m.jwl_ab,
                m.jc_jwl,
                m.gravity,
            ] {
                for v in arr {
                    let off = i * 128 + k * 4;
                    mat_bytes[off..off + 4].copy_from_slice(&v.to_bits().to_le_bytes());
                    k += 1;
                }
            }
        }
        queue.write_buffer(&materials_buf, 0, &mat_bytes);

        let scratch_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim3d_scratch"),
            size: (MAX_WEBGPU_PARTICLES_3D * 80) as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let grid_head_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim3d_grid_head"),
            size: (HASH_BUCKETS * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let grid_next_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim3d_grid_next"),
            size: (MAX_WEBGPU_PARTICLES_3D * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let grav_grid_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim3d_grav_grid"),
            size: (GRAV_SLOTS_3D * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let push_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rssim3d_push_consts"),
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

        let st_clear_grid = mk("clear_grid_3d", WGSL_CLEAR_GRID, &[(3, SlotKind::StorageRw)]);
        let st_build_grid_eos = mk(
            "build_grid_eos_3d",
            WGSL_BUILD_GRID_EOS_3D,
            &[
                (0, SlotKind::StorageRw),
                (1, SlotKind::StorageRo),
                (3, SlotKind::StorageRw),
                (4, SlotKind::StorageRw),
                (6, SlotKind::PushUniformDyn),
            ],
        );
        let st_continuum_forces = mk(
            "continuum_forces_3d",
            WGSL_CONTINUUM_FORCES_3D,
            &[
                (0, SlotKind::StorageRo),
                (1, SlotKind::StorageRo),
                (2, SlotKind::StorageRw),
                (3, SlotKind::StorageRo),
                (4, SlotKind::StorageRo),
                (6, SlotKind::PushUniformDyn),
            ],
        );
        let st_integrate_plasticity = mk(
            "integrate_plasticity_3d",
            WGSL_INTEGRATE_PLASTICITY_3D,
            &[
                (0, SlotKind::StorageRw),
                (1, SlotKind::StorageRo),
                (2, SlotKind::StorageRo),
                (6, SlotKind::PushUniformDyn),
            ],
        );
        let st_grav_clear = mk(
            "grav_clear_3d",
            WGSL_GRAV_CLEAR_3D,
            &[(5, SlotKind::StorageRw)],
        );
        let st_grav_bin = mk(
            "grav_bin_3d",
            WGSL_GRAV_BIN_3D,
            &[
                (0, SlotKind::StorageRo),
                (1, SlotKind::StorageRo),
                (5, SlotKind::StorageRw),
                (6, SlotKind::PushUniformDyn),
            ],
        );
        let st_grav_force = mk(
            "grav_force_3d",
            WGSL_GRAV_FORCE_3D,
            &[
                (0, SlotKind::StorageRw),
                (1, SlotKind::StorageRo),
                (5, SlotKind::StorageRo),
                (6, SlotKind::PushUniformDyn),
            ],
        );

        let dev_name = if info.name.is_empty() {
            "WebGPU 3D Compute".to_string()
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

    pub fn poll_completed(&mut self, world: &mut ContinuumWorld3D) -> Option<f32> {
        let res = self.completed.borrow_mut().take()?;
        self.in_flight = false;
        let batch = res?;
        if world.gpu_dirty
            || world.state_epoch != batch.epoch
            || world.len().min(MAX_WEBGPU_PARTICLES_3D) != batch.n
        {
            return None;
        }
        let mut unpacked = Vec::with_capacity(batch.n);
        for k in 0..batch.n {
            unpacked.push(unpack_particle_3d(
                &batch.bytes[k * PARTICLE_BYTES..(k + 1) * PARTICLE_BYTES],
            ));
        }
        world.import_gpu_particles(&unpacked, batch.substeps, batch.dt);
        Some(batch.elapsed_ms)
    }

    pub fn submit_batch(
        &mut self,
        world: &mut ContinuumWorld3D,
        substeps: usize,
        dt: f32,
        ctx: &egui::Context,
    ) {
        let n = world.len().min(MAX_WEBGPU_PARTICLES_3D);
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
            self.upload_scratch.resize(n, GpuParticle3D::default());
            world.export_gpu_particles(&mut self.upload_scratch);
            self.upload_bytes.resize(n * PARTICLE_BYTES, 0);
            for (i, p) in self.upload_scratch.iter().enumerate() {
                pack_particle_3d(
                    p,
                    &mut self.upload_bytes[i * PARTICLE_BYTES..(i + 1) * PARTICLE_BYTES],
                );
            }
            self.queue
                .write_buffer(&self.particles_buf, 0, &self.upload_bytes);
            self.synced_len = n;
        }

        let (grav_min_span, grav_g) = world.gravity_domain_params();
        let mut push_all = vec![0u8; substeps * PUSH_STRIDE as usize];
        for s in 0..substeps {
            let step_idx = (world.step_count + s as u64).min(u32::MAX as u64) as u32;
            let bytes = pack_push_consts_3d(world, n as u32, step_idx, dt, grav_min_span, grav_g);
            let off = s * PUSH_STRIDE as usize;
            push_all[off..off + 64].copy_from_slice(&bytes);
        }
        self.queue.write_buffer(&self.push_buf, 0, &push_all);

        let groups_clear = (HASH_BUCKETS as u32).div_ceil(WORKGROUP_SIZE);
        let groups_grav_clear = (GRAV_SLOTS_3D as u32).div_ceil(WORKGROUP_SIZE);
        let groups_pts = (n as u32).div_ceil(WORKGROUP_SIZE);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("rssim3d_compute"),
            });
        for s in 0..substeps {
            let dyn_off = (s as u64 * PUSH_STRIDE) as u32;
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("rssim3d_substep"),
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

        let copy_bytes = (n * PARTICLE_BYTES) as u64;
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
                    *completed_ref.borrow_mut() = Some(Some(CompletedBatch3D {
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
