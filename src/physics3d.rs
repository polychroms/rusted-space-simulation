use std::sync::atomic::{AtomicU64, Ordering};

use glam::{Vec2, Vec3};

use crate::blueprint::{BuiltinProjectileBp, PixelBlueprint};
use crate::materials::MaterialId;
use crate::par::*;
use crate::physics::TelemetrySample;
use crate::scenarios::ProjectileShape;
use crate::scene::{ProjectileSpec, SceneSpec, TargetKind, TargetSpec};

static NEXT_WORLD3D_ID: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct GpuParticle3D {
    pub pos_mass: [f32; 4],   // x, y, z, mass
    pub vel_rho: [f32; 4],    // vx, vy, vz, rho
    pub acc_rho0: [f32; 4],   // ax, ay, az, rho0
    pub xsph_e: [f32; 4],     // xsph_x, xsph_y, xsph_z, energy
    pub stress_a: [f32; 4],   // s_xx, s_yy, s_xy, s_xz
    pub stress_b: [f32; 4],   // s_yz, sph_pressure, plastic_strain, damage
    pub thermo_det: [f32; 4], // temp, net_pressure, det_timer, det_age
    pub grav_shock: [f32; 4], // gx, gy, gz, shock_rate
    pub meta: [u32; 4],       // mat_id, body_id, det_state, seed
}

#[derive(Clone)]
pub struct WorldSnapshot3D {
    pub time_us: f32,
    pub step_count: u64,
    pub last_dt: f32,
    pub pos: Vec<Vec3>,
    pub vel: Vec<Vec3>,
    pub acc: Vec<Vec3>,
    pub xsph_dv: Vec<Vec3>,
    pub mass: Vec<f32>,
    pub rho0: Vec<f32>,
    pub rho: Vec<f32>,
    pub s_xx: Vec<f32>,
    pub s_yy: Vec<f32>,
    pub s_xy: Vec<f32>,
    pub s_xz: Vec<f32>,
    pub s_yz: Vec<f32>,
    pub sph_pressure: Vec<f32>,
    pub net_pressure: Vec<f32>,
    pub energy: Vec<f32>,
    pub temp: Vec<f32>,
    pub plastic_strain: Vec<f32>,
    pub damage: Vec<f32>,
    pub shock_rate: Vec<f32>,
    pub mat: Vec<MaterialId>,
    pub body_id: Vec<u16>,
    pub det_state: Vec<u8>,
    pub det_timer: Vec<f32>,
    pub det_age: Vec<f32>,
    pub seed: Vec<u32>,
    pub fractured_count: usize,
    pub melted_count: usize,
    pub detonated_count: usize,
    pub next_body_id: u16,
    pub history_len: usize,
}

pub struct TimelineRecorder3D {
    pub keyframes: Vec<WorldSnapshot3D>,
    pub active_index: Option<usize>,
    last_record_time: f32,
    max_keyframes: usize,
}

impl TimelineRecorder3D {
    pub fn new() -> Self {
        Self {
            keyframes: Vec::with_capacity(64),
            active_index: None,
            last_record_time: -10.0,
            max_keyframes: 64,
        }
    }

    pub fn reset_with_world(&mut self, world: &ContinuumWorld3D) {
        self.keyframes.clear();
        self.active_index = None;
        self.last_record_time = -10.0;
        if world.len() > 0 {
            self.keyframes.push(world.capture_snapshot());
            self.last_record_time = world.time_us;
        }
    }

    pub fn maybe_record(&mut self, world: &ContinuumWorld3D) {
        if world.len() == 0 {
            return;
        }
        if let Some(idx) = self.active_index.take() {
            if idx + 1 < self.keyframes.len() {
                self.keyframes.truncate(idx + 1);
            }
        }
        if self.keyframes.is_empty() || world.time_us - self.last_record_time >= 1.1 {
            if self.keyframes.len() >= self.max_keyframes && self.keyframes.len() > 4 {
                self.keyframes.remove(1);
            }
            self.keyframes.push(world.capture_snapshot());
            self.last_record_time = world.time_us;
        }
    }

    pub fn scrub_to(&mut self, idx: usize, world: &mut ContinuumWorld3D) {
        if idx < self.keyframes.len() {
            world.restore_snapshot(&self.keyframes[idx], false);
            self.active_index = Some(idx);
        }
    }

    pub fn commit_branch(&mut self, world: &mut ContinuumWorld3D) {
        if let Some(idx) = self.active_index.take() {
            if idx < self.keyframes.len() {
                world.restore_snapshot(&self.keyframes[idx], true);
                self.keyframes.truncate(idx + 1);
                self.last_record_time = world.time_us;
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct GravCell3D {
    mass: f32,
    com: Vec3,
}

#[derive(Clone, Copy, Default)]
struct StepOut3D {
    acc: Vec3,
    xsph: Vec3,
    drho: f32,
    de: f32,
    shock_comp: f32,
    symp_burn_dt: f32,
    gv_x: Vec3,
    gv_y: Vec3,
    gv_z: Vec3,
    neighbors: u16,
}

pub struct ContinuumWorld3D {
    pub dx: f32,
    pub h: f32,
    pub cutoff: f32,
    pub self_gravity: bool,
    pub grav_g: f32,
    pub down_gravity: f32,

    pub pos: Vec<Vec3>,
    pub vel: Vec<Vec3>,
    pub acc: Vec<Vec3>,
    pub grav_acc: Vec<Vec3>,
    pub xsph_dv: Vec<Vec3>,
    pub mass: Vec<f32>,
    pub rho0: Vec<f32>,
    pub rho: Vec<f32>,
    pub s_xx: Vec<f32>,
    pub s_yy: Vec<f32>,
    pub s_xy: Vec<f32>,
    pub s_xz: Vec<f32>,
    pub s_yz: Vec<f32>,
    pub sph_pressure: Vec<f32>,
    pub net_pressure: Vec<f32>,
    pub energy: Vec<f32>,
    pub temp: Vec<f32>,
    pub plastic_strain: Vec<f32>,
    pub damage: Vec<f32>,
    pub shock_rate: Vec<f32>,
    pub mat: Vec<MaterialId>,
    pub body_id: Vec<u16>,
    pub det_state: Vec<u8>,
    pub det_timer: Vec<f32>,
    pub det_age: Vec<f32>,
    pub seed: Vec<u32>,

    step_scratch: Vec<StepOut3D>,
    pub grid_cell_size: f32,
    grid_mask: usize,
    grid_head: Vec<i32>,
    grid_next: Vec<i32>,

    pub gpu_dirty: bool,
    pub world_id: u64,
    pub state_epoch: u64,

    pub time_us: f32,
    pub step_count: u64,
    pub last_dt: f32,
    pub fractured_count: usize,
    pub melted_count: usize,
    pub detonated_count: usize,
    pub next_body_id: u16,
    pub history: Vec<TelemetrySample>,
    last_history_time: f32,
}

impl ContinuumWorld3D {
    pub fn new(dx: f32) -> Self {
        let h = 1.25 * dx;
        let cutoff = 2.0 * h; // 2.50 * dx
        let buckets = 131_072usize;

        Self {
            dx,
            h,
            cutoff,
            self_gravity: false,
            grav_g: 0.0,
            down_gravity: 0.0,
            pos: Vec::new(),
            vel: Vec::new(),
            acc: Vec::new(),
            grav_acc: Vec::new(),
            xsph_dv: Vec::new(),
            mass: Vec::new(),
            rho0: Vec::new(),
            rho: Vec::new(),
            s_xx: Vec::new(),
            s_yy: Vec::new(),
            s_xy: Vec::new(),
            s_xz: Vec::new(),
            s_yz: Vec::new(),
            sph_pressure: Vec::new(),
            net_pressure: Vec::new(),
            energy: Vec::new(),
            temp: Vec::new(),
            plastic_strain: Vec::new(),
            damage: Vec::new(),
            shock_rate: Vec::new(),
            mat: Vec::new(),
            body_id: Vec::new(),
            det_state: Vec::new(),
            det_timer: Vec::new(),
            det_age: Vec::new(),
            seed: Vec::new(),
            step_scratch: Vec::new(),
            grid_cell_size: cutoff,
            grid_mask: buckets - 1,
            grid_head: vec![-1; buckets],
            grid_next: Vec::new(),
            gpu_dirty: true,
            world_id: NEXT_WORLD3D_ID.fetch_add(1, Ordering::Relaxed),
            state_epoch: 0,
            time_us: 0.0,
            step_count: 0,
            last_dt: 0.06,
            fractured_count: 0,
            melted_count: 0,
            detonated_count: 0,
            next_body_id: 1,
            history: Vec::with_capacity(400),
            last_history_time: -10.0,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.pos.len()
    }

    #[inline]
    pub fn particle_volume(&self) -> f32 {
        self.dx * self.dx * self.dx
    }

    #[inline]
    pub fn von_mises_gpa(&self, i: usize) -> f32 {
        let sx = self.s_xx[i];
        let sy = self.s_yy[i];
        let sz = -(sx + sy);
        let sxy = self.s_xy[i];
        let sxz = self.s_xz[i];
        let syz = self.s_yz[i];
        let j2 = 0.5 * (sx * sx + sy * sy + sz * sz) + sxy * sxy + sxz * sxz + syz * syz;
        (3.0 * j2).max(0.0).sqrt() * 100.0
    }

    pub fn alloc_body_id(&mut self) -> u16 {
        let id = self.next_body_id;
        self.next_body_id = self.next_body_id.wrapping_add(1).max(1);
        id
    }

    pub fn push_particle(
        &mut self,
        pos: Vec3,
        vel: Vec3,
        mat: MaterialId,
        body_id: u16,
        temp_override: Option<f32>,
    ) -> usize {
        if mat.is_gravity_material() {
            self.self_gravity = true;
            if self.grav_g <= 0.0 {
                self.grav_g = 6.0e-6;
            }
        }
        let props = mat.props();
        let m = props.rho0 * self.particle_volume();
        let t0 = temp_override.unwrap_or(if mat == MaterialId::WaterIce {
            150.0
        } else {
            293.0
        });
        let idx = self.pos.len();
        let mut s = (idx as u32)
            .wrapping_mul(0x9E37_79B9)
            ^ (body_id as u32).wrapping_mul(0x85EB_CA6B)
            ^ ((mat as u32).wrapping_mul(0xC2B2_AE35));
        s ^= s >> 16;
        s = s.wrapping_mul(0x7FEB_352D);
        s ^= s >> 15;

        self.pos.push(pos);
        self.vel.push(vel);
        self.acc.push(Vec3::ZERO);
        self.grav_acc.push(Vec3::ZERO);
        self.xsph_dv.push(Vec3::ZERO);
        self.mass.push(m);
        self.rho0.push(props.rho0);
        self.rho.push(props.rho0);
        self.s_xx.push(0.0);
        self.s_yy.push(0.0);
        self.s_xy.push(0.0);
        self.s_xz.push(0.0);
        self.s_yz.push(0.0);
        self.sph_pressure.push(0.0);
        self.net_pressure.push(0.0);
        self.energy.push(0.0);
        self.temp.push(t0);
        self.plastic_strain.push(0.0);
        self.damage.push(0.0);
        self.shock_rate.push(0.0);
        self.mat.push(mat);
        self.body_id.push(body_id);
        self.det_state.push(0);
        self.det_timer.push(0.0);
        self.det_age.push(0.0);
        self.seed.push(s);
        self.gpu_dirty = true;
        self.state_epoch = self.state_epoch.wrapping_add(1);
        idx
    }

    pub fn compute_cfl_dt(&self) -> f32 {
        let mut max_signal = 0.25f32;
        for i in 0..self.pos.len() {
            let m = self.mat[i].props();
            let c_eff = if self.det_state[i] == 2 {
                (m.detonation_vel * 0.72).max(0.55)
            } else {
                let comp = (self.rho[i] / self.rho0[i].max(1e-4) - 1.0).max(0.0);
                m.c0 * (1.0 + 1.5 * comp)
            };
            let v_mag = self.vel[i].length();
            let sig = c_eff + 1.5 * v_mag;
            if sig > max_signal {
                max_signal = sig;
            }
        }
        (0.28 * self.dx / max_signal).clamp(0.002, 0.14)
    }

    pub fn gravity_domain_params(&self) -> ([f32; 4], f32) {
        if self.pos.is_empty() {
            return ([-50.0, -50.0, -50.0, 100.0], self.grav_g);
        }
        let mut total_m = 0.0f32;
        let mut com = Vec3::ZERO;
        for i in 0..self.pos.len() {
            let p = self.pos[i];
            if p.is_finite() {
                let m = self.mass[i];
                total_m += m;
                com += p * m;
            }
        }
        if total_m <= 0.0 {
            return ([-50.0, -50.0, -50.0, 100.0], self.grav_g);
        }
        com /= total_m;
        let mut r2_sum = 0.0f32;
        for i in 0..self.pos.len() {
            let p = self.pos[i];
            if p.is_finite() {
                r2_sum += self.mass[i] * (p - com).length_squared();
            }
        }
        let r_rms = (r2_sum / total_m).sqrt();
        let half_span = (3.4 * r_rms).clamp(28.0, 600.0);
        (
            [
                com.x - half_span,
                com.y - half_span,
                com.z - half_span,
                2.0 * half_span,
            ],
            self.grav_g,
        )
    }

    pub fn capture_snapshot(&self) -> WorldSnapshot3D {
        WorldSnapshot3D {
            time_us: self.time_us,
            step_count: self.step_count,
            last_dt: self.last_dt,
            pos: self.pos.clone(),
            vel: self.vel.clone(),
            acc: self.acc.clone(),
            xsph_dv: self.xsph_dv.clone(),
            mass: self.mass.clone(),
            rho0: self.rho0.clone(),
            rho: self.rho.clone(),
            s_xx: self.s_xx.clone(),
            s_yy: self.s_yy.clone(),
            s_xy: self.s_xy.clone(),
            s_xz: self.s_xz.clone(),
            s_yz: self.s_yz.clone(),
            sph_pressure: self.sph_pressure.clone(),
            net_pressure: self.net_pressure.clone(),
            energy: self.energy.clone(),
            temp: self.temp.clone(),
            plastic_strain: self.plastic_strain.clone(),
            damage: self.damage.clone(),
            shock_rate: self.shock_rate.clone(),
            mat: self.mat.clone(),
            body_id: self.body_id.clone(),
            det_state: self.det_state.clone(),
            det_timer: self.det_timer.clone(),
            det_age: self.det_age.clone(),
            seed: self.seed.clone(),
            fractured_count: self.fractured_count,
            melted_count: self.melted_count,
            detonated_count: self.detonated_count,
            next_body_id: self.next_body_id,
            history_len: self.history.len(),
        }
    }

    pub fn restore_snapshot(&mut self, snap: &WorldSnapshot3D, truncate_history: bool) {
        let n = snap.pos.len();
        self.time_us = snap.time_us;
        self.step_count = snap.step_count;
        self.last_dt = snap.last_dt;
        self.pos.clone_from(&snap.pos);
        self.vel.clone_from(&snap.vel);
        self.acc.clone_from(&snap.acc);
        self.xsph_dv.clone_from(&snap.xsph_dv);
        self.grav_acc.resize(n, Vec3::ZERO);
        self.step_scratch.resize(n, StepOut3D::default());
        self.grid_next.resize(n, -1);
        self.mass.clone_from(&snap.mass);
        self.rho0.clone_from(&snap.rho0);
        self.rho.clone_from(&snap.rho);
        self.s_xx.clone_from(&snap.s_xx);
        self.s_yy.clone_from(&snap.s_yy);
        self.s_xy.clone_from(&snap.s_xy);
        self.s_xz.clone_from(&snap.s_xz);
        self.s_yz.clone_from(&snap.s_yz);
        self.sph_pressure.clone_from(&snap.sph_pressure);
        self.net_pressure.clone_from(&snap.net_pressure);
        self.energy.clone_from(&snap.energy);
        self.temp.clone_from(&snap.temp);
        self.plastic_strain.clone_from(&snap.plastic_strain);
        self.damage.clone_from(&snap.damage);
        self.shock_rate.clone_from(&snap.shock_rate);
        self.mat.clone_from(&snap.mat);
        self.body_id.clone_from(&snap.body_id);
        self.det_state.clone_from(&snap.det_state);
        self.det_timer.clone_from(&snap.det_timer);
        self.det_age.clone_from(&snap.det_age);
        self.seed.clone_from(&snap.seed);
        self.fractured_count = snap.fractured_count;
        self.melted_count = snap.melted_count;
        self.detonated_count = snap.detonated_count;
        self.next_body_id = snap.next_body_id;
        if truncate_history && self.history.len() > snap.history_len {
            self.history.truncate(snap.history_len);
            self.last_history_time = self.history.last().map_or(-10.0, |h| h.time_us);
        }
        self.gpu_dirty = true;
        self.state_epoch = self.state_epoch.wrapping_add(1);
    }

    pub fn export_gpu_particles(&mut self, dst: &mut [GpuParticle3D]) {
        let n = self.len().min(dst.len());
        if self.self_gravity && self.grav_g > 0.0 {
            self.update_self_gravity();
        } else {
            self.grav_acc.fill(Vec3::ZERO);
        }
        for (i, slot) in dst.iter_mut().enumerate().take(n) {
            *slot = GpuParticle3D {
                pos_mass: [self.pos[i].x, self.pos[i].y, self.pos[i].z, self.mass[i]],
                vel_rho: [self.vel[i].x, self.vel[i].y, self.vel[i].z, self.rho[i]],
                acc_rho0: [self.acc[i].x, self.acc[i].y, self.acc[i].z, self.rho0[i]],
                xsph_e: [
                    self.xsph_dv[i].x,
                    self.xsph_dv[i].y,
                    self.xsph_dv[i].z,
                    self.energy[i],
                ],
                stress_a: [self.s_xx[i], self.s_yy[i], self.s_xy[i], self.s_xz[i]],
                stress_b: [
                    self.s_yz[i],
                    self.sph_pressure[i],
                    self.plastic_strain[i],
                    self.damage[i],
                ],
                thermo_det: [
                    self.temp[i],
                    self.net_pressure[i],
                    self.det_timer[i],
                    self.det_age[i],
                ],
                grav_shock: [
                    self.grav_acc[i].x,
                    self.grav_acc[i].y,
                    self.grav_acc[i].z,
                    self.shock_rate[i],
                ],
                meta: [
                    self.mat[i] as u32,
                    self.body_id[i] as u32,
                    self.det_state[i] as u32,
                    self.seed[i],
                ],
            };
        }
        self.gpu_dirty = false;
    }

    pub fn import_gpu_particles(&mut self, src: &[GpuParticle3D], substeps: usize, dt: f32) {
        let n = self.len().min(src.len());
        let mut melted = 0usize;
        let mut detonated = 0usize;
        let mut fractured = 0usize;
        for (i, p) in src.iter().enumerate().take(n) {
            self.pos[i] = Vec3::new(p.pos_mass[0], p.pos_mass[1], p.pos_mass[2]);
            self.vel[i] = Vec3::new(p.vel_rho[0], p.vel_rho[1], p.vel_rho[2]);
            self.rho[i] = p.vel_rho[3];
            self.acc[i] = Vec3::new(p.acc_rho0[0], p.acc_rho0[1], p.acc_rho0[2]);
            self.xsph_dv[i] = Vec3::new(p.xsph_e[0], p.xsph_e[1], p.xsph_e[2]);
            self.energy[i] = p.xsph_e[3];
            self.s_xx[i] = p.stress_a[0];
            self.s_yy[i] = p.stress_a[1];
            self.s_xy[i] = p.stress_a[2];
            self.s_xz[i] = p.stress_a[3];
            self.s_yz[i] = p.stress_b[0];
            self.sph_pressure[i] = p.stress_b[1];
            self.plastic_strain[i] = p.stress_b[2];
            self.damage[i] = p.stress_b[3];
            self.temp[i] = p.thermo_det[0];
            self.net_pressure[i] = p.thermo_det[1];
            self.det_timer[i] = p.thermo_det[2];
            self.det_age[i] = p.thermo_det[3];
            self.grav_acc[i] = Vec3::new(p.grav_shock[0], p.grav_shock[1], p.grav_shock[2]);
            self.shock_rate[i] = p.grav_shock[3];
            self.det_state[i] = p.meta[2] as u8;

            let mp = self.mat[i].props();
            if self.temp[i] >= mp.melt_temp {
                melted += 1;
            }
            if self.det_state[i] == 2 {
                detonated += 1;
            } else if self.damage[i] >= 0.70 {
                fractured += 1;
            }
        }
        self.melted_count = melted;
        self.detonated_count = detonated;
        self.fractured_count = fractured;
        self.last_dt = dt;
        self.time_us += dt * substeps as f32;
        self.step_count += substeps as u64;
        self.state_epoch = self.state_epoch.wrapping_add(1);

        if self.time_us - self.last_history_time >= 0.45 {
            self.record_telemetry();
            self.last_history_time = self.time_us;
        }
    }

    #[inline]
    fn hash_cell_3d(cx: i32, cy: i32, cz: i32, mask: usize) -> usize {
        let ux = (cx as u32).wrapping_mul(0x9E37_79B1);
        let uy = (cy as u32).wrapping_mul(0x85EB_CA77);
        let uz = (cz as u32).wrapping_mul(0xC2B2_AE3D);
        let mut hv = ux ^ (uy.wrapping_add(0x27D4_EB2F).wrapping_add(ux << 6).wrapping_add(ux >> 2));
        hv ^= uz.wrapping_add(0x1656_67B1).wrapping_add(hv << 5).wrapping_add(hv >> 3);
        (hv as usize) & mask
    }

    fn rebuild_spatial_grid(&mut self) {
        self.grid_head.fill(-1);
        self.grid_next.resize(self.pos.len(), -1);
        let cs = self.grid_cell_size;
        let mask = self.grid_mask;
        for (i, &p) in self.pos.iter().enumerate() {
            if !p.is_finite() {
                self.grid_next[i] = -1;
                continue;
            }
            let cx = (p.x / cs).floor() as i32;
            let cy = (p.y / cs).floor() as i32;
            let cz = (p.z / cs).floor() as i32;
            let b = Self::hash_cell_3d(cx, cy, cz, mask);
            self.grid_next[i] = self.grid_head[b];
            self.grid_head[b] = i as i32;
        }
    }

    pub fn step(&mut self, dt: f32) {
        let n = self.pos.len();
        if n == 0 {
            return;
        }
        self.last_dt = dt;
        if self.step_scratch.len() != n {
            self.step_scratch.resize(n, StepOut3D::default());
        }

        // 1. Velocity-Verlet first half-kick + XSPH drift
        if self.step_count > 0 {
            let half_dt = 0.5 * dt;
            let dt_safe = dt.max(1e-4);
            let max_dv = 0.45 * self.dx / dt_safe;
            let max_step = 0.65 * self.dx;
            self.pos
                .par_iter_mut()
                .zip(self.vel.par_iter_mut())
                .zip(self.acc.par_iter())
                .zip(self.xsph_dv.par_iter())
                .for_each(|(((pos, vel), acc), xsph)| {
                    if !vel.is_finite() {
                        *vel = Vec3::ZERO;
                    }
                    let dv = if acc.is_finite() {
                        (*acc * half_dt).clamp_length_max(max_dv)
                    } else {
                        Vec3::ZERO
                    };
                    *vel = (*vel + dv).clamp_length_max(15.0);
                    let xs = if xsph.is_finite() {
                        xsph.clamp_length_max(3.0)
                    } else {
                        Vec3::ZERO
                    };
                    let dp = ((*vel + xs) * dt).clamp_length_max(max_step);
                    if pos.is_finite() {
                        *pos += dp;
                    }
                });
        }

        // 2. 3D Spatial Hash + EOS
        self.rebuild_spatial_grid();
        let rho_ref = &self.rho;
        let rho0_ref = &self.rho0;
        let e_ref = &self.energy;
        let temp_ref = &self.temp;
        let dmg_ref = &self.damage;
        let mat_ref = &self.mat;
        let det_ref = &self.det_state;

        self.sph_pressure
            .par_iter_mut()
            .enumerate()
            .for_each(|(i, p_out)| {
                let mat_id = mat_ref[i];
                let m = mat_id.props();
                let rho = rho_ref[i];
                let rho0 = rho0_ref[i].max(1e-4);
                let e = e_ref[i];
                if det_ref[i] == 2 {
                    let v_rel = (rho0 / rho.max(1e-4)).clamp(0.52, 16.0);
                    let [a, b, r1, r2, omega] = mat_id.jwl_params();
                    let p_jwl = a * (1.0 - omega / (r1 * v_rel)) * (-r1 * v_rel).exp()
                        + b * (1.0 - omega / (r2 * v_rel)) * (-r2 * v_rel).exp()
                        + omega * rho * e;
                    *p_out = p_jwl.clamp(0.0, 1.80);
                } else {
                    let mu = (rho / rho0 - 1.0).clamp(-0.16, 0.72);
                    let k1 = rho0 * m.c0 * m.c0;
                    let p_cold = if mu >= 0.0 {
                        let s = m.hugoniot_s;
                        let k2 = k1 * (2.0 * s - 1.0);
                        let k3 = k1 * s * (3.0 * s - 1.0);
                        k1 * mu + k2 * mu * mu + k3 * mu * mu * mu
                    } else {
                        k1 * mu
                    };
                    let e_vap = (12.0 * m.cv * (m.melt_temp - 300.0).max(200.0)).max(0.05);
                    let gamma_eff = 0.45 + (m.gamma0 - 0.45) / (1.0 + e.max(0.0) / e_vap);
                    let vapor_frac = ((e - 0.45 * e_vap) / (0.55 * e_vap)).clamp(0.0, 1.0);
                    let cond_expand_gate = if rho >= rho0 {
                        1.0
                    } else {
                        ((rho / rho0 - 0.92) / 0.08).clamp(0.0, 1.0)
                    };
                    let th_gate = cond_expand_gate + (1.0 - cond_expand_gate) * vapor_frac;
                    let p_th = gamma_eff * rho.min(rho0) * e * th_gate;
                    let dmg = dmg_ref[i].clamp(0.0, 1.0);
                    let melt_soft =
                        ((temp_ref[i] - 300.0) / (m.melt_temp - 300.0).max(50.0)).clamp(0.0, 1.0);
                    let min_tens = -m.spall_strength * (1.0 - dmg) * (1.0 - melt_soft);
                    *p_out = (p_cold + p_th).clamp(min_tens, 8.00);
                }
            });

        // 3. Optional 3D Self-Gravity
        if self.self_gravity && self.grav_g > 0.0 {
            if self.step_count.is_multiple_of(8) {
                self.update_self_gravity();
            }
        } else if self.step_count == 0 {
            self.grav_acc.fill(Vec3::ZERO);
        }

        // 4. Parallel 3D Continuum Cauchy-Stress & Velocity-Gradient Pass
        let dx_val = self.dx;
        let h = self.h;
        let h2 = h * h;
        let cutoff = self.cutoff;
        let cutoff_sq = cutoff * cutoff;
        let cutoff3 = cutoff_sq * cutoff;
        let pi_c = std::f32::consts::PI;
        let w_norm = 21.0 / (2.0 * pi_c * cutoff3);
        let dw_norm = -210.0 / (pi_c * cutoff3 * cutoff);
        let q_ref = (dx_val / cutoff).clamp(0.05, 0.95);
        let omq_ref = 1.0 - q_ref;
        let w_ref =
            (w_norm * omq_ref * omq_ref * omq_ref * omq_ref * (1.0 + 4.0 * q_ref)).max(1e-6);

        let d_contact = 0.88 * dx_val;
        let d_hit = 1.05 * dx_val;
        let d_rubble = 1.12 * dx_val;
        let d_core = 0.94 * dx_val;
        let area_c = 0.94 * dx_val * dx_val;

        let pos_ref = &self.pos;
        let vel_ref = &self.vel;
        let grav_ref = &self.grav_acc;
        let mass_ref = &self.mass;
        let rho_ref = &self.rho;
        let rho0_ref = &self.rho0;
        let temp_ref = &self.temp;
        let dmg_ref = &self.damage;
        let mat_ref = &self.mat;
        let det_ref = &self.det_state;
        let det_age_ref = &self.det_age;
        let s_xx_ref = &self.s_xx;
        let s_yy_ref = &self.s_yy;
        let s_xy_ref = &self.s_xy;
        let s_xz_ref = &self.s_xz;
        let s_yz_ref = &self.s_yz;
        let p_ref = &self.sph_pressure;
        let body_ref = &self.body_id;
        let grid_head = &self.grid_head;
        let grid_next = &self.grid_next;
        let grid_mask = self.grid_mask;
        let grid_cell_size = self.grid_cell_size;
        let down_grav = self.down_gravity;
        let self_grav_on = self.self_gravity && self.grav_g > 0.0;

        self.step_scratch
            .par_iter_mut()
            .enumerate()
            .for_each(|(i, out)| {
                let pi = pos_ref[i];
                let vi = vel_ref[i];
                let rho_i = rho_ref[i];
                let rho0_i = rho0_ref[i];
                let temp_i = temp_ref[i];
                let press_i = p_ref[i];
                let dmg_i = dmg_ref[i].clamp(0.0, 1.0);
                let mass_i = mass_ref[i];
                let mat_i = mat_ref[i];
                let m_i = mat_i.props();
                let body_i = body_ref[i];
                let det_i = det_ref[i];
                let z_i = if det_i == 2 {
                    rho_i * 0.22
                } else {
                    rho_i * m_i.c0
                };
                let melt_i = if temp_i >= m_i.melt_temp {
                    1.0
                } else {
                    ((temp_i - 300.0) / (m_i.melt_temp - 300.0).max(50.0)).clamp(0.0, 1.0)
                };
                let intact_i = if det_i == 2 {
                    0.0
                } else {
                    (1.0 - dmg_i) * (1.0 - melt_i * melt_i.sqrt())
                };
                let s_ixx = s_xx_ref[i] * intact_i;
                let s_iyy = s_yy_ref[i] * intact_i;
                let s_izz = -(s_ixx + s_iyy);
                let s_ixy = s_xy_ref[i] * intact_i;
                let s_ixz = s_xz_ref[i] * intact_i;
                let s_iyz = s_yz_ref[i] * intact_i;

                let cx = (pi.x / grid_cell_size).floor() as i32;
                let cy = (pi.y / grid_cell_size).floor() as i32;
                let cz = (pi.z / grid_cell_size).floor() as i32;

                let mut acc_i = Vec3::new(0.0, -down_grav, 0.0);
                if self_grav_on {
                    acc_i += grav_ref[i];
                }
                let grav_active = (self_grav_on && grav_ref[i].length_squared() > 1e-12)
                    || down_grav.abs() > 1e-6;
                let mut xsph = Vec3::ZERO;
                let mut drho = 0.0f32;
                let mut de = 0.0f32;
                let mut shock_comp = 0.0f32;
                let mut symp_burn_dt = 0.0f32;
                let mut gv_x = Vec3::ZERO;
                let mut gv_y = Vec3::ZERO;
                let mut gv_z = Vec3::ZERO;
                let mut c_drho = 0.0f32;
                let mut c_gv_x = Vec3::ZERO;
                let mut c_gv_y = Vec3::ZERO;
                let mut c_gv_z = Vec3::ZERO;
                let mut c_w_sum = 0.0f32;
                let mut m_diag = Vec3::ZERO;
                let mut neighbors = 0u16;
                let can_symp = m_i.is_energetic && det_i == 0;
                let i_ductile = m_i.is_ductile();

                for dz_c in -1..=1 {
                    for dy_c in -1..=1 {
                        for dx_c in -1..=1 {
                            let bucket = Self::hash_cell_3d(cx + dx_c, cy + dy_c, cz + dz_c, grid_mask);
                            let mut j_i32 = grid_head[bucket];
                            let mut guard = 0;
                            while j_i32 >= 0 && guard < 384 {
                                guard += 1;
                                let j = j_i32 as usize;
                                j_i32 = grid_next[j];
                                if i == j {
                                    continue;
                                }

                                let xij = pi - pos_ref[j];
                                let r2 = xij.length_squared();
                                if r2 >= cutoff_sq || r2 < 1e-10 {
                                    continue;
                                }

                                let r = r2.sqrt();
                                let nij = xij / r;
                                let vj = vel_ref[j];
                                let vij = vi - vj;
                                let rho_j = rho_ref[j];
                                let rho0_j = rho0_ref[j];
                                let temp_j = temp_ref[j];
                                let press_j = p_ref[j];
                                let dmg_j = dmg_ref[j].clamp(0.0, 1.0);
                                let mj = mass_ref[j];
                                let m_j = mat_ref[j].props();
                                let body_j = body_ref[j];
                                let det_j = det_ref[j];

                                if can_symp {
                                    if det_j == 2 && det_age_ref[j] < 4.0 && r < 2.25 * dx_val {
                                        let arrival =
                                            (r / m_i.detonation_vel.max(0.25)).max(0.015);
                                        if symp_burn_dt == 0.0 || arrival < symp_burn_dt {
                                            symp_burn_dt = arrival;
                                        }
                                    } else if mat_i == MaterialId::ImpactFuze
                                        && body_i != body_j
                                        && det_j != 2
                                        && r < 1.02 * dx_val
                                        && vij.length() > 0.015
                                    {
                                        symp_burn_dt = 0.015;
                                    }
                                }

                                let melt_j = if temp_j >= m_j.melt_temp {
                                    1.0
                                } else {
                                    ((temp_j - 300.0) / (m_j.melt_temp - 300.0).max(50.0))
                                        .clamp(0.0, 1.0)
                                };
                                let intact_j = if det_j == 2 {
                                    0.0
                                } else {
                                    (1.0 - dmg_j) * (1.0 - melt_j * melt_j.sqrt())
                                };
                                let c_coh = if body_i == body_j && det_i != 2 && det_j != 2 {
                                    intact_i * intact_j
                                } else {
                                    0.0
                                };

                                if c_coh <= 0.03 && det_i != 2 && det_j != 2 {
                                    let vn_pre = vij.dot(nij);
                                    let mut d_pair = d_hit;
                                    if body_i == body_j {
                                        if melt_i > 0.65 && melt_j > 0.65 {
                                            d_pair = 1.22 * dx_val;
                                        } else if grav_active && vn_pre < -1e-4 {
                                            d_pair = d_rubble;
                                        }
                                    }
                                    if r >= d_pair {
                                        continue;
                                    }
                                    neighbors = neighbors.saturating_add(1);
                                    let z_j = rho_j * m_j.c0;
                                    let w_visc_i = z_j / (z_i + z_j).max(1e-5);
                                    let cbar = 0.5 * (m_i.c0 + m_j.c0);
                                    let ramp = ((d_pair - r) / (0.09 * dx_val)).clamp(0.0, 1.0);
                                    let vn = vn_pre;
                                    let v_close = (-vn).max(0.0);
                                    let z_sum = (z_i + z_j).max(1e-5);
                                    let z_eff = (z_i * z_j) / z_sum;
                                    let m_red = (mass_i * mj) / (mass_i + mj).max(1e-6);

                                    let p_i_pos = press_i.max(0.0);
                                    let p_j_pos = press_j.max(0.0);
                                    let p_eos_avg = (z_j * p_i_pos + z_i * p_j_pos) / z_sum;
                                    let p_riemann = ((z_j * p_i_pos
                                        + z_i * p_j_pos
                                        + z_i * z_j * (-vn))
                                        / z_sum)
                                        .max(0.0);
                                    let p_quad = if v_close > 0.0 {
                                        let rho_red = (rho_i * rho_j) / (rho_i + rho_j).max(1e-5);
                                        let s_bar = 0.5 * (m_i.hugoniot_s + m_j.hugoniot_s);
                                        0.5 * rho_red * s_bar * v_close * v_close
                                    } else {
                                        0.0
                                    };

                                    let f_eos_part = p_eos_avg * area_c * ramp;
                                    let f_visc_raw = if v_close > 0.0 {
                                        (z_eff * v_close + p_quad) * area_c * ramp
                                    } else {
                                        0.0
                                    };
                                    let f_visc_cap = 0.45 * m_red * v_close / dt.max(1e-4);
                                    let f_visc = f_visc_raw.min(f_visc_cap);
                                    let f_eos_used = if vn >= 0.0 {
                                        p_riemann * area_c * ramp
                                    } else {
                                        f_eos_part
                                    };

                                    let solid_f = (1.0 - melt_i).min(1.0 - melt_j);
                                    let f_core = if r < d_core {
                                        let ov_c = (d_core - r) / d_core;
                                        let k_i = rho0_i * m_i.c0 * m_i.c0;
                                        let k_j = rho0_j * m_j.c0 * m_j.c0;
                                        let k_eff = (2.0 * k_i * k_j) / (k_i + k_j).max(1e-5);
                                        k_eff * (0.28 + 0.50 * solid_f) * ov_c * ov_c * area_c
                                    } else {
                                        0.0
                                    };

                                    let f_n_raw = f_eos_used + f_visc + f_core;
                                    let f_n_cap = m_red * (1.25 * v_close + 0.45 * cbar)
                                        / dt.max(1e-4)
                                        + f_eos_part;
                                    let f_n = f_n_raw.min(f_n_cap);
                                    let a_n = f_n / mass_i.max(1e-6);
                                    acc_i += nij * a_n;

                                    if !grav_active || v_close > 0.022 || vn > 0.022 {
                                        de += w_visc_i * (-f_eos_used * vn + 0.5 * f_visc * v_close)
                                            / mass_i.max(1e-6);
                                    }
                                    if ((!grav_active && temp_i.max(temp_j) > 450.0)
                                        || (grav_active && temp_i.max(temp_j) > 1600.0))
                                        && (temp_j - temp_i).abs() > 80.0
                                    {
                                        de += 2.2e-7
                                            * ramp
                                            * (temp_j - temp_i)
                                            * (mj / (mass_i + mj).max(1e-6));
                                    }
                                    if body_i == body_j
                                        && melt_i > 0.75
                                        && melt_j > 0.75
                                        && r > 0.98 * dx_val
                                        && r < 1.22 * dx_val
                                    {
                                        let phase_liq =
                                            (pi_c * (r - 0.98 * dx_val) / (0.24 * dx_val)).sin();
                                        let m_pair_liq = (2.0 * mj) / (mass_i + mj).max(1e-6);
                                        acc_i -= nij
                                            * (0.0014 * cbar * cbar / dx_val.max(0.05))
                                            * phase_liq
                                            * m_pair_liq;
                                    }

                                    c_w_sum += ramp;
                                    if grav_active {
                                        c_drho += rho_i * w_visc_i * (-vn / dx_val) * ramp;
                                    }
                                    if v_close > 0.0 {
                                        if !grav_active {
                                            c_drho += rho_i * w_visc_i * (v_close / dx_val) * ramp;
                                        }
                                        shock_comp += (v_close / cbar.max(0.05)) * ramp;
                                        let g_c = -(w_visc_i * v_close / dx_val) * ramp;
                                        c_gv_x += nij * (nij.x * g_c);
                                        c_gv_y += nij * (nij.y * g_c);
                                        c_gv_z += nij * (nij.z * g_c);
                                    }

                                    let vt = vij - nij * vn;
                                    let vt_len = vt.length();
                                    if vt_len > 1e-5 && f_n > 0.0 && solid_f > 0.05 {
                                        let mu_f = 0.5 * (m_i.friction + m_j.friction) * solid_f;
                                        let a_fric = (mu_f * a_n).min(
                                            0.30 * (2.0 * mj / (mass_i + mj).max(1e-6)) * vt_len
                                                / dt.max(1e-4),
                                        );
                                        acc_i -= (vt / vt_len) * a_fric;
                                        de += 0.25 * a_fric * vt_len;
                                    }

                                    xsph +=
                                        0.03 * ramp * (mj / (mass_i + mj).max(1e-6)) * (vj - vi);
                                    continue;
                                }

                                // REGIME A & B
                                neighbors = neighbors.saturating_add(1);
                                let q = r / cutoff;
                                let omq = 1.0 - q;
                                let omq3 = omq * omq * omq;
                                let w = w_norm * omq3 * omq * (1.0 + 4.0 * q);
                                let dw_dr = dw_norm * q * omq3;
                                let grad_w = nij * dw_dr;

                                let z_j = if det_j == 2 {
                                    rho_j * 0.22
                                } else {
                                    rho_j * m_j.c0
                                };
                                let w_visc_i = z_j / (z_i + z_j).max(1e-5);
                                let coh_gate = if c_coh > 0.03 && r > d_hit {
                                    ((c_coh - 0.03) / 0.32).clamp(0.0, 1.0)
                                } else {
                                    1.0
                                };

                                let rho_vol_j = if det_j == 2 {
                                    rho_j.max(0.35 * rho0_j)
                                } else {
                                    rho_j
                                };
                                let vol_j = (mj / rho_vol_j.max(1e-5)) * coh_gate;
                                let vij_dot_gradw = vij.dot(grad_w);
                                let gas_solid_comp = if det_i != 2 && det_j == 2 {
                                    (2.0 * w_visc_i).min(1.0)
                                } else {
                                    1.0
                                };
                                drho += gas_solid_comp * rho_i * vol_j * vij_dot_gradw;

                                let cbar = 0.5 * (m_i.c0 + m_j.c0);
                                if det_i == det_j && mat_i == mat_ref[j] {
                                    let comp_diff =
                                        (rho_j / rho0_j.max(1e-4)) - (rho_i / rho0_i.max(1e-4));
                                    let pos_kf = (r * (-dw_dr)) / (r2 + 0.01 * h2);
                                    drho +=
                                        0.12 * h * cbar * rho0_i * vol_j * 2.0 * comp_diff * pos_kf;
                                }

                                let vij_dot_xij = vij.dot(xij);
                                let p_visc = if vij_dot_xij < 0.0 {
                                    let mu_v = (h * vij_dot_xij) / (r2 + 0.01 * h2);
                                    let rho_harm =
                                        (2.0 * rho_i * rho_j) / (rho_i + rho_j).max(1e-4);
                                    shock_comp += (-mu_v) * vol_j * w * cutoff;
                                    (rho_harm * (-1.05 * cbar * mu_v + 2.00 * mu_v * mu_v)).max(0.0)
                                } else {
                                    0.0
                                };

                                if c_coh > 0.03 {
                                    let vji = vj - vi;
                                    let wg = vol_j * c_coh;
                                    gv_x += grad_w * (vji.x * wg);
                                    gv_y += grad_w * (vji.y * wg);
                                    gv_z += grad_w * (vji.z * wg);
                                    m_diag += (-xij) * grad_w * wg;

                                    let s_jxx = s_xx_ref[j] * intact_j;
                                    let s_jyy = s_yy_ref[j] * intact_j;
                                    let s_jzz = -(s_jxx + s_jyy);
                                    let s_jxy = s_xy_ref[j] * intact_j;
                                    let s_jxz = s_xz_ref[j] * intact_j;
                                    let s_jyz = s_yz_ref[j] * intact_j;

                                    let sig_xx_i = -press_i + s_ixx;
                                    let sig_yy_i = -press_i + s_iyy;
                                    let sig_zz_i = -press_i + s_izz;
                                    let sig_xx_j = -press_j + s_jxx;
                                    let sig_yy_j = -press_j + s_jyy;
                                    let sig_zz_j = -press_j + s_jzz;

                                    let inv_rho_i = 1.0 / rho_i.max(1e-5);
                                    let tens_sig_i = sig_xx_i.max(sig_yy_i.max(sig_zz_i)).max(0.0);
                                    let tens_sig_j = sig_xx_j.max(sig_yy_j.max(sig_zz_j)).max(0.0);
                                    let fij = (w / w_ref).clamp(0.0, 1.25);
                                    let fij2 = fij * fij;
                                    let r_art_sig = 0.30 * (tens_sig_i + tens_sig_j) * fij2 * fij2;

                                    let t_xx = sig_xx_i + sig_xx_j - r_art_sig - p_visc;
                                    let t_yy = sig_yy_i + sig_yy_j - r_art_sig - p_visc;
                                    let t_zz = sig_zz_i + sig_zz_j - r_art_sig - p_visc;
                                    let t_xy = s_ixy + s_jxy;
                                    let t_xz = s_ixz + s_jxz;
                                    let t_yz = s_iyz + s_jyz;

                                    acc_i += (inv_rho_i * vol_j)
                                        * Vec3::new(
                                            t_xx * grad_w.x + t_xy * grad_w.y + t_xz * grad_w.z,
                                            t_xy * grad_w.x + t_yy * grad_w.y + t_yz * grad_w.z,
                                            t_xz * grad_w.x + t_yz * grad_w.y + t_zz * grad_w.z,
                                        );
                                    de += inv_rho_i
                                        * vol_j
                                        * (press_i.max(0.0) + w_visc_i * p_visc)
                                        * vij_dot_gradw;

                                    let v0_bar = 0.5
                                        * (mass_i / rho0_i.max(1e-4) + mj / rho0_j.max(1e-4));
                                    let inv_mass_i = 1.0 / mass_i.max(1e-6);
                                    let cross_bond = (i_ductile && m_j.is_ductile())
                                        || (!m_i.is_energetic
                                            && !m_j.is_energetic
                                            && (i_ductile || m_j.is_ductile()));
                                    if r < d_contact {
                                        let ov = 1.0 - r / d_contact;
                                        let k_i = rho0_i * m_i.c0 * m_i.c0;
                                        let k_j = rho0_j * m_j.c0 * m_j.c0;
                                        let k_harm = (2.0 * k_i * k_j) / (k_i + k_j).max(1e-5);
                                        let f_rep =
                                            (1.15 * k_harm / d_contact) * ov * ov * v0_bar;
                                        acc_i += nij * (f_rep * inv_mass_i);
                                    } else if cross_bond && r > 1.14 * dx_val && r < 1.58 * dx_val {
                                        let phase_s =
                                            (pi_c * (r - 1.14 * dx_val) / (0.44 * dx_val)).sin();
                                        let y_coh = if i_ductile && m_j.is_ductile() {
                                            m_i.yield_strength.min(m_j.yield_strength)
                                                + 0.38 * m_i.spall_strength.min(m_j.spall_strength)
                                        } else {
                                            0.38 * m_i.spall_strength.min(m_j.spall_strength)
                                        };
                                        let f_coh = (1.10 * c_coh * y_coh / dx_val)
                                            * phase_s
                                            * v0_bar
                                            * coh_gate;
                                        acc_i -= nij * (f_coh * inv_mass_i);
                                    }
                                    xsph += (0.065 * c_coh + 0.012) * vol_j * (vj - vi) * w;
                                } else {
                                    let p_pos_i = press_i.max(0.0);
                                    let p_pos_j = press_j.max(0.0);
                                    let rho_vol_i = if det_i == 2 {
                                        rho_i.max(0.35 * rho0_i)
                                    } else {
                                        rho_i.max(1e-5)
                                    };
                                    let inv_rho_v_i = 1.0 / rho_vol_i.max(1e-5);
                                    let refl_mult = if (det_i == 2) != (det_j == 2)
                                        && mat_i != MaterialId::ImpactFuze
                                        && mat_ref[j] != MaterialId::ImpactFuze
                                    {
                                        let (z_sol, z_g) =
                                            if det_i == 2 { (z_j, z_i) } else { (z_i, z_j) };
                                        let refl = (2.0 * z_sol / (z_sol + z_g).max(1e-5))
                                            .clamp(1.0, 2.0);
                                        2.45 * refl
                                    } else {
                                        1.0
                                    };
                                    acc_i -= (inv_rho_v_i
                                        * vol_j
                                        * (refl_mult * (p_pos_i + p_pos_j) + p_visc))
                                        * grad_w;
                                    de += (1.0 / rho_i.max(1e-5))
                                        * vol_j
                                        * (p_pos_i + w_visc_i * p_visc)
                                        * vij_dot_gradw;

                                    if (det_i == 2) != (det_j == 2)
                                        && r < 0.92 * dx_val
                                        && mat_i != MaterialId::ImpactFuze
                                        && mat_ref[j] != MaterialId::ImpactFuze
                                    {
                                        let v_close_g = (-vij.dot(nij)).max(0.0);
                                        if v_close_g > 0.0 {
                                            let ramp_g = ((0.92 * dx_val - r) / (0.22 * dx_val))
                                                .clamp(0.0, 1.0);
                                            let m_red_g = (mass_i * mj) / (mass_i + mj).max(1e-6);
                                            let rho_g = if det_i == 2 { rho_i } else { rho_j };
                                            let p_stag = 1.65 * rho_g * v_close_g * v_close_g
                                                + 0.5 * (p_pos_i + p_pos_j);
                                            let f_stag_raw = p_stag * area_c * ramp_g;
                                            let f_stag_cap =
                                                1.25 * m_red_g * v_close_g / dt.max(1e-4);
                                            let f_stag = f_stag_raw.min(f_stag_cap);
                                            acc_i += nij * (f_stag / mass_i.max(1e-6));
                                            de += w_visc_i * (0.06 * f_stag * v_close_g)
                                                / mass_i.max(1e-6);
                                        }
                                    }

                                    xsph += 0.022 * vol_j * (vj - vi) * w;
                                }
                            }
                        }
                    }
                }

                let tr_m = m_diag.x + m_diag.y + m_diag.z;
                if m_diag.x > 0.28 && m_diag.y > 0.28 && m_diag.z > 0.28 {
                    let sc = (Vec3::ONE / m_diag).clamp(Vec3::splat(0.5), Vec3::splat(2.2));
                    gv_x *= sc;
                    gv_y *= sc;
                    gv_z *= sc;
                } else if tr_m > 0.35 {
                    let sc = (3.0 / tr_m).clamp(1.0, 2.6);
                    gv_x *= sc;
                    gv_y *= sc;
                    gv_z *= sc;
                }
                if c_w_sum > 0.0 {
                    let c_norm = 0.95 / c_w_sum.max(1.0);
                    drho += c_drho * c_norm;
                    gv_x += c_gv_x * c_norm;
                    gv_y += c_gv_y * c_norm;
                    gv_z += c_gv_z * c_norm;
                }

                *out = StepOut3D {
                    acc: acc_i,
                    xsph,
                    drho,
                    de,
                    shock_comp,
                    symp_burn_dt,
                    gv_x,
                    gv_y,
                    gv_z,
                    neighbors,
                };
            });

        // 5. Parallel 3D Plasticity, Fracture, Detonation & Velocity Kick
        let first_step = self.step_count == 0;
        let step_idx = self.step_count;
        let half_dt = 0.5 * dt;
        let scratch_ref = &self.step_scratch;
        let rho0_ref = &self.rho0;
        let sph_p_ref = &self.sph_pressure;
        let mat_ref = &self.mat;

        let (melted_cnt, det_cnt, frac_cnt) = self
            .pos
            .par_iter_mut()
            .zip(self.vel.par_iter_mut())
            .zip(self.acc.par_iter_mut())
            .zip(self.xsph_dv.par_iter_mut())
            .zip(self.rho.par_iter_mut())
            .zip(self.s_xx.par_iter_mut())
            .zip(self.s_yy.par_iter_mut())
            .zip(self.s_xy.par_iter_mut())
            .zip(self.s_xz.par_iter_mut())
            .zip(self.s_yz.par_iter_mut())
            .zip(self.plastic_strain.par_iter_mut())
            .zip(self.damage.par_iter_mut())
            .zip(self.net_pressure.par_iter_mut())
            .zip(self.energy.par_iter_mut())
            .zip(self.temp.par_iter_mut())
            .zip(self.shock_rate.par_iter_mut())
            .zip(self.det_state.par_iter_mut())
            .zip(self.det_timer.par_iter_mut())
            .zip(self.det_age.par_iter_mut())
            .enumerate()
            .map(
                |(
                    i,
                    (
                        (
                            (
                                (
                                    (
                                        (
                                            (
                                                (
                                                    (
                                                        (
                                                            (
                                                                (
                                                                    (
                                                                        (
                                                                            (
                                                                                (
                                                                                    (
                                                                                        (pos, vel),
                                                                                        acc,
                                                                                    ),
                                                                                    xsph,
                                                                                ),
                                                                                rho,
                                                                            ),
                                                                            s_xx,
                                                                        ),
                                                                        s_yy,
                                                                    ),
                                                                    s_xy,
                                                                ),
                                                                s_xz,
                                                            ),
                                                            s_yz,
                                                        ),
                                                        eps_p,
                                                    ),
                                                    dmg,
                                                ),
                                                net_p,
                                            ),
                                            energy,
                                        ),
                                        temp,
                                    ),
                                    shock_r,
                                ),
                                det_state,
                            ),
                            det_timer,
                        ),
                        det_age,
                    ),
                )| {
                    let fo = scratch_ref[i];
                    let mat_id = mat_ref[i];
                    let m = mat_id.props();
                    let rho0 = rho0_ref[i];
                    let sph_p = sph_p_ref[i];

                    *acc = fo.acc;
                    *xsph = fo.xsph;
                    *shock_r = 0.65 * *shock_r + 0.35 * fo.shock_comp;

                    let rho_lim = if *det_state == 2 { 0.14 } else { 0.10 };
                    let delta_rho = (fo.drho * dt).clamp(-rho_lim * rho0, 0.14 * rho0);
                    let mut new_rho = *rho + delta_rho;
                    if *det_state == 2 {
                        if *det_age > 4.5 && fo.neighbors <= 14 {
                            let target_gas = 0.08 * rho0;
                            if new_rho > target_gas {
                                new_rho -= (new_rho - target_gas) * (0.18 * dt).min(0.16);
                            }
                        }
                        *rho = new_rho.clamp(0.05 * rho0, 2.2 * rho0);
                    } else {
                        if *dmg > 0.45 || *temp >= m.melt_temp || fo.neighbors < 6 {
                            if new_rho < rho0 {
                                let relax = (dt / 0.30).min(0.25);
                                new_rho += (rho0 - new_rho) * relax;
                            } else if new_rho > rho0
                                && (fo.neighbors < 14 || (*dmg > 0.70 && fo.shock_comp < 0.03))
                            {
                                let relax = (dt / 0.40).min(0.22);
                                new_rho += (rho0 - new_rho) * relax;
                            }
                        }
                        *rho = new_rho.clamp(0.85 * rho0, 1.72 * rho0);
                    }

                    let mut plastic_heat = 0.0f32;
                    let mut sigma_eq_eff = 0.0f32;
                    let theta =
                        ((*temp - 293.0) / (m.melt_temp - 293.0).max(50.0)).clamp(0.0, 0.999);
                    let thermal_soft = if theta > 1e-4 {
                        1.0 - theta.powf(mat_id.thermal_m())
                    } else {
                        1.0
                    };

                    if *det_state == 2 || *temp >= m.melt_temp {
                        *s_xx = 0.0;
                        *s_yy = 0.0;
                        *s_xy = 0.0;
                        *s_xz = 0.0;
                        *s_yz = 0.0;
                    } else {
                        let gx = fo.gv_x.clamp(Vec3::splat(-4.5), Vec3::splat(4.5));
                        let gy = fo.gv_y.clamp(Vec3::splat(-4.5), Vec3::splat(4.5));
                        let gz = fo.gv_z.clamp(Vec3::splat(-4.5), Vec3::splat(4.5));

                        let eps_xx = gx.x;
                        let eps_yy = gy.y;
                        let eps_zz = gz.z;
                        let eps_xy = 0.5 * (gx.y + gy.x);
                        let eps_xz = 0.5 * (gx.z + gz.x);
                        let eps_yz = 0.5 * (gy.z + gz.y);

                        let w_xy = 0.5 * (gx.y - gy.x);
                        let w_xz = 0.5 * (gx.z - gz.x);
                        let w_yz = 0.5 * (gy.z - gz.y);

                        let div_v = eps_xx + eps_yy + eps_zz;
                        let d_xx = eps_xx - 0.333_333_3 * div_v;
                        let d_yy = eps_yy - 0.333_333_3 * div_v;
                        let d_zz = eps_zz - 0.333_333_3 * div_v;

                        let dmg_soft = 1.0 - 0.85 * *dmg;
                        let g_eff = m.shear_modulus() * dmg_soft * thermal_soft;

                        let ox = *s_xx;
                        let oy = *s_yy;
                        let oz = -(ox + oy);
                        let oxy = *s_xy;
                        let oxz = *s_xz;
                        let oyz = *s_yz;

                        let r_xx = 2.0 * (w_xy * oxy + w_xz * oxz);
                        let r_yy = 2.0 * (-w_xy * oxy + w_yz * oyz);
                        let r_xy = w_xy * (oy - ox) + w_xz * oyz + w_yz * oxz;
                        let r_xz = w_xz * (oz - ox) + w_xy * oyz - w_yz * oxy;
                        let r_yz = w_yz * (oz - oy) - w_xy * oxz - w_xz * oxy;

                        *s_xx += dt * (2.0 * g_eff * d_xx + r_xx);
                        *s_yy += dt * (2.0 * g_eff * d_yy + r_yy);
                        *s_xy += dt * (2.0 * g_eff * eps_xy + r_xy);
                        *s_xz += dt * (2.0 * g_eff * eps_xz + r_xz);
                        *s_yz += dt * (2.0 * g_eff * eps_yz + r_yz);

                        let s_zz = -(*s_xx + *s_yy);
                        let j2 = 0.5 * (*s_xx * *s_xx + *s_yy * *s_yy + s_zz * s_zz)
                            + *s_xy * *s_xy
                            + *s_xz * *s_xz
                            + *s_yz * *s_yz;
                        let mut sigma_eq = (3.0 * j2).max(0.0).sqrt();

                        let edot_eq = (0.666_666_7
                            * (d_xx * d_xx
                                + d_yy * d_yy
                                + d_zz * d_zz
                                + 2.0 * (eps_xy * eps_xy + eps_xz * eps_xz + eps_yz * eps_yz)))
                            .max(0.0)
                            .sqrt();
                        let rate_mult = 1.0 + mat_id.jc_rate_c() * (edot_eq * 1.0e6).max(1.0).ln();

                        let p_conf = sph_p.max(0.0);
                        let work_h = if *eps_p > 1e-6 {
                            eps_p.powf(0.48)
                        } else {
                            0.0
                        };
                        let y_coh = m.yield_strength * (1.0 + m.hardening * work_h) * dmg_soft;
                        let y_rub = m.pressure_hardening * p_conf * (1.0 - 0.35 * *dmg);
                        let y_flow = (y_coh + y_rub) * rate_mult * thermal_soft;

                        if sigma_eq > y_flow && sigma_eq > 1e-7 {
                            let sigma_eq_old = sigma_eq;
                            let scale = y_flow / sigma_eq;
                            *s_xx *= scale;
                            *s_yy *= scale;
                            *s_xy *= scale;
                            *s_xz *= scale;
                            *s_yz *= scale;
                            sigma_eq = y_flow;
                            let d_eps_p =
                                (sigma_eq_old - y_flow) / (3.0 * g_eff.max(0.005)).max(1e-5);
                            *eps_p += d_eps_p;
                            plastic_heat = (0.90 * y_flow * d_eps_p) / rho.max(0.1);
                        }
                        sigma_eq_eff = sigma_eq;
                    }

                    let sigma_mean = -sph_p;
                    let tau_max = sigma_eq_eff * 0.577_350_27;
                    let sigma_1_tens = sigma_mean + 0.666_666_7 * sigma_eq_eff;
                    let spall_th = (m.spall_strength * thermal_soft).max(1e-4);

                    if *det_state == 2 {
                        *dmg = 1.0;
                    } else if m.is_ductile() {
                        if sigma_mean > 0.25 * spall_th && sigma_1_tens > spall_th {
                            let over = (sigma_1_tens - spall_th) / spall_th;
                            *dmg = (*dmg + dt * 1.65 * over).clamp(0.0, 1.0);
                        }
                        let k1 = (rho0 * m.c0 * m.c0).max(0.05);
                        let triax = sigma_mean / sigma_eq_eff.max(m.yield_strength.max(0.005));
                        let hydro_shear = if sph_p > 0.18 && tau_max > 1.35 * m.yield_strength {
                            ((sph_p - 0.18) / 0.30).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let eps_f_jc = if sigma_mean > 0.0 {
                            m.fracture_strain * (0.38 + 0.62 * (-1.3 * triax).exp()).max(0.35)
                        } else {
                            let conf_mult = (1.5 + 4.5 * sph_p.max(0.0) / k1).min(3.0);
                            m.fracture_strain * (conf_mult * (1.0 - 0.65 * hydro_shear)).max(0.55)
                        };
                        if *eps_p > eps_f_jc {
                            let over_jc = (*eps_p - eps_f_jc) / eps_f_jc.max(0.05);
                            *dmg = (*dmg + dt * (2.80 + 4.20 * hydro_shear) * over_jc)
                                .clamp(0.0, 1.0);
                        }
                    } else {
                        if sigma_mean > 0.15 * spall_th && sigma_1_tens > spall_th {
                            let over = (sigma_1_tens - spall_th) / spall_th;
                            *dmg = (*dmg + dt * 1.8 * over).clamp(0.0, 1.0);
                        }
                        let k1 = (rho0 * m.c0 * m.c0).max(0.05);
                        let eps_f_conf = m.fracture_strain * (1.0 + 3.2 * sph_p.max(0.0) / k1);
                        if *eps_p > eps_f_conf {
                            let over_p = (*eps_p - eps_f_conf) / eps_f_conf.max(0.005);
                            *dmg = (*dmg + dt * 1.2 * over_p).clamp(0.0, 1.0);
                        }
                    }

                    if m.is_energetic {
                        let total_comp_p = sph_p.max(0.0) + 0.5 * tau_max;
                        let is_dfuze = mat_ref[i] == MaterialId::DelayFuze;
                        let inertia_trip = is_dfuze
                            && step_idx > 6
                            && acc.length_squared() >= (0.0018 * 0.0018)
                            && total_comp_p >= 0.00025;
                        if *det_state == 0 {
                            if fo.symp_burn_dt > 0.0 {
                                *det_state = 1;
                                *det_timer = if is_dfuze {
                                    m.delay_us.max(fo.symp_burn_dt)
                                } else {
                                    fo.symp_burn_dt
                                };
                            } else if total_comp_p >= m.initiation_pressure
                                || inertia_trip
                                || *temp >= m.melt_temp
                            {
                                *det_state = 1;
                                *det_timer = m.delay_us;
                            }
                        }
                        if *det_state == 1 {
                            if !is_dfuze && fo.symp_burn_dt > 0.0 && fo.symp_burn_dt < *det_timer {
                                *det_timer = fo.symp_burn_dt;
                            }
                            *det_timer -= dt;
                            if *det_timer <= 0.0 {
                                *det_state = 2;
                                *det_age = 0.0;
                                *dmg = 1.0;
                                *s_xx = 0.0;
                                *s_yy = 0.0;
                                *s_xy = 0.0;
                                *s_xz = 0.0;
                                *s_yz = 0.0;
                                *energy += m.detonation_energy;
                                *temp = (*temp + m.detonation_energy / m.cv.max(1e-7))
                                    .clamp(2600.0, 5200.0);
                            }
                        } else if *det_state == 2 {
                            *det_age += dt;
                        }
                    } else if mat_ref[i] == MaterialId::ThermitePyro {
                        if *det_state == 0 && (*temp >= 1150.0 || fo.shock_comp >= 0.045) {
                            *det_state = 1;
                            *det_age = 0.0;
                        }
                        if *det_state == 1 {
                            let burn_dt = dt.min((8.0 - *det_age).max(0.0));
                            *det_age += dt;
                            plastic_heat += (m.detonation_energy / 8.0) * burn_dt;
                            if *det_age >= 8.0 {
                                *det_state = 3;
                            }
                        }
                    }

                    let dt_safe = dt.max(1e-4);
                    let max_dv_end = if first_step {
                        0.60 * dx_val / dt_safe
                    } else {
                        0.45 * dx_val / dt_safe
                    };
                    if !acc.is_finite() {
                        *acc = Vec3::ZERO;
                    }
                    if !xsph.is_finite() {
                        *xsph = Vec3::ZERO;
                    }
                    if !vel.is_finite() {
                        *vel = Vec3::ZERO;
                    }
                    if first_step {
                        let dv = (*acc * dt).clamp_length_max(max_dv_end);
                        *vel = (*vel + dv).clamp_length_max(15.0);
                        let dp = ((*vel + xsph.clamp_length_max(3.0)) * dt)
                            .clamp_length_max(0.65 * dx_val);
                        if pos.is_finite() {
                            *pos += dp;
                        }
                    } else {
                        let dv = (*acc * half_dt).clamp_length_max(max_dv_end);
                        *vel = (*vel + dv).clamp_length_max(15.0);
                    }

                    let mut rad_cool_e = 0.0f32;
                    if *det_state != 2 && fo.neighbors < 28 && *temp > 700.0 {
                        let t_norm = temp.min(8000.0) * 0.001;
                        let exposure = ((28.0 - fo.neighbors as f32) * 0.22).clamp(0.0, 6.0);
                        rad_cool_e = 1.6e-5 * exposure * (t_norm * t_norm * t_norm * t_norm) * dt;
                    }
                    if *det_state != 2
                        && *dmg > 0.35
                        && *temp > (0.55 * m.melt_temp).max(450.0)
                        && *temp < 0.90 * m.melt_temp
                        && fo.neighbors >= 16
                        && fo.shock_comp < 0.02
                    {
                        *dmg = (*dmg - 0.035 * dt).max(0.20);
                    }

                    let mut mech_e = (*energy + fo.de * dt + plastic_heat).max(0.0);
                    if *det_state == 2 && *det_age > 5.0 && fo.neighbors < 14 {
                        mech_e *= (1.0 - 0.08 * dt).max(0.90);
                    }
                    let mech_de = mech_e - *energy;
                    *energy = (mech_e - rad_cool_e).max(0.0);
                    let temp_floor = if *temp >= 293.0 { 293.0 } else { 50.0 };
                    *temp = (*temp + (mech_de - rad_cool_e) / m.cv.max(1e-7))
                        .clamp(temp_floor, 24_000.0);

                    *net_p = if *det_state == 2 { sph_p } else { -sigma_mean };

                    let is_melt = *temp >= m.melt_temp;
                    let is_det = *det_state == 2;
                    let is_frac = !is_det && *dmg >= 0.70;
                    (usize::from(is_melt), usize::from(is_det), usize::from(is_frac))
                },
            )
            .reduce(|| (0, 0, 0), |a, b| (a.0 + b.0, a.1 + b.1, a.2 + b.2));

        self.melted_count = melted_cnt;
        self.detonated_count = det_cnt;
        self.fractured_count = frac_cnt;
        self.time_us += dt;
        self.step_count += 1;
        self.state_epoch = self.state_epoch.wrapping_add(1);

        if self.time_us - self.last_history_time >= 0.45 {
            self.record_telemetry();
            self.last_history_time = self.time_us;
        }
    }

    pub fn update_self_gravity(&mut self) {
        const G_DIM: usize = 16;
        const G_TOTAL: usize = G_DIM * G_DIM * G_DIM;
        if self.pos.is_empty() {
            return;
        }
        let (domain, g_const) = self.gravity_domain_params();
        let grid_min = Vec3::new(domain[0], domain[1], domain[2]);
        let span = domain[3].max(1.0);
        let cell_sz = span / G_DIM as f32;

        let mut cells_pos = vec![GravCell3D::default(); G_TOTAL];
        let mut cells_neg = vec![GravCell3D::default(); G_TOTAL];

        for i in 0..self.pos.len() {
            let p = self.pos[i];
            if !p.is_finite() {
                continue;
            }
            let rel = (p - grid_min) / cell_sz;
            let gx = (rel.x.floor() as isize).clamp(0, G_DIM as isize - 1) as usize;
            let gy = (rel.y.floor() as isize).clamp(0, G_DIM as isize - 1) as usize;
            let gz = (rel.z.floor() as isize).clamp(0, G_DIM as isize - 1) as usize;
            let idx = (gz * G_DIM + gy) * G_DIM + gx;
            let qm = self.mat[i].grav_charge_mult() * self.mass[i];
            if qm >= 0.0 {
                cells_pos[idx].com += p * qm;
                cells_pos[idx].mass += qm;
            } else {
                let mag = -qm;
                cells_neg[idx].com += p * mag;
                cells_neg[idx].mass += mag;
            }
        }
        let mut active_cells: Vec<(Vec3, f32)> = Vec::with_capacity(512);
        for c in cells_pos {
            if c.mass > 0.0 {
                active_cells.push((c.com / c.mass, c.mass));
            }
        }
        for c in cells_neg {
            if c.mass > 0.0 {
                active_cells.push((c.com / c.mass, -c.mass));
            }
        }

        let soft_sq = (2.4 * self.dx) * (2.4 * self.dx) + 0.22 * cell_sz * cell_sz;
        let pos_ref = &self.pos;
        let mat_ref = &self.mat;

        self.grav_acc
            .par_iter_mut()
            .enumerate()
            .for_each(|(i, g_out)| {
                let pi = pos_ref[i];
                let qi = mat_ref[i].grav_charge_mult();
                let mut g = Vec3::ZERO;
                for &(c_com, c_qm) in &active_cells {
                    let d = c_com - pi;
                    let r2 = d.length_squared() + soft_sq;
                    let inv_r = 1.0 / r2.sqrt();
                    let inv_r3 = inv_r / r2;
                    g += d * (g_const * c_qm * inv_r3);
                }
                *g_out = g * qi;
            });
    }

    pub fn equilibrate_self_gravity(&mut self) {
        if !self.self_gravity || self.grav_g <= 0.0 || self.pos.is_empty() {
            return;
        }
        self.update_self_gravity();
        let n = self.len();

        let mut body_ids: Vec<u16> = self.body_id.clone();
        body_ids.sort_unstable();
        body_ids.dedup();

        const BINS: usize = 36;
        for bid in body_ids {
            let mut m_tot = 0.0f32;
            let mut com = Vec3::ZERO;
            let mut count = 0usize;
            for i in 0..n {
                if self.body_id[i] == bid {
                    m_tot += self.mass[i];
                    com += self.pos[i] * self.mass[i];
                    count += 1;
                }
            }
            if count < 24 || m_tot <= 0.0 {
                continue;
            }
            com /= m_tot;
            let mut r_max = 0.0f32;
            for i in 0..n {
                if self.body_id[i] == bid {
                    r_max = r_max.max((self.pos[i] - com).length());
                }
            }
            if r_max < self.dx * 2.2 {
                continue;
            }

            let dr = (r_max + 0.25 * self.dx) / BINS as f32;
            let mut bin_sum_rg = [0.0f32; BINS];
            let mut bin_cnt = [0usize; BINS];

            for i in 0..n {
                if self.body_id[i] == bid {
                    let d = self.pos[i] - com;
                    let r = d.length();
                    if r > 1e-4 {
                        let b = ((r / dr).floor() as usize).min(BINS - 1);
                        let e_r = d / r;
                        let g_in = -self.grav_acc[i].dot(e_r);
                        if g_in > 0.0 {
                            bin_sum_rg[b] += self.rho0[i] * g_in;
                        }
                        bin_cnt[b] += 1;
                    }
                }
            }

            let mut p_shell = [0.0f32; BINS];
            let mut p_acc = 0.0f32;
            for b in (0..BINS).rev() {
                let d_dp = if bin_cnt[b] > 0 {
                    (bin_sum_rg[b] / bin_cnt[b] as f32) * dr
                } else {
                    0.0
                };
                p_shell[b] = p_acc + 0.5 * d_dp;
                p_acc += d_dp;
            }

            for i in 0..n {
                if self.body_id[i] == bid {
                    let r = (self.pos[i] - com).length();
                    let b = ((r / dr).floor() as usize).min(BINS - 1);
                    let p_h = p_shell[b];
                    if p_h > 1e-7 {
                        let m = self.mat[i].props();
                        let k1 = (m.rho0 * m.c0 * m.c0).max(0.05);
                        let s = m.hugoniot_s;
                        let k2 = k1 * (2.0 * s - 1.0);
                        let k3 = k1 * s * (3.0 * s - 1.0);
                        let mut mu = (p_h / k1).min(0.28);
                        for _ in 0..4 {
                            let f = ((k3 * mu + k2) * mu + k1) * mu - p_h;
                            let df = ((3.0 * k3 * mu + 2.0 * k2) * mu + k1).max(1e-4);
                            mu = (mu - f / df).clamp(0.0, 0.28);
                        }
                        self.rho[i] = m.rho0 * (1.0 + mu);
                        self.sph_pressure[i] = p_h;
                        self.net_pressure[i] = p_h;
                    }
                }
            }
        }
        self.gpu_dirty = true;
    }

    pub fn record_telemetry(&mut self) {
        let mut ke = 0.0f32;
        let mut ie = 0.0f32;
        let mut ee = 0.0f32;
        let mut peak_p = 0.0f32;
        let mut max_v2 = 0.0f32;
        let mut mom = Vec2::ZERO;
        for i in 0..self.pos.len() {
            let m = self.mass[i];
            let v = self.vel[i];
            let v2 = v.length_squared();
            if v2 > max_v2 {
                max_v2 = v2;
            }
            mom += Vec2::new(v.x, v.y) * m;
            ke += 0.5 * m * v2;
            ie += m * self.energy[i];
            let g_mod = self.mat[i].props().shear_modulus().max(0.01);
            let sx = self.s_xx[i];
            let sy = self.s_yy[i];
            let sz = -(sx + sy);
            let j2 = 0.5 * (sx * sx + sy * sy + sz * sz)
                + self.s_xy[i] * self.s_xy[i]
                + self.s_xz[i] * self.s_xz[i]
                + self.s_yz[i] * self.s_yz[i];
            ee += m * (j2 / (2.0 * g_mod * self.rho[i].max(0.1)));
            let p_gpa = self.sph_pressure[i] * 100.0;
            if p_gpa > peak_p {
                peak_p = p_gpa;
            }
        }
        let frac_ratio = if !self.pos.is_empty() {
            self.fractured_count as f32 / self.pos.len() as f32
        } else {
            0.0
        };
        if self.history.len() >= 480 {
            self.history.remove(0);
        }
        self.history.push(TelemetrySample {
            time_us: self.time_us,
            kinetic_energy: ke,
            internal_energy: ie,
            elastic_energy: ee,
            peak_pressure_gpa: peak_p,
            max_speed_kms: max_v2.sqrt() * 10.0,
            fractured_frac: frac_ratio,
            momentum: mom,
        });
    }

    pub fn recount_status(&mut self) {
        let mut melted = 0usize;
        let mut detonated = 0usize;
        let mut fractured = 0usize;
        for i in 0..self.pos.len() {
            let m = self.mat[i].props();
            if self.temp[i] >= m.melt_temp {
                melted += 1;
            }
            if self.det_state[i] == 2 {
                detonated += 1;
            } else if self.damage[i] >= 0.70 {
                fractured += 1;
            }
        }
        self.melted_count = melted;
        self.detonated_count = detonated;
        self.fractured_count = fractured;
    }

    pub fn retain_particles<F>(&mut self, mut keep: F) -> usize
    where
        F: FnMut(usize) -> bool,
    {
        let n = self.pos.len();
        self.grav_acc.resize(n, Vec3::ZERO);
        self.step_scratch.resize(n, StepOut3D::default());
        self.grid_next.resize(n, -1);
        let mut w = 0usize;
        for i in 0..n {
            if keep(i) {
                if w != i {
                    self.pos[w] = self.pos[i];
                    self.vel[w] = self.vel[i];
                    self.acc[w] = self.acc[i];
                    self.grav_acc[w] = self.grav_acc[i];
                    self.xsph_dv[w] = self.xsph_dv[i];
                    self.mass[w] = self.mass[i];
                    self.rho0[w] = self.rho0[i];
                    self.rho[w] = self.rho[i];
                    self.s_xx[w] = self.s_xx[i];
                    self.s_yy[w] = self.s_yy[i];
                    self.s_xy[w] = self.s_xy[i];
                    self.s_xz[w] = self.s_xz[i];
                    self.s_yz[w] = self.s_yz[i];
                    self.sph_pressure[w] = self.sph_pressure[i];
                    self.net_pressure[w] = self.net_pressure[i];
                    self.energy[w] = self.energy[i];
                    self.temp[w] = self.temp[i];
                    self.plastic_strain[w] = self.plastic_strain[i];
                    self.damage[w] = self.damage[i];
                    self.shock_rate[w] = self.shock_rate[i];
                    self.mat[w] = self.mat[i];
                    self.body_id[w] = self.body_id[i];
                    self.det_state[w] = self.det_state[i];
                    self.det_timer[w] = self.det_timer[i];
                    self.det_age[w] = self.det_age[i];
                    self.seed[w] = self.seed[i];
                    self.step_scratch[w] = self.step_scratch[i];
                    self.grid_next[w] = self.grid_next[i];
                }
                w += 1;
            }
        }
        let removed = n - w;
        if removed > 0 {
            self.pos.truncate(w);
            self.vel.truncate(w);
            self.acc.truncate(w);
            self.grav_acc.truncate(w);
            self.xsph_dv.truncate(w);
            self.mass.truncate(w);
            self.rho0.truncate(w);
            self.rho.truncate(w);
            self.s_xx.truncate(w);
            self.s_yy.truncate(w);
            self.s_xy.truncate(w);
            self.s_xz.truncate(w);
            self.s_yz.truncate(w);
            self.sph_pressure.truncate(w);
            self.net_pressure.truncate(w);
            self.energy.truncate(w);
            self.temp.truncate(w);
            self.plastic_strain.truncate(w);
            self.damage.truncate(w);
            self.shock_rate.truncate(w);
            self.mat.truncate(w);
            self.body_id.truncate(w);
            self.det_state.truncate(w);
            self.det_timer.truncate(w);
            self.det_age.truncate(w);
            self.seed.truncate(w);
            self.step_scratch.truncate(w);
            self.grid_next.truncate(w);
            self.recount_status();
            self.gpu_dirty = true;
            self.state_epoch = self.state_epoch.wrapping_add(1);
        }
        removed
    }

    pub fn paint_matter_sphere(
        &mut self,
        center: Vec3,
        radius: f32,
        mat: MaterialId,
        vel: Vec3,
        temp_override: Option<f32>,
        body_id: u16,
    ) -> usize {
        let cap = if cfg!(target_arch = "wasm32") {
            49_152
        } else {
            131_072
        };
        if self.len() >= cap {
            return 0;
        }
        let r = radius.max(self.dx * 0.8);
        let r2 = r * r;
        let min_sep2 = (0.78 * self.dx).powi(2);
        let dx = self.dx;
        let ix0 = ((center.x - r) / dx).floor() as i32;
        let ix1 = ((center.x + r) / dx).ceil() as i32;
        let iy0 = ((center.y - r) / dx).floor() as i32;
        let iy1 = ((center.y + r) / dx).ceil() as i32;
        let iz0 = ((center.z - r) / dx).floor() as i32;
        let iz1 = ((center.z + r) / dx).ceil() as i32;

        let mut added = 0usize;
        self.rebuild_spatial_grid();
        let cs = self.grid_cell_size;
        let mask = self.grid_mask;

        for iz in iz0..=iz1 {
            for iy in iy0..=iy1 {
                for ix in ix0..=ix1 {
                    if self.len() >= cap {
                        return added;
                    }
                    let p = Vec3::new(ix as f32 * dx, iy as f32 * dx, iz as f32 * dx);
                    if (p - center).length_squared() > r2 {
                        continue;
                    }
                    let cx = (p.x / cs).floor() as i32;
                    let cy = (p.y / cs).floor() as i32;
                    let cz = (p.z / cs).floor() as i32;
                    let mut occupied = false;
                    'chk: for dz_c in -1..=1 {
                        for dy_c in -1..=1 {
                            for dx_c in -1..=1 {
                                let b = Self::hash_cell_3d(cx + dx_c, cy + dy_c, cz + dz_c, mask);
                                let mut j = self.grid_head[b];
                                while j >= 0 {
                                    if (self.pos[j as usize] - p).length_squared() < min_sep2 {
                                        occupied = true;
                                        break 'chk;
                                    }
                                    j = self.grid_next[j as usize];
                                }
                            }
                        }
                    }
                    if !occupied {
                        let idx = self.push_particle(p, vel, mat, body_id, temp_override);
                        let b = Self::hash_cell_3d(cx, cy, cz, mask);
                        self.grid_next.push(self.grid_head[b]);
                        self.grid_head[b] = idx as i32;
                        added += 1;
                    }
                }
            }
        }
        added
    }

    pub fn erase_matter_sphere(&mut self, center: Vec3, radius: f32) -> usize {
        let r2 = radius.max(0.5).powi(2);
        let pos_snap = self.pos.clone();
        self.retain_particles(|i| (pos_snap[i] - center).length_squared() > r2)
    }

    pub fn apply_thermal_laser(
        &mut self,
        origin: Vec3,
        dir: Vec3,
        beam_radius: f32,
        power_scale: f32,
        dt_eff: f32,
    ) -> Option<Vec3> {
        let dir = dir.normalize_or_zero();
        if dir.length_squared() < 0.5 || self.pos.is_empty() {
            return None;
        }
        let br = beam_radius.max(self.dx * 1.1);
        let br2 = br * br;
        let mut best_t = f32::INFINITY;
        for i in 0..self.pos.len() {
            if self.det_state[i] == 2 {
                continue;
            }
            let rel = self.pos[i] - origin;
            let t = rel.dot(dir);
            if t <= 0.0 || t >= best_t {
                continue;
            }
            let perp = rel - dir * t;
            if perp.length_squared() <= br2 {
                best_t = t;
            }
        }
        if !best_t.is_finite() {
            return None;
        }
        let hit_p = origin + dir * best_t;
        let depth = (2.6 * self.dx).max(br * 1.2);
        let mut changed = false;
        for i in 0..self.pos.len() {
            let rel = self.pos[i] - origin;
            let t = rel.dot(dir);
            if t < best_t - 0.5 * br || t > best_t + depth {
                continue;
            }
            let perp2 = (rel - dir * t).length_squared();
            if perp2 <= br2 * 1.5 {
                let fall = (1.0 - (perp2 / (br2 * 1.5)).sqrt()).clamp(0.1, 1.0);
                let de = 0.045 * power_scale * dt_eff * fall;
                let m = self.mat[i].props();
                self.energy[i] += de;
                self.temp[i] = (self.temp[i] + de / m.cv.max(1e-7)).clamp(293.0, 18_000.0);
                self.vel[i] += dir * (0.04 * power_scale * dt_eff * fall);
                if self.temp[i] >= m.melt_temp {
                    self.damage[i] = (self.damage[i] + 0.35 * dt_eff).clamp(0.0, 1.0);
                }
                changed = true;
            }
        }
        if changed {
            self.recount_status();
            self.gpu_dirty = true;
            self.state_epoch = self.state_epoch.wrapping_add(1);
        }
        Some(hit_p)
    }

    pub fn apply_gravity_well(
        &mut self,
        center: Vec3,
        strength: f32,
        swirl: f32,
        axis: Vec3,
        dt_eff: f32,
    ) {
        let axis = axis.normalize_or_zero();
        let soft2 = (3.0 * self.dx).max(2.5).powi(2);
        let dt_c = dt_eff.clamp(0.001, 0.06);
        self.pos
            .par_iter()
            .zip(self.vel.par_iter_mut())
            .for_each(|(&p, v)| {
                let d = center - p;
                let r2 = d.length_squared() + soft2;
                let inv_r = 1.0 / r2.sqrt();
                let dir = d * inv_r;
                let pull = dir * (strength * 140.0 / r2);
                let tang = axis.cross(dir) * (swirl * 80.0 * inv_r);
                let dv = ((pull + tang) * dt_c).clamp_length_max(0.8);
                *v = (*v + dv).clamp_length_max(12.0);
            });
        self.gpu_dirty = true;
        self.state_epoch = self.state_epoch.wrapping_add(1);
    }

    pub fn detonate_explosives(&mut self, center_filter: Option<(Vec3, f32)>) -> usize {
        let mut count = 0usize;
        for i in 0..self.pos.len() {
            if self.det_state[i] != 0 {
                continue;
            }
            let mat = self.mat[i];
            let m = mat.props();
            let is_he = m.is_energetic && mat != MaterialId::ImpactFuze;
            let is_th = mat == MaterialId::ThermitePyro;
            if !is_he && !is_th {
                continue;
            }
            if let Some((c, r)) = center_filter {
                if (self.pos[i] - c).length_squared() > r * r {
                    continue;
                }
            }
            if is_he {
                self.det_state[i] = 2;
                self.det_timer[i] = 0.0;
                self.det_age[i] = 0.0;
                self.damage[i] = 1.0;
                self.s_xx[i] = 0.0;
                self.s_yy[i] = 0.0;
                self.s_xy[i] = 0.0;
                self.s_xz[i] = 0.0;
                self.s_yz[i] = 0.0;
                self.energy[i] += m.detonation_energy;
                self.temp[i] = (self.temp[i] + m.detonation_energy / m.cv.max(1e-7))
                    .clamp(2600.0, 5200.0);
            } else {
                self.det_state[i] = 1;
                self.det_age[i] = 0.0;
                self.temp[i] = self.temp[i].max(1600.0);
            }
            count += 1;
        }
        if count > 0 {
            self.recount_status();
            self.gpu_dirty = true;
            self.state_epoch = self.state_epoch.wrapping_add(1);
        }
        count
    }

    pub fn trigger_shock_blast(
        &mut self,
        center: Vec3,
        radius: f32,
        impulse_vel: f32,
        temp_peak_k: f32,
    ) -> usize {
        let r = radius.max(1.5);
        let r2 = r * r;
        let mut hit = 0usize;
        for i in 0..self.pos.len() {
            let d = self.pos[i] - center;
            let dist2 = d.length_squared();
            if dist2 > r2 {
                continue;
            }
            let dist = dist2.sqrt();
            let fall = (1.0 - dist / r).powf(1.3);
            let dir = if dist > 1e-4 {
                d / dist
            } else {
                Vec3::new(0.0, 1.0, 0.0)
            };
            self.vel[i] = (self.vel[i] + dir * (impulse_vel * fall)).clamp_length_max(12.0);
            self.temp[i] = self.temp[i].max(293.0 + (temp_peak_k - 293.0) * fall);
            self.energy[i] += 0.015 * fall;
            self.damage[i] = (self.damage[i] + 0.55 * fall).clamp(0.0, 1.0);
            self.shock_rate[i] = (self.shock_rate[i] + 1.5 * fall).min(4.0);
            if self.mat[i].props().is_energetic && self.det_state[i] == 0 && fall > 0.2 {
                self.det_state[i] = 1;
                self.det_timer[i] = 0.02;
            }
            hit += 1;
        }
        if hit > 0 {
            self.recount_status();
            self.gpu_dirty = true;
            self.state_epoch = self.state_epoch.wrapping_add(1);
        }
        hit
    }
}

// ============================================================================
// VOLUMETRIC 3D SCENE BUILDER (REVOLVED WARHEADS, SPHERES, SLABS, BLUEPRINTS)
// ============================================================================

fn hash_jitter_3d(seed: u64) -> Vec3 {
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    let jx = ((z & 0xFFFF) as f32 / 65535.0) - 0.5;
    let jy = (((z >> 16) & 0xFFFF) as f32 / 65535.0) - 0.5;
    let jz = (((z >> 32) & 0xFFFF) as f32 / 65535.0) - 0.5;
    Vec3::new(jx, jy, jz)
}

fn target_depth_z(height: f32) -> f32 {
    (height * 0.44).clamp(7.0, 22.0)
}

fn estimate_target_volume(t: &TargetSpec) -> f32 {
    match &t.kind {
        TargetKind::SolidBox { width, height, .. } => width * height * target_depth_z(*height),
        TargetKind::Ellipse { rx, ry, .. } => {
            let rz = rx.min(*ry);
            (4.0 / 3.0) * std::f32::consts::PI * rx * ry * rz
        }
        TargetKind::HollowRing {
            outer_r,
            wall_thick,
            ..
        } => {
            let inner = (outer_r - wall_thick).max(0.0);
            (4.0 / 3.0) * std::f32::consts::PI * (outer_r.powi(3) - inner.powi(3))
        }
        TargetKind::TriangleWedge { width, height, .. } => {
            0.5 * width * height * target_depth_z(*height)
        }
        TargetKind::CompositePlate { height, layers } => {
            let w: f32 = layers.iter().map(|l| l.thickness).sum();
            w * height * target_depth_z(*height)
        }
        TargetKind::LayeredPlanet { shells } => {
            let r: f32 = shells.iter().map(|s| s.thickness.max(0.5)).sum();
            (4.0 / 3.0) * std::f32::consts::PI * r.powi(3)
        }
        TargetKind::Blueprint { bp } => {
            let he = bp.world_half_extents(0.35);
            let fill = (bp.filled_count() as f32) / (bp.width * bp.height).max(1) as f32;
            (4.0 * he.x * he.y * fill) * target_depth_z(2.0 * he.y)
        }
    }
}

fn estimate_projectile_volume(p: &ProjectileSpec) -> f32 {
    if let Some(bp) = &p.blueprint {
        let he = bp.world_half_extents(0.35);
        std::f32::consts::PI * he.y * he.y * (2.0 * he.x) * 0.65
    } else {
        match p.shape {
            ProjectileShape::Sphere | ProjectileShape::DifferentiatedAsteroid => {
                (4.0 / 3.0) * std::f32::consts::PI * p.radius_cm.powi(3)
            }
            ProjectileShape::Ellipse => {
                (4.0 / 3.0) * std::f32::consts::PI * (0.5 * p.length_cm) * p.radius_cm.powi(2)
            }
            ProjectileShape::HollowRing => {
                let inner = (p.radius_cm * (1.0 - p.core_frac.clamp(0.15, 0.85))).max(0.0);
                (4.0 / 3.0) * std::f32::consts::PI * (p.radius_cm.powi(3) - inner.powi(3))
            }
            _ => std::f32::consts::PI * p.radius_cm.powi(2) * p.length_cm,
        }
    }
}

fn sample_blueprint_priority(
    bp: &PixelBlueprint,
    fx: f32,
    fy: f32,
    pad_cells: i32,
) -> Option<MaterialId> {
    let cx = fx.round() as i32;
    let cy = fy.round() as i32;
    let center = bp.get(cx, cy);
    if pad_cells <= 0 {
        return center;
    }
    // Preserve thin critical liners (Copper), fuzes (ImpactFuze/DelayFuze), or thin shells when downsampling to 3D dx
    let mut best = center;
    let prio = |m: MaterialId| -> u8 {
        match m {
            MaterialId::ImpactFuze | MaterialId::DelayFuze => 4,
            MaterialId::Copper | MaterialId::TntExplosive | MaterialId::CompB | MaterialId::OctolExplosive | MaterialId::C4Explosive => 3,
            _ => 1,
        }
    };
    let mut best_p = best.map_or(0, prio);
    for dy in -pad_cells..=pad_cells {
        for dx in -pad_cells..=pad_cells {
            if let Some(m) = bp.get(cx + dx, cy + dy) {
                let p = prio(m);
                if best.is_none() || (p > best_p && (dx.abs() + dy.abs()) <= pad_cells) {
                    best = Some(m);
                    best_p = p;
                }
            }
        }
    }
    best
}

fn spawn_blueprint_extruded_3d(
    world: &mut ContinuumWorld3D,
    bp: &PixelBlueprint,
    center: Vec3,
    angle_rad: f32,
    vel: Vec3,
    temp_override: Option<f32>,
) {
    let Some((min_x, min_y, max_x, max_y)) = bp.occupied_bounds() else {
        return;
    };
    let body_id = world.alloc_body_id();
    let dx = world.dx;
    let ref_dx = 0.35f32;
    let ref_dy = 0.35f32 * 0.866_025_4;
    let mid_gx = 0.5 * (min_x + max_x) as f32;
    let mid_gy = 0.5 * (min_y + max_y) as f32;
    let half_w = 0.5 * ((max_x - min_x + 1) as f32) * ref_dx;
    let half_h = 0.5 * ((max_y - min_y + 1) as f32) * ref_dy;
    let half_z = 0.5 * target_depth_z(2.0 * half_h);
    let rot = Vec2::from_angle(angle_rad);
    let pad = ((dx / ref_dx) * 0.35).floor() as i32;

    let nx = (half_w / dx).ceil() as i32;
    let ny = (half_h / dx).ceil() as i32;
    let nz = (half_z / dx).ceil() as i32;

    for iz in -nz..=nz {
        let lz = iz as f32 * dx;
        if lz.abs() > half_z + 0.05 * dx {
            continue;
        }
        for iy in -ny..=ny {
            let ly = iy as f32 * dx;
            let gy = mid_gy - ly / ref_dy;
            for ix in -nx..=nx {
                let lx = ix as f32 * dx;
                let gx = mid_gx + lx / ref_dx;
                if let Some(mat) = sample_blueprint_priority(bp, gx, gy, pad) {
                    let jit = hash_jitter_3d(
                        ((ix + 2048) as u64)
                            ^ (((iy + 2048) as u64) << 14)
                            ^ (((iz + 2048) as u64) << 28)
                            ^ ((body_id as u64) << 42),
                    ) * (0.025 * dx);
                    let p2 = rot.rotate(Vec2::new(lx + jit.x, ly + jit.y));
                    world.push_particle(
                        center + Vec3::new(p2.x, p2.y, lz + jit.z),
                        vel,
                        mat,
                        body_id,
                        temp_override,
                    );
                }
            }
        }
    }
}

/// Revolve a 2D projectile blueprint around its horizontal centerline axis to create a true 3D axisymmetric warhead!
fn spawn_blueprint_revolved_3d(
    world: &mut ContinuumWorld3D,
    bp: &PixelBlueprint,
    center: Vec3,
    angle_rad: f32,
    vel: Vec3,
    temp_override: Option<f32>,
) {
    let Some((min_x, min_y, max_x, max_y)) = bp.occupied_bounds() else {
        return;
    };
    let body_id = world.alloc_body_id();
    let dx = world.dx;
    let ref_dx = 0.35f32;
    let ref_dy = 0.35f32 * 0.866_025_4;
    let mid_gx = 0.5 * (min_x + max_x) as f32;
    let mid_gy = 0.5 * (min_y + max_y) as f32;
    let half_w = 0.5 * ((max_x - min_x + 1) as f32) * ref_dx;
    let half_r = 0.5 * ((max_y - min_y + 1) as f32) * ref_dy;
    let rot = Vec2::from_angle(angle_rad);
    let pad = ((dx / ref_dx) * 0.42).floor() as i32;

    let nx = (half_w / dx).ceil() as i32;
    let nr = (half_r / dx).ceil() as i32;

    for iz in -nr..=nr {
        let lz = iz as f32 * dx;
        for iy in -nr..=nr {
            let ly = iy as f32 * dx;
            let rad = (ly * ly + lz * lz).sqrt();
            if rad > half_r + 0.15 * dx {
                continue;
            }
            let gy_pos = mid_gy - rad / ref_dy;
            let gy_neg = mid_gy + rad / ref_dy;
            for ix in -nx..=nx {
                let lx = ix as f32 * dx;
                let gx = mid_gx + lx / ref_dx;
                let mat = sample_blueprint_priority(bp, gx, gy_pos, pad)
                    .or_else(|| sample_blueprint_priority(bp, gx, gy_neg, pad));
                if let Some(mat) = mat {
                    let jit = hash_jitter_3d(
                        ((ix + 2048) as u64)
                            ^ (((iy + 2048) as u64) << 14)
                            ^ (((iz + 2048) as u64) << 28)
                            ^ ((body_id as u64) << 42),
                    ) * (0.02 * dx);
                    let p2 = rot.rotate(Vec2::new(lx + jit.x, ly + jit.y));
                    world.push_particle(
                        center + Vec3::new(p2.x, p2.y, lz + jit.z),
                        vel,
                        mat,
                        body_id,
                        temp_override,
                    );
                }
            }
        }
    }
}

pub fn spawn_target_3d(world: &mut ContinuumWorld3D, target: &TargetSpec) {
    let center = Vec3::new(target.pos.x, target.pos.y, 0.0);
    let vel = Vec3::new(target.vel.x, target.vel.y, 0.0);
    let angle = target.angle_deg.to_radians();
    let rot = Vec2::from_angle(angle);
    let dx = world.dx;

    match &target.kind {
        TargetKind::SolidBox { width, height, mat } => {
            let body_id = world.alloc_body_id();
            let hx = 0.5 * *width;
            let hy = 0.5 * *height;
            let hz = 0.5 * target_depth_z(*height);
            let nx = (hx / dx).floor() as i32;
            let ny = (hy / dx).floor() as i32;
            let nz = (hz / dx).floor() as i32;
            for iz in -nz..=nz {
                let lz = iz as f32 * dx;
                for iy in -ny..=ny {
                    let ly = iy as f32 * dx;
                    for ix in -nx..=nx {
                        let lx = ix as f32 * dx;
                        let jit = hash_jitter_3d(
                            ((ix + 4096) as u64)
                                ^ (((iy + 4096) as u64) << 14)
                                ^ (((iz + 4096) as u64) << 28)
                                ^ ((body_id as u64) << 42),
                        ) * (0.025 * dx);
                        let p2 = rot.rotate(Vec2::new(lx + jit.x, ly + jit.y));
                        world.push_particle(
                            center + Vec3::new(p2.x, p2.y, lz + jit.z),
                            vel,
                            *mat,
                            body_id,
                            Some(target.temp_k),
                        );
                    }
                }
            }
        }
        TargetKind::CompositePlate { height, layers } => {
            if layers.is_empty() {
                return;
            }
            let body_id = world.alloc_body_id();
            let total_thick: f32 = layers.iter().map(|l| l.thickness).sum();
            let hx = 0.5 * total_thick;
            let hy = 0.5 * *height;
            let hz = 0.5 * target_depth_z(*height);
            let mut segs = Vec::with_capacity(layers.len());
            let mut acc = 0.0f32;
            for l in layers {
                segs.push((acc, acc + l.thickness, l.mat));
                acc += l.thickness;
            }
            let nx = (total_thick / dx).round() as i32;
            let ny = (hy / dx).floor() as i32;
            let nz = (hz / dx).floor() as i32;
            for iz in -nz..=nz {
                let lz = iz as f32 * dx;
                for iy in -ny..=ny {
                    let ly = iy as f32 * dx;
                    for ix in 0..=nx {
                        let x_from_front = ix as f32 * dx;
                        if x_from_front > total_thick + 0.05 * dx {
                            continue;
                        }
                        let mut mat = segs[segs.len() - 1].2;
                        for &(a, b, m) in &segs {
                            if x_from_front >= a && x_from_front <= b + 1e-4 {
                                mat = m;
                                break;
                            }
                        }
                        let lx = x_from_front - hx;
                        let jit = hash_jitter_3d(
                            ((ix + 4096) as u64)
                                ^ (((iy + 4096) as u64) << 14)
                                ^ (((iz + 4096) as u64) << 28)
                                ^ ((body_id as u64) << 42),
                        ) * (0.02 * dx);
                        let p2 = rot.rotate(Vec2::new(lx + jit.x, ly + jit.y));
                        world.push_particle(
                            center + Vec3::new(p2.x, p2.y, lz + jit.z),
                            vel,
                            mat,
                            body_id,
                            Some(target.temp_k),
                        );
                    }
                }
            }
        }
        TargetKind::TriangleWedge { width, height, mat } => {
            let body_id = world.alloc_body_id();
            let hw = (0.5 * *width).max(1.0);
            let hh = (0.5 * *height).max(1.0);
            let hz = 0.5 * target_depth_z(*height);
            let nx = (hw / dx).ceil() as i32;
            let ny = (hh / dx).ceil() as i32;
            let nz = (hz / dx).floor() as i32;
            for iz in -nz..=nz {
                let lz = iz as f32 * dx;
                for iy in -ny..=ny {
                    let ly = iy as f32 * dx;
                    for ix in -nx..=nx {
                        let lx = ix as f32 * dx;
                        if lx < -hw || lx > hw {
                            continue;
                        }
                        let s = (lx + hw) / (2.0 * hw);
                        if ly.abs() <= hh * (1.0 - s) {
                            let jit = hash_jitter_3d(
                                ((ix + 4096) as u64)
                                    ^ (((iy + 4096) as u64) << 14)
                                    ^ (((iz + 4096) as u64) << 28),
                            ) * (0.025 * dx);
                            let p2 = rot.rotate(Vec2::new(lx + jit.x, ly + jit.y));
                            world.push_particle(
                                center + Vec3::new(p2.x, p2.y, lz + jit.z),
                                vel,
                                *mat,
                                body_id,
                                Some(target.temp_k),
                            );
                        }
                    }
                }
            }
        }
        TargetKind::Ellipse { rx, ry, mat } => {
            let body_id = world.alloc_body_id();
            let rx = rx.max(0.8);
            let ry = ry.max(0.8);
            let rz = rx.min(ry).max(0.8);
            let nx = (rx / dx).ceil() as i32;
            let ny = (ry / dx).ceil() as i32;
            let nz = (rz / dx).ceil() as i32;
            for iz in -nz..=nz {
                let lz = iz as f32 * dx;
                for iy in -ny..=ny {
                    let ly = iy as f32 * dx;
                    for ix in -nx..=nx {
                        let lx = ix as f32 * dx;
                        if (lx / rx).powi(2) + (ly / ry).powi(2) + (lz / rz).powi(2) <= 1.0 {
                            let jit = hash_jitter_3d(
                                ((ix + 4096) as u64)
                                    ^ (((iy + 4096) as u64) << 14)
                                    ^ (((iz + 4096) as u64) << 28),
                            ) * (0.025 * dx);
                            let p2 = rot.rotate(Vec2::new(lx + jit.x, ly + jit.y));
                            world.push_particle(
                                center + Vec3::new(p2.x, p2.y, lz + jit.z),
                                vel,
                                *mat,
                                body_id,
                                Some(target.temp_k),
                            );
                        }
                    }
                }
            }
        }
        TargetKind::HollowRing {
            outer_r,
            wall_thick,
            mat,
        } => {
            let body_id = world.alloc_body_id();
            let outer_r = outer_r.max(1.5);
            let inner_r = (outer_r - wall_thick.max(dx * 1.4)).max(0.0);
            let r_out2 = outer_r * outer_r;
            let r_in2 = inner_r * inner_r;
            let n = (outer_r / dx).ceil() as i32;
            for iz in -n..=n {
                let lz = iz as f32 * dx;
                for iy in -n..=n {
                    let ly = iy as f32 * dx;
                    for ix in -n..=n {
                        let lx = ix as f32 * dx;
                        let r2 = lx * lx + ly * ly + lz * lz;
                        if r2 <= r_out2 && r2 >= r_in2 {
                            let jit = hash_jitter_3d(
                                ((ix + 4096) as u64)
                                    ^ (((iy + 4096) as u64) << 14)
                                    ^ (((iz + 4096) as u64) << 28),
                            ) * (0.025 * dx);
                            world.push_particle(
                                center + Vec3::new(lx, ly, lz) + jit,
                                vel,
                                *mat,
                                body_id,
                                Some(target.temp_k),
                            );
                        }
                    }
                }
            }
        }
        TargetKind::LayeredPlanet { shells } => {
            if shells.is_empty() {
                return;
            }
            let body_id = world.alloc_body_id();
            let mut acc_r = 0.0f32;
            let cumulative: Vec<(f32, MaterialId, f32)> = shells
                .iter()
                .map(|s| {
                    acc_r += s.thickness.max(0.5);
                    (acc_r, s.mat, s.temp_k)
                })
                .collect();
            let max_r = cumulative.last().map_or(2.0, |c| c.0);
            let n = (max_r / dx).ceil() as i32;
            for iz in -n..=n {
                let lz = iz as f32 * dx;
                for iy in -n..=n {
                    let ly = iy as f32 * dx;
                    for ix in -n..=n {
                        let lx = ix as f32 * dx;
                        let local = Vec3::new(lx, ly, lz);
                        let r = local.length();
                        if r <= max_r {
                            let mut mat = cumulative[cumulative.len() - 1].1;
                            let mut temp = cumulative[cumulative.len() - 1].2;
                            for &(sr, sm, st) in &cumulative {
                                if r <= sr {
                                    mat = sm;
                                    temp = st;
                                    break;
                                }
                            }
                            let jit = hash_jitter_3d(
                                ((ix + 4096) as u64)
                                    ^ (((iy + 4096) as u64) << 14)
                                    ^ (((iz + 4096) as u64) << 28),
                            ) * (0.025 * dx);
                            world.push_particle(
                                center + local + jit,
                                vel,
                                mat,
                                body_id,
                                Some(temp),
                            );
                        }
                    }
                }
            }
        }
        TargetKind::Blueprint { bp } => {
            spawn_blueprint_extruded_3d(world, bp, center, angle, vel, Some(target.temp_k));
        }
    }
}

pub fn spawn_projectile_3d(world: &mut ContinuumWorld3D, proj: &ProjectileSpec, origin_z: f32) {
    let origin = Vec3::new(proj.pos.x, proj.pos.y, origin_z);
    let v2 = proj.vel_cm_per_us();
    let vel = Vec3::new(v2.x, v2.y, 0.0);
    let angle = proj.angle_deg.to_radians();
    let rot = Vec2::from_angle(angle);
    let dx = world.dx;

    if let Some(bp) = &proj.blueprint {
        spawn_blueprint_revolved_3d(world, bp, origin, angle, vel, Some(proj.temp_k));
        return;
    }

    let body_id = world.alloc_body_id();
    match proj.shape {
        ProjectileShape::CustomBlueprint => {
            let bp = BuiltinProjectileBp::HeatWarhead.build();
            spawn_blueprint_revolved_3d(world, &bp, origin, angle, vel, Some(proj.temp_k));
        }
        ProjectileShape::Sphere => {
            let r_max = proj.radius_cm.max(dx * 0.9);
            let n = (r_max / dx).ceil() as i32;
            for iz in -n..=n {
                for iy in -n..=n {
                    for ix in -n..=n {
                        let local = Vec3::new(ix as f32 * dx, iy as f32 * dx, iz as f32 * dx);
                        if local.length() <= r_max {
                            let jit = hash_jitter_3d(
                                ((ix + 2048) as u64)
                                    ^ (((iy + 2048) as u64) << 14)
                                    ^ (((iz + 2048) as u64) << 28),
                            ) * (0.025 * dx);
                            world.push_particle(
                                origin + local + jit,
                                vel,
                                proj.mat,
                                body_id,
                                Some(proj.temp_k),
                            );
                        }
                    }
                }
            }
        }
        ProjectileShape::DifferentiatedAsteroid => {
            let r_outer = proj.radius_cm.max(1.2);
            let r_core = (r_outer * proj.core_frac.clamp(0.15, 0.85)).max(0.6);
            let core_t = proj.temp_k.max(220.0)
                + if proj.core_mat == MaterialId::PlanetaryIron {
                    180.0
                } else {
                    0.0
                };
            let n = (r_outer / dx).ceil() as i32;
            for iz in -n..=n {
                for iy in -n..=n {
                    for ix in -n..=n {
                        let local = Vec3::new(ix as f32 * dx, iy as f32 * dx, iz as f32 * dx);
                        let r = local.length();
                        if r <= r_outer {
                            let (mat, t) = if r <= r_core {
                                (proj.core_mat, core_t)
                            } else {
                                (proj.mat, proj.temp_k)
                            };
                            let jit = hash_jitter_3d(
                                ((ix + 2048) as u64)
                                    ^ (((iy + 2048) as u64) << 14)
                                    ^ (((iz + 2048) as u64) << 28),
                            ) * (0.025 * dx);
                            world.push_particle(origin + local + jit, vel, mat, body_id, Some(t));
                        }
                    }
                }
            }
        }
        ProjectileShape::LongRodDart => {
            let half_len = (0.5 * proj.length_cm).max(2.0);
            let half_rad = proj.radius_cm.max(dx * 0.75);
            let nose_start = half_len * 0.58;
            let nx = (half_len / dx).ceil() as i32;
            let nr = ((2.2 * half_rad) / dx).ceil() as i32;
            for iz in -nr..=nr {
                let lz = iz as f32 * dx;
                for iy in -nr..=nr {
                    let ly = iy as f32 * dx;
                    let rad = (ly * ly + lz * lz).sqrt();
                    for ix in -nx..=nx {
                        let lx = ix as f32 * dx;
                        if lx < -half_len || lx > half_len {
                            continue;
                        }
                        let in_body = if lx > nose_start {
                            let t = (lx - nose_start) / (half_len - nose_start);
                            rad <= half_rad * (1.0 - 0.80 * t)
                        } else if lx < -half_len * 0.72 {
                            let t = (-lx - half_len * 0.72) / (half_len * 0.28);
                            let fin_r = half_rad * (1.0 + 1.15 * t);
                            rad <= half_rad
                                || (ly.abs() <= fin_r && lz.abs() <= 0.55 * dx)
                                || (lz.abs() <= fin_r && ly.abs() <= 0.55 * dx)
                        } else {
                            rad <= half_rad
                        };
                        if in_body {
                            let p2 = rot.rotate(Vec2::new(lx, ly));
                            world.push_particle(
                                origin + Vec3::new(p2.x, p2.y, lz),
                                vel,
                                proj.mat,
                                body_id,
                                Some(proj.temp_k),
                            );
                        }
                    }
                }
            }
        }
        ProjectileShape::Ellipse => {
            let rx = (0.5 * proj.length_cm).max(1.0);
            let ry = proj.radius_cm.max(0.8);
            let rz = ry;
            let nx = (rx / dx).ceil() as i32;
            let ny = (ry / dx).ceil() as i32;
            for iz in -ny..=ny {
                let lz = iz as f32 * dx;
                for iy in -ny..=ny {
                    let ly = iy as f32 * dx;
                    for ix in -nx..=nx {
                        let lx = ix as f32 * dx;
                        if (lx / rx).powi(2) + (ly / ry).powi(2) + (lz / rz).powi(2) <= 1.0 {
                            let p2 = rot.rotate(Vec2::new(lx, ly));
                            world.push_particle(
                                origin + Vec3::new(p2.x, p2.y, lz),
                                vel,
                                proj.mat,
                                body_id,
                                Some(proj.temp_k),
                            );
                        }
                    }
                }
            }
        }
        ProjectileShape::HollowRing => {
            let outer_r = proj.radius_cm.max(1.8);
            let wall = (outer_r * proj.core_frac.clamp(0.15, 0.85)).max(dx * 1.4);
            let inner_r = (outer_r - wall).max(0.0);
            let r_out2 = outer_r * outer_r;
            let r_in2 = inner_r * inner_r;
            let n = (outer_r / dx).ceil() as i32;
            for iz in -n..=n {
                for iy in -n..=n {
                    for ix in -n..=n {
                        let local = Vec3::new(ix as f32 * dx, iy as f32 * dx, iz as f32 * dx);
                        let r2 = local.length_squared();
                        if r2 <= r_out2 && r2 >= r_in2 {
                            world.push_particle(
                                origin + local,
                                vel,
                                proj.mat,
                                body_id,
                                Some(proj.temp_k),
                            );
                        }
                    }
                }
            }
        }
        ProjectileShape::BluntSlug => {
            let half_len = (0.5 * proj.length_cm).max(1.0);
            let rad_max = proj.radius_cm.max(0.8);
            let nx = (half_len / dx).ceil() as i32;
            let nr = (rad_max / dx).ceil() as i32;
            for iz in -nr..=nr {
                let lz = iz as f32 * dx;
                for iy in -nr..=nr {
                    let ly = iy as f32 * dx;
                    if ly * ly + lz * lz > rad_max * rad_max {
                        continue;
                    }
                    for ix in -nx..=nx {
                        let lx = ix as f32 * dx;
                        if lx.abs() <= half_len {
                            let p2 = rot.rotate(Vec2::new(lx, ly));
                            world.push_particle(
                                origin + Vec3::new(p2.x, p2.y, lz),
                                vel,
                                proj.mat,
                                body_id,
                                Some(proj.temp_k),
                            );
                        }
                    }
                }
            }
        }
        ProjectileShape::Wedge => {
            let hw = (0.5 * proj.length_cm).max(1.5);
            let hr = proj.radius_cm.max(1.0);
            let nx = (hw / dx).ceil() as i32;
            let nr = (hr / dx).ceil() as i32;
            for iz in -nr..=nr {
                let lz = iz as f32 * dx;
                for iy in -nr..=nr {
                    let ly = iy as f32 * dx;
                    let rad = (ly * ly + lz * lz).sqrt();
                    for ix in -nx..=nx {
                        let lx = ix as f32 * dx;
                        if lx < -hw || lx > hw {
                            continue;
                        }
                        let s = (lx + hw) / (2.0 * hw);
                        if rad <= hr * (1.0 - s) {
                            let p2 = rot.rotate(Vec2::new(lx, ly));
                            world.push_particle(
                                origin + Vec3::new(p2.x, p2.y, lz),
                                vel,
                                proj.mat,
                                body_id,
                                Some(proj.temp_k),
                            );
                        }
                    }
                }
            }
        }
        ProjectileShape::ShapedJet => {
            let half_len = (0.5 * proj.length_cm).max(3.0);
            let base_rad = proj.radius_cm.max(dx * 0.65);
            let dir3 = Vec3::new(rot.x, rot.y, 0.0);
            let v_mag = vel.length().max(0.25);
            let nx = (half_len / dx).ceil() as i32;
            let nr = ((1.5 * base_rad) / dx).ceil() as i32;
            for iz in -nr..=nr {
                let lz = iz as f32 * dx;
                for iy in -nr..=nr {
                    let ly = iy as f32 * dx;
                    let rad = (ly * ly + lz * lz).sqrt();
                    for ix in -nx..=nx {
                        let lx = ix as f32 * dx;
                        if lx < -half_len || lx > half_len {
                            continue;
                        }
                        let s = (lx + half_len) / (2.0 * half_len);
                        let jet_r = base_rad * (1.45 - 0.65 * s);
                        if rad <= jet_r {
                            let local_v = dir3 * (v_mag * (0.48 + 0.52 * s));
                            let p2 = rot.rotate(Vec2::new(lx, ly));
                            world.push_particle(
                                origin + Vec3::new(p2.x, p2.y, lz),
                                local_v,
                                proj.mat,
                                body_id,
                                Some(proj.temp_k),
                            );
                        }
                    }
                }
            }
        }
    }
}

/// Lift any 2D `SceneSpec` into a true volumetric 3D `ContinuumWorld3D` with adaptive particle budget
/// and calibrated 3D self-gravity scaling.
pub fn build_world_3d_from_scene(scene: &SceneSpec, base_dx_3d: f32) -> ContinuumWorld3D {
    let max_budget: f32 = if cfg!(target_arch = "wasm32") {
        42_000.0
    } else {
        112_000.0
    };
    let est_vol: f32 = scene.targets.iter().map(estimate_target_volume).sum::<f32>()
        + scene
            .projectiles
            .iter()
            .map(estimate_projectile_volume)
            .sum::<f32>();

    let dx3 = if est_vol > 1.0 {
        (est_vol / max_budget).cbrt().max(base_dx_3d)
    } else {
        base_dx_3d
    };

    let mut world = ContinuumWorld3D::new(dx3);
    let (eff_grav, eff_g_2d) = scene.effective_self_gravity();
    world.self_gravity = eff_grav;

    for target in &scene.targets {
        spawn_target_3d(&mut world, target);
    }
    for proj in &scene.projectiles {
        spawn_projectile_3d(&mut world, proj, 0.0);
    }

    if eff_grav && eff_g_2d > 0.0 {
        // Calibrate 3D gravitational constant so 3D spherical mass matches 2D preset orbital speeds & accelerations!
        let m_2d_est: f32 = scene
            .targets
            .iter()
            .map(TargetSpec::estimate_mass)
            .sum::<f32>()
            .max(1.0);
        let m_3d_actual: f32 = world.mass.iter().copied().sum::<f32>().max(1.0);
        let ratio = (m_2d_est / m_3d_actual).clamp(0.015, 1.0);
        world.grav_g = eff_g_2d * ratio;
        world.equilibrate_self_gravity();
    } else {
        world.grav_g = 0.0;
    }

    world.record_telemetry();
    world
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenarios::{preset_to_scene, ScenarioPreset};

    #[test]
    fn test_3d_heat_warhead_detonates_and_stays_finite() {
        let scene = preset_to_scene(ScenarioPreset::HeatVsRhaArmor);
        let mut world = build_world_3d_from_scene(&scene, 1.25);
        assert!(world.len() > 2_000, "3D HEAT scene should spawn >2000 volumetric particles");
        let max_z = world.pos.iter().map(|p| p.z.abs()).fold(0.0f32, f32::max);
        assert!(max_z > 3.0, "3D HEAT scene should have true 3D Z thickness (got {max_z})");

        for _ in 0..80 {
            let dt = world.compute_cfl_dt();
            world.step(dt);
        }
        assert!(
            world.pos.iter().all(|p| p.is_finite()),
            "All 3D particle positions must remain finite"
        );
        assert!(
            world.detonated_count > 10,
            "3D HEAT warhead should trigger reactive detonation on impact (got {})",
            world.detonated_count
        );
    }

    #[test]
    fn test_3d_planetary_gravity_hydrostatic_and_orbit() {
        let scene = preset_to_scene(ScenarioPreset::PlanetaryImpact);
        let mut world = build_world_3d_from_scene(&scene, 1.35);
        assert!(world.self_gravity && world.grav_g > 0.0);
        let peak_p0 = world.sph_pressure.iter().copied().fold(0.0f32, f32::max);
        assert!(peak_p0 > 0.0, "Equilibrated 3D planet core should have positive pressure");

        for _ in 0..45 {
            let dt = world.compute_cfl_dt();
            world.step(dt);
        }
        assert!(world.pos.iter().all(|p| p.is_finite()));
        assert!(world.vel.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn test_3d_snapshot_roundtrip_and_live_tools() {
        let mut world = ContinuumWorld3D::new(1.1);
        let bid = world.alloc_body_id();
        let added = world.paint_matter_sphere(
            Vec3::ZERO,
            3.5,
            MaterialId::CompB,
            Vec3::ZERO,
            Some(293.0),
            bid,
        );
        assert!(added > 30);
        let snap = world.capture_snapshot();
        let det = world.detonate_explosives(None);
        assert_eq!(det, added);
        assert_eq!(world.detonated_count, added);
        world.restore_snapshot(&snap, false);
        assert_eq!(world.detonated_count, 0);
        let erased = world.erase_matter_sphere(Vec3::ZERO, 2.0);
        assert!(erased > 0 && world.len() < added);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_3d_vulkan_gpu_parity_with_cpu() {
        let Ok(mut vk3) = crate::vulkan_gpu3d::VulkanPhysicsEngine3D::new() else {
            return;
        };
        let scene = preset_to_scene(ScenarioPreset::PlanetaryImpact);
        let mut w_cpu = build_world_3d_from_scene(&scene, 1.8);
        let mut w_gpu = build_world_3d_from_scene(&scene, 1.8);
        let dt = 0.045f32;
        for _ in 0..16 {
            w_cpu.step(dt);
        }
        vk3.step_batch(&mut w_gpu, 16, dt);
        assert_eq!(w_cpu.len(), w_gpu.len());
        let mut max_pos_diff = 0.0f32;
        for i in 0..w_cpu.len() {
            assert!(w_gpu.pos[i].is_finite(), "GPU 3D pos NaN at {i}");
            max_pos_diff = max_pos_diff.max((w_cpu.pos[i] - w_gpu.pos[i]).length());
        }
        assert!(
            max_pos_diff < 0.35,
            "3D CPU vs Vulkan GPU position divergence too large: {max_pos_diff}"
        );
    }
}
