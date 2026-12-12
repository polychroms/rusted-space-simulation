use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Stroke};
use glam::{Vec2, Vec3};

use crate::materials::MaterialId;
use crate::par::*;
use crate::physics3d::ContinuumWorld3D;
use crate::render::{blackbody_glow, inferno_map, lerp_rgb, plume_fbm_lut, turbo_map, VisMode};

const BAND_H: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewPreset3D {
    Iso34,
    FrontXY,
    TopXZ,
    SideYZ,
    Cutaway34,
}

impl ViewPreset3D {
    pub const ALL: [ViewPreset3D; 5] = [
        ViewPreset3D::Iso34,
        ViewPreset3D::FrontXY,
        ViewPreset3D::TopXZ,
        ViewPreset3D::SideYZ,
        ViewPreset3D::Cutaway34,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Iso34 => "Iso 3/4",
            Self::FrontXY => "Front",
            Self::TopXZ => "Top",
            Self::SideYZ => "Side",
            Self::Cutaway34 => "Cutaway",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Camera3D {
    pub target: Vec3,
    pub yaw: f32,      // radians around +Y (0 = looking from +Z toward -Z)
    pub pitch: f32,    // radians elevation (-1.48..1.48)
    pub distance: f32, // cm from target
    pub fov_y_deg: f32,
}

impl Default for Camera3D {
    fn default() -> Self {
        Self {
            target: Vec3::new(2.0, 0.0, 0.0),
            yaw: 0.56,
            pitch: 0.34,
            distance: 92.0,
            fov_y_deg: 42.0,
        }
    }
}

impl Camera3D {
    pub fn apply_preset(&mut self, preset: ViewPreset3D) {
        match preset {
            ViewPreset3D::Iso34 => {
                self.yaw = 0.56;
                self.pitch = 0.34;
            }
            ViewPreset3D::FrontXY => {
                self.yaw = 0.0;
                self.pitch = 0.0;
            }
            ViewPreset3D::TopXZ => {
                self.yaw = 0.0;
                self.pitch = 1.46;
            }
            ViewPreset3D::SideYZ => {
                self.yaw = std::f32::consts::FRAC_PI_2;
                self.pitch = 0.08;
            }
            ViewPreset3D::Cutaway34 => {
                self.yaw = 0.42;
                self.pitch = 0.26;
            }
        }
    }

    /// Returns `(eye, right, up, forward)` orthonormal world-space basis.
    #[inline]
    pub fn basis(&self) -> (Vec3, Vec3, Vec3, Vec3) {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let offset_dir = Vec3::new(sy * cp, sp, cy * cp);
        let eye = self.target + offset_dir * self.distance;
        let forward = (-offset_dir).normalize();
        let world_up = Vec3::Y;
        let right = forward.cross(world_up).normalize_or(Vec3::X);
        let up = right.cross(forward).normalize();
        (eye, right, up, forward)
    }

    #[inline]
    pub fn focal_px(&self, height: f32) -> f32 {
        let half_fov = (0.5 * self.fov_y_deg.to_radians()).clamp(0.15, 1.25);
        0.5 * height / half_fov.tan()
    }

    /// Project a 3D world point to `(sx, sy, depth_cam, focal_over_z)`.
    #[inline]
    pub fn project(
        &self,
        p: Vec3,
        width: f32,
        height: f32,
    ) -> Option<(f32, f32, f32, f32)> {
        let (eye, right, up, forward) = self.basis();
        let rel = p - eye;
        let z_cam = rel.dot(forward);
        if z_cam <= 0.5 {
            return None;
        }
        let focal = self.focal_px(height);
        let scale = focal / z_cam;
        let sx = 0.5 * width + rel.dot(right) * scale;
        let sy = 0.5 * height - rel.dot(up) * scale;
        Some((sx, sy, z_cam, scale))
    }

    /// Build a world-space ray `(origin, dir)` from local viewport pixel `(lx, ly)`.
    pub fn ray_from_screen(&self, local: Vec2, width: f32, height: f32) -> (Vec3, Vec3) {
        let (eye, right, up, forward) = self.basis();
        let focal = self.focal_px(height);
        let x = (local.x - 0.5 * width) / focal;
        let y = (0.5 * height - local.y) / focal;
        let dir = (forward + right * x + up * y).normalize();
        (eye, dir)
    }

    /// Intersect a screen pixel ray with the horizontal plane `z = plane_z` (fallback: camera target plane).
    pub fn screen_to_plane_z(&self, local: Vec2, width: f32, height: f32, plane_z: f32) -> Vec3 {
        let (origin, dir) = self.ray_from_screen(local, width, height);
        if dir.z.abs() > 0.12 {
            let t = (plane_z - origin.z) / dir.z;
            if t > 0.5 && t < self.distance * 8.0 {
                return origin + dir * t;
            }
        }
        let (_, _, _, forward) = self.basis();
        let denom = dir.dot(forward).max(0.1);
        let t = (self.target - origin).dot(forward) / denom;
        origin + dir * t.max(1.0)
    }

    pub fn fit_world(&mut self, world: &ContinuumWorld3D) {
        if world.len() == 0 {
            self.target = Vec3::ZERO;
            self.distance = 85.0;
            return;
        }
        let mut tot_m = 0.0f32;
        let mut com = Vec3::ZERO;
        for i in 0..world.len() {
            if world.det_state[i] == 2 {
                continue;
            }
            let p = world.pos[i];
            if p.is_finite() {
                let m = world.mass[i];
                tot_m += m;
                com += p * m;
            }
        }
        if tot_m <= 0.0 {
            self.target = Vec3::ZERO;
            self.distance = 85.0;
            return;
        }
        com /= tot_m;
        let mut r2_sum = 0.0f32;
        for i in 0..world.len() {
            if world.det_state[i] == 2 {
                continue;
            }
            let p = world.pos[i];
            if p.is_finite() {
                r2_sum += world.mass[i] * (p - com).length_squared();
            }
        }
        let r_rms = (r2_sum / tot_m).sqrt().max(7.0);
        self.target = com;
        self.distance = (r_rms * 4.4).clamp(18.0, 520.0);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Render3DOpts {
    pub vis_mode: VisMode,
    pub show_starfield: bool,
    pub show_grid: bool,
    pub cutaway_enabled: bool,
    pub cutaway_z: f32,
}

#[inline]
pub(crate) fn particle_color_3d(world: &ContinuumWorld3D, i: usize, mode: VisMode) -> ([u8; 3], bool) {
    let props = world.mat[i].props();
    let temp = world.temp[i];
    let dmg = world.damage[i];
    let det = world.det_state[i];
    let det_age = world.det_age[i];
    let is_melted = temp >= props.melt_temp;

    match mode {
        VisMode::MaterialThermal => {
            if det == 2 {
                let (c, halo) = if det_age < 2.2 {
                    (
                        lerp_rgb([1.0, 0.99, 0.94], [1.0, 0.84, 0.32], det_age / 2.2),
                        true,
                    )
                } else if det_age < 13.0 {
                    (
                        lerp_rgb(
                            [1.0, 0.84, 0.32],
                            [0.92, 0.34, 0.08],
                            (det_age - 2.2) / 10.8,
                        ),
                        det_age < 11.0,
                    )
                } else {
                    (
                        lerp_rgb(
                            [0.92, 0.34, 0.08],
                            [0.21, 0.22, 0.25],
                            ((det_age - 13.0) / 18.0).clamp(0.0, 1.0),
                        ),
                        false,
                    )
                };
                return (
                    [(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8],
                    halo,
                );
            } else if det == 1 {
                return ([255, 168, 52], true);
            }

            let seed = world.seed[i];
            let grain_u = (((seed >> 8) & 0xFF) as f32 / 255.0) - 0.5;
            let tint_u = (((seed >> 16) & 0xFF) as f32 / 255.0) - 0.5;
            let grain_amp = if props.is_ductile() { 0.10 } else { 0.16 };
            let grain_mult = (1.0 + grain_amp * grain_u).clamp(0.82, 1.18);
            let base = [
                (props.color[0] as f32 / 255.0 * grain_mult + 0.015 * tint_u).clamp(0.0, 1.0),
                (props.color[1] as f32 / 255.0 * grain_mult + 0.004 * tint_u).clamp(0.0, 1.0),
                (props.color[2] as f32 / 255.0 * grain_mult - 0.015 * tint_u).clamp(0.0, 1.0),
            ];
            let crack_shade = if !is_melted && dmg > 0.14 && dmg < 0.92 {
                1.0 - 0.38 * ((dmg - 0.14) / 0.70).clamp(0.0, 1.0)
            } else if !is_melted && dmg >= 0.92 {
                0.86
            } else {
                1.0
            };
            let comp_boost = ((world.rho[i] / world.rho0[i] - 1.0) * 1.10).clamp(0.0, 0.28);
            let shock_flash = (world.shock_rate[i] * 2.1).clamp(0.0, 0.44);
            let mut rgb = [
                (base[0] * crack_shade + 0.30 * comp_boost + 0.40 * shock_flash).clamp(0.0, 1.0),
                (base[1] * crack_shade + 0.35 * comp_boost + 0.48 * shock_flash).clamp(0.0, 1.0),
                (base[2] * crack_shade + 0.42 * comp_boost + 0.60 * shock_flash).clamp(0.0, 1.0),
            ];
            let (glow, g_amt) = blackbody_glow(temp);
            if g_amt > 0.0 {
                rgb = lerp_rgb(rgb, glow, g_amt);
            }
            (
                [
                    (rgb[0] * 255.0) as u8,
                    (rgb[1] * 255.0) as u8,
                    (rgb[2] * 255.0) as u8,
                ],
                temp > 1750.0,
            )
        }
        VisMode::ShockPressure => {
            let p_gpa = world.net_pressure[i] * 100.0;
            if p_gpa >= 0.0 {
                let t = (p_gpa / 38.0).max(0.0).sqrt().clamp(0.0, 1.0);
                let s = (t + (world.shock_rate[i] * 2.2).clamp(0.0, 0.35)).clamp(0.0, 1.0);
                let c = if s < 0.35 {
                    lerp_rgb([0.13, 0.16, 0.23], [0.08, 0.58, 0.92], s / 0.35)
                } else if s < 0.75 {
                    lerp_rgb([0.08, 0.58, 0.92], [0.42, 0.98, 0.96], (s - 0.35) / 0.40)
                } else {
                    lerp_rgb([0.42, 0.98, 0.96], [1.00, 0.98, 0.76], (s - 0.75) / 0.25)
                };
                (
                    [(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8],
                    s > 0.72,
                )
            } else {
                let t = ((-p_gpa) / 3.2).sqrt().clamp(0.0, 1.0);
                let c = lerp_rgb([0.13, 0.16, 0.23], [1.00, 0.14, 0.58], t);
                (
                    [(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8],
                    t > 0.65,
                )
            }
        }
        VisMode::PlasticStrain => {
            let s = (world.plastic_strain[i] / 0.65).sqrt().clamp(0.0, 1.0);
            (inferno_map(s), s > 0.80)
        }
        VisMode::DamageAndPhase => {
            if det == 2 {
                ([255, 232, 92], det_age < 3.5)
            } else if det == 1 {
                ([255, 150, 40], true)
            } else if is_melted {
                ([238, 120, 255], true)
            } else if dmg >= 0.85 {
                ([250, 74, 58], false)
            } else if dmg > 0.12 {
                let t = ((dmg - 0.12) / 0.73).clamp(0.0, 1.0);
                let c = lerp_rgb([0.95, 0.78, 0.18], [0.98, 0.29, 0.22], t);
                (
                    [(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8],
                    false,
                )
            } else if world.plastic_strain[i] > 0.015 {
                let t = (world.plastic_strain[i] / 0.35).clamp(0.0, 1.0);
                let c = lerp_rgb([0.16, 0.56, 0.72], [0.18, 0.88, 0.56], t);
                (
                    [(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8],
                    false,
                )
            } else {
                ([52, 108, 176], false)
            }
        }
        VisMode::VelocityField => {
            let v_kms = world.vel[i].length() * 10.0;
            let t = (v_kms / 5.5).sqrt().clamp(0.0, 1.0);
            (turbo_map(t), v_kms > 4.5)
        }
        VisMode::TemperatureFlir => {
            let t = ((temp - 240.0) / 3400.0).max(0.0).sqrt().clamp(0.0, 1.0);
            (inferno_map(t), temp > 2200.0)
        }
        VisMode::BondNetworkXray => {
            if det == 2 {
                ([255, 215, 85], false)
            } else {
                let vm_gpa = world.von_mises_gpa(i);
                let t = (vm_gpa / 2.6).sqrt().clamp(0.0, 1.0);
                (turbo_map(t), vm_gpa > 2.2)
            }
        }
        VisMode::PenetrationXray => {
            let v_kms = world.vel[i].length() * 10.0;
            if det == 2 {
                let fade = (1.0 - (det_age / 12.0).clamp(0.0, 0.78)).clamp(0.22, 1.0);
                (
                    [(255.0 * fade) as u8, (218.0 * fade) as u8, (98.0 * fade) as u8],
                    det_age < 3.0,
                )
            } else if det == 1 {
                ([255, 130, 35], true)
            } else if v_kms < 0.22 && dmg < 0.22 {
                if props.is_energetic {
                    ([108, 72, 42], false)
                } else {
                    let dens_t = (props.rho0 / 18.0).clamp(0.0, 1.0);
                    let c = lerp_rgb([0.13, 0.18, 0.27], [0.26, 0.36, 0.52], dens_t);
                    (
                        [(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8],
                        false,
                    )
                }
            } else {
                let vt = (v_kms / 6.2).sqrt().clamp(0.15, 1.0);
                (turbo_map(vt), v_kms > 3.2)
            }
        }
    }
}

#[derive(Clone, Copy)]
struct DrawItem3D {
    sx: f32,
    sy: f32,
    z_cam: f32,
    r_px: f32,
    r_world: f32,
    col: [u8; 3],
    spec: u8,         // 0..255 specular gloss
    emissive: u8,     // 0..255 self-emission
    cut_edge: u8,     // 0..255 cross-section highlight
    is_plume: bool,
    det_age: f32,
    seed: u32,
}

#[derive(Clone, Copy)]
struct Staged3D {
    y0: usize,
    y1: usize,
    item: DrawItem3D,
}

pub struct PixelCanvas3D {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<Color32>,
    depth_buf: Vec<f32>,
    staged: Vec<Staged3D>,
    solid_items: Vec<DrawItem3D>,
    plume_items: Vec<DrawItem3D>,
    solid_bands: Vec<Vec<u32>>,
    plume_bands: Vec<Vec<u32>>,
}

impl PixelCanvas3D {
    pub fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            pixels: Vec::new(),
            depth_buf: Vec::new(),
            staged: Vec::new(),
            solid_items: Vec::new(),
            plume_items: Vec::new(),
            solid_bands: Vec::new(),
            plume_bands: Vec::new(),
        }
    }

    pub fn render(
        &mut self,
        world: &ContinuumWorld3D,
        cam: &Camera3D,
        width: usize,
        height: usize,
        opts: Render3DOpts,
    ) {
        let width = width.max(64);
        let height = height.max(64);
        let total = width * height;
        if self.width != width || self.height != height || self.pixels.len() != total {
            self.width = width;
            self.height = height;
            self.pixels.resize(total, Color32::from_rgb(9, 12, 18));
            self.depth_buf.resize(total, f32::INFINITY);
        }

        let wf = width as f32;
        let hf = height as f32;
        let (eye, right, up, forward) = cam.basis();
        let focal = cam.focal_px(hf);

        // 1. Background sky gradient + 3D parallax starfield + clear Z-buffer
        let num_bands = height.div_ceil(BAND_H);
        self.pixels
            .par_chunks_mut(width * BAND_H)
            .zip(self.depth_buf.par_chunks_mut(width * BAND_H))
            .enumerate()
            .for_each(|(b_idx, (pix_band, z_band))| {
                z_band.fill(f32::INFINITY);
                let y_start = b_idx * BAND_H;
                let rows = pix_band.len() / width;
                for r in 0..rows {
                    let y = y_start + r;
                    let v = y as f32 / hf;
                    let bg = Color32::from_rgb(
                        (7.0 + 6.0 * (1.0 - v)) as u8,
                        (10.0 + 8.0 * (1.0 - v)) as u8,
                        (16.0 + 13.0 * (1.0 - v)) as u8,
                    );
                    pix_band[r * width..(r + 1) * width].fill(bg);
                }
            });

        if opts.show_starfield {
            self.draw_starfield_3d(cam, width, height);
        }
        if opts.show_grid {
            self.draw_reference_grid_3d(cam, width, height, opts.cutaway_enabled, opts.cutaway_z);
        }

        // 2. Project & stage 3D particles in parallel
        let n_pts = world.len();
        self.staged.clear();
        self.solid_items.clear();
        self.plume_items.clear();

        if self.solid_bands.len() < num_bands {
            self.solid_bands.resize_with(num_bands, Vec::new);
        }
        for b in &mut self.solid_bands[..num_bands] {
            b.clear();
        }
        if self.plume_bands.len() < num_bands {
            self.plume_bands.resize_with(num_bands, Vec::new);
        }
        for b in &mut self.plume_bands[..num_bands] {
            b.clear();
        }

        if n_pts > 0 {
            let base_r_world = 0.68 * world.dx;
            let w_max_f = (width - 1) as f32;
            let h_max_f = (height - 1) as f32;
            let cut_on = opts.cutaway_enabled;
            let cut_z = opts.cutaway_z;
            let dx = world.dx;

            let stage_one = |i: usize| -> Option<Staged3D> {
                let p = world.pos[i];
                if !p.is_finite() {
                    return None;
                }
                let det = world.det_state[i];
                if cut_on && det != 2 && p.z > cut_z {
                    return None;
                }
                let rel = p - eye;
                let z_cam = rel.dot(forward);
                if z_cam <= 1.0 {
                    return None;
                }
                let scale = focal / z_cam;
                let sx = 0.5 * wf + rel.dot(right) * scale;
                let sy = 0.5 * hf - rel.dot(up) * scale;

                let (col, hot_halo) = particle_color_3d(world, i, opts.vis_mode);
                let mat = world.mat[i];
                let props = mat.props();

                let (r_world, is_plume, spec, emissive, cut_edge) = if det == 2 {
                    let age = world.det_age[i].max(0.0);
                    let rho_rel = (world.rho[i] / world.rho0[i].max(1e-4)).clamp(0.05, 2.4);
                    let exp_s = (1.0 / rho_rel).sqrt().clamp(1.0, 3.2);
                    let det_pow = if mat == MaterialId::ImpactFuze {
                        0.32
                    } else {
                        (props.detonation_energy / 0.056).clamp(0.25, 1.25).sqrt()
                    };
                    let rw = base_r_world * det_pow * (1.25 * exp_s).clamp(1.25, 3.2);
                    let em = if hot_halo || age < 12.0 { 235 } else { 40 };
                    (rw, true, 0u8, em, 0u8)
                } else {
                    let melted = world.temp[i] >= props.melt_temp;
                    let metallic = matches!(
                        props.category,
                        crate::materials::MaterialCategory::Metals
                    );
                    let sp = if melted {
                        220
                    } else if metallic {
                        165
                    } else if mat.is_gravity_material() {
                        210
                    } else {
                        55
                    };
                    let em = if hot_halo || det == 1 || mat.is_gravity_material() {
                        200
                    } else if world.temp[i] > 1100.0 {
                        (((world.temp[i] - 1100.0) / 1400.0).clamp(0.0, 1.0) * 190.0) as u8
                    } else {
                        0
                    };
                    let ce = if cut_on && (cut_z - p.z) < 1.15 * dx {
                        190u8
                    } else {
                        0u8
                    };
                    (base_r_world, false, sp, em, ce)
                };

                let r_px = (r_world * scale).clamp(0.85, if is_plume { 52.0 } else { 36.0 });
                if sx + r_px < 0.0 || sx - r_px > w_max_f || sy + r_px < 0.0 || sy - r_px > h_max_f {
                    return None;
                }
                let y0 = (sy - r_px).floor().clamp(0.0, h_max_f) as usize;
                let y1 = (sy + r_px).ceil().clamp(0.0, h_max_f) as usize;
                if y0 > y1 {
                    return None;
                }
                Some(Staged3D {
                    y0,
                    y1,
                    item: DrawItem3D {
                        sx,
                        sy,
                        z_cam,
                        r_px,
                        r_world,
                        col,
                        spec,
                        emissive,
                        cut_edge,
                        is_plume,
                        det_age: world.det_age[i],
                        seed: world.seed[i],
                    },
                })
            };

            self.staged = (0..n_pts).into_par_iter().filter_map(stage_one).collect();
            for st in &self.staged {
                let b0 = st.y0 / BAND_H;
                let b1 = (st.y1 / BAND_H).min(num_bands - 1);
                if st.item.is_plume {
                    let idx = self.plume_items.len() as u32;
                    self.plume_items.push(st.item);
                    for b in &mut self.plume_bands[b0..=b1] {
                        b.push(idx);
                    }
                } else {
                    let idx = self.solid_items.len() as u32;
                    self.solid_items.push(st.item);
                    for b in &mut self.solid_bands[b0..=b1] {
                        b.push(idx);
                    }
                }
            }
        }

        // 3. Band-parallel Z-buffered shaded 3D sphere & volumetric plume rasterization
        let solid_items = &self.solid_items;
        let plume_items = &self.plume_items;
        let solid_bands = &self.solid_bands[..num_bands];
        let plume_bands = &self.plume_bands[..num_bands];
        let fbm_lut = plume_fbm_lut();
        let cam_dist = cam.distance.max(10.0);

        // Camera-space key light (upper-left-front) & cool rim light
        let key_l = Vec3::new(-0.48, 0.62, 0.62).normalize();
        let half_v = (key_l + Vec3::Z).normalize();

        self.pixels
            .par_chunks_mut(width * BAND_H)
            .zip(self.depth_buf.par_chunks_mut(width * BAND_H))
            .enumerate()
            .for_each(|(b_idx, (pix_band, z_band))| {
                let band_y0 = b_idx * BAND_H;
                let band_rows = pix_band.len() / width;
                let band_y1 = band_y0 + band_rows - 1;

                // Pass A: Z-buffered shaded 3D spheres
                for &idx in &solid_bands[b_idx] {
                    let it = solid_items[idx as usize];
                    let r = it.r_px;
                    let inv_r = 1.0 / r.max(0.5);
                    let x0 = (it.sx - r).floor().max(0.0) as usize;
                    let x1 = (it.sx + r).ceil().min((width - 1) as f32) as usize;
                    let y0 = ((it.sy - r).floor().max(band_y0 as f32) as usize).max(band_y0);
                    let y1 = ((it.sy + r).ceil().min(band_y1 as f32) as usize).min(band_y1);

                    let br = it.col[0] as f32;
                    let bg = it.col[1] as f32;
                    let bb = it.col[2] as f32;
                    let spec_w = it.spec as f32 * (1.0 / 255.0);
                    let em_w = it.emissive as f32 * (1.0 / 255.0);
                    let cut_w = it.cut_edge as f32 * (1.0 / 255.0);
                    let depth_fade = (1.16 - 0.24 * (it.z_cam / cam_dist)).clamp(0.55, 1.08);

                    for py in y0..=y1 {
                        let ny = (it.sy - (py as f32 + 0.5)) * inv_r;
                        let ny2 = ny * ny;
                        if ny2 > 1.0 {
                            continue;
                        }
                        let row_off = (py - band_y0) * width;
                        for px in x0..=x1 {
                            let nx = ((px as f32 + 0.5) - it.sx) * inv_r;
                            let r2 = nx * nx + ny2;
                            if r2 > 1.0 {
                                continue;
                            }
                            let nz = (1.0 - r2).sqrt();
                            let z_pix = it.z_cam - nz * it.r_world;
                            let p_idx = row_off + px;
                            if z_pix >= z_band[p_idx] {
                                continue;
                            }
                            z_band[p_idx] = z_pix;

                            let n_dot_l = (nx * key_l.x + ny * key_l.y + nz * key_l.z).max(0.0);
                            let hemi = 0.28 + 0.14 * (0.5 * ny + 0.5);
                            let rim = (1.0 - nz).powi(2) * 0.22;
                            let diff = (hemi + 0.80 * n_dot_l) * (1.0 - 0.65 * em_w) + em_w;

                            let n_dot_h = (nx * half_v.x + ny * half_v.y + nz * half_v.z).max(0.0);
                            let h2 = n_dot_h * n_dot_h;
                            let h8 = h2 * h2 * h2 * h2;
                            let spec_add = spec_w * h8 * h8 * 135.0;

                            let mut rf = br * diff * depth_fade + spec_add + rim * 42.0;
                            let mut gf = bg * diff * depth_fade + spec_add + rim * 64.0;
                            let mut bf = bb * diff * depth_fade + spec_add + rim * 96.0;

                            if cut_w > 0.0 && nz > 0.62 {
                                let cw = cut_w * 0.22;
                                rf += cw * 75.0;
                                gf += cw * 165.0;
                                bf += cw * 210.0;
                            }

                            pix_band[p_idx] = Color32::from_rgb(
                                rf.clamp(0.0, 255.0) as u8,
                                gf.clamp(0.0, 255.0) as u8,
                                bf.clamp(0.0, 255.0) as u8,
                            );
                        }
                    }
                }

                // Pass B: Volumetric 3D detonation fireball & turbulent smoke plumes (depth-tested)
                for &idx in &plume_bands[b_idx] {
                    let it = plume_items[idx as usize];
                    let r = it.r_px;
                    let inv_r = 1.0 / r.max(0.5);
                    let x0 = (it.sx - r).floor().max(0.0) as usize;
                    let x1 = (it.sx + r).ceil().min((width - 1) as f32) as usize;
                    let y0 = ((it.sy - r).floor().max(band_y0 as f32) as usize).max(band_y0);
                    let y1 = ((it.sy + r).ceil().min(band_y1 as f32) as usize).min(band_y1);

                    let br = it.col[0] as f32;
                    let bg = it.col[1] as f32;
                    let bb = it.col[2] as f32;
                    let hot = (1.0 - (it.det_age / 13.0)).clamp(0.0, 1.0);
                    let ox = (it.seed & 255) as f32;
                    let oy = ((it.seed >> 8) & 255) as f32;

                    for py in y0..=y1 {
                        let ny = (it.sy - (py as f32 + 0.5)) * inv_r;
                        let ny2 = ny * ny;
                        if ny2 > 1.0 {
                            continue;
                        }
                        let row_off = (py - band_y0) * width;
                        for px in x0..=x1 {
                            let nx = ((px as f32 + 0.5) - it.sx) * inv_r;
                            let r2 = nx * nx + ny2;
                            if r2 > 1.0 {
                                continue;
                            }
                            let p_idx = row_off + px;
                            if it.z_cam - it.r_world * 0.4 > z_band[p_idx] {
                                continue;
                            }
                            let tx = ((ox + nx * 42.0).rem_euclid(256.0)) as usize & 255;
                            let ty = ((oy + ny * 42.0).rem_euclid(256.0)) as usize & 255;
                            let billow = fbm_lut[ty * 256 + tx][1] as f32 * (1.0 / 255.0);
                            let fall = (1.0 - r2).powf(1.6) * (0.55 + 0.45 * billow);
                            let dst = pix_band[p_idx];
                            if hot > 0.15 {
                                let add_a = (fall * (0.28 + 0.45 * hot)).clamp(0.0, 0.85);
                                pix_band[p_idx] = Color32::from_rgb(
                                    (dst.r() as f32 + br * add_a).min(255.0) as u8,
                                    (dst.g() as f32 + bg * add_a).min(255.0) as u8,
                                    (dst.b() as f32 + bb * add_a).min(255.0) as u8,
                                );
                            } else {
                                let alpha = (fall * 0.38).clamp(0.0, 0.55);
                                let inv_a = 1.0 - alpha;
                                pix_band[p_idx] = Color32::from_rgb(
                                    (dst.r() as f32 * inv_a + br * alpha).clamp(0.0, 255.0) as u8,
                                    (dst.g() as f32 * inv_a + bg * alpha).clamp(0.0, 255.0) as u8,
                                    (dst.b() as f32 * inv_a + bb * alpha).clamp(0.0, 255.0) as u8,
                                );
                            }
                        }
                    }
                }
            });
    }

    fn draw_starfield_3d(&mut self, cam: &Camera3D, width: usize, height: usize) {
        let (_, right, up, forward) = cam.basis();
        let wf = width as f32;
        let hf = height as f32;
        let focal = cam.focal_px(hf);

        let mut rng = 0x9E37_79B9_7F4A_7C15u64;
        let mut next_u = || -> f32 {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((rng >> 40) as f32) / ((1u64 << 24) as f32)
        };

        for _ in 0..380 {
            let z = next_u() * 2.0 - 1.0;
            let phi = next_u() * std::f32::consts::TAU;
            let r_xy = (1.0 - z * z).max(0.0).sqrt();
            let dir = Vec3::new(r_xy * phi.cos(), z, r_xy * phi.sin());
            let dz = dir.dot(forward);
            if dz <= 0.15 {
                continue;
            }
            let sx = 0.5 * wf + (dir.dot(right) / dz) * focal;
            let sy = 0.5 * hf - (dir.dot(up) / dz) * focal;
            let ix = sx.round() as isize;
            let iy = sy.round() as isize;
            if ix < 1 || iy < 1 || ix >= width as isize - 1 || iy >= height as isize - 1 {
                continue;
            }
            let lum = (85.0 + next_u() * 145.0) as u8;
            let tint = next_u();
            let col = if tint < 0.25 {
                Color32::from_rgb(lum, lum, (lum as u16 + 25).min(255) as u8)
            } else if tint > 0.80 {
                Color32::from_rgb((lum as u16 + 20).min(255) as u8, lum, lum.saturating_sub(25))
            } else {
                Color32::from_rgb(lum, lum, lum)
            };
            self.pixels[iy as usize * width + ix as usize] = col;
        }
    }

    fn draw_line_bg(&mut self, a: (f32, f32), b: (f32, f32), col: Color32) {
        let w = self.width as isize;
        let h = self.height as isize;
        let dx = b.0 - a.0;
        let dy = b.1 - a.1;
        let steps = dx.abs().max(dy.abs()).ceil() as usize;
        if steps == 0 || steps > 4096 {
            return;
        }
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let x = (a.0 + dx * t).round() as isize;
            let y = (a.1 + dy * t).round() as isize;
            if x >= 0 && y >= 0 && x < w && y < h {
                let idx = y as usize * self.width + x as usize;
                let dst = self.pixels[idx];
                self.pixels[idx] = Color32::from_rgb(
                    dst.r().max(col.r()),
                    dst.g().max(col.g()),
                    dst.b().max(col.b()),
                );
            }
        }
    }

    fn draw_reference_grid_3d(
        &mut self,
        cam: &Camera3D,
        width: usize,
        height: usize,
        cutaway_enabled: bool,
        cutaway_z: f32,
    ) {
        let wf = width as f32;
        let hf = height as f32;
        let step = if cam.distance > 160.0 {
            20.0
        } else if cam.distance > 70.0 {
            10.0
        } else {
            5.0
        };
        let half = step * 5.0;
        let y_floor = cam.target.y - (cam.distance * 0.24).clamp(14.0, 55.0);
        let cx0 = (cam.target.x / step).round() * step;
        let cz0 = (cam.target.z / step).round() * step;

        for k in -5..=5 {
            let off = k as f32 * step;
            let major = k == 0;
            let col = if major {
                Color32::from_rgb(30, 44, 68)
            } else {
                Color32::from_rgb(18, 25, 39)
            };
            if let (Some(p0), Some(p1)) = (
                cam.project(Vec3::new(cx0 - half, y_floor, cz0 + off), wf, hf),
                cam.project(Vec3::new(cx0 + half, y_floor, cz0 + off), wf, hf),
            ) {
                self.draw_line_bg((p0.0, p0.1), (p1.0, p1.1), col);
            }
            if let (Some(p0), Some(p1)) = (
                cam.project(Vec3::new(cx0 + off, y_floor, cz0 - half), wf, hf),
                cam.project(Vec3::new(cx0 + off, y_floor, cz0 + half), wf, hf),
            ) {
                self.draw_line_bg((p0.0, p0.1), (p1.0, p1.1), col);
            }
        }

        if cutaway_enabled {
            let cut_col = Color32::from_rgb(38, 108, 138);
            let s = (cam.distance * 0.30).clamp(18.0, 60.0);
            let corners = [
                Vec3::new(cam.target.x - s, cam.target.y - s * 0.65, cutaway_z),
                Vec3::new(cam.target.x + s, cam.target.y - s * 0.65, cutaway_z),
                Vec3::new(cam.target.x + s, cam.target.y + s * 0.65, cutaway_z),
                Vec3::new(cam.target.x - s, cam.target.y + s * 0.65, cutaway_z),
            ];
            for e in 0..4 {
                if let (Some(p0), Some(p1)) = (
                    cam.project(corners[e], wf, hf),
                    cam.project(corners[(e + 1) % 4], wf, hf),
                ) {
                    self.draw_line_bg((p0.0, p0.1), (p1.0, p1.1), cut_col);
                }
            }
        }
    }
}

/// Ray-pick closest visible 3D particle under cursor (respecting Z-cutaway slice).
pub fn pick_particle_3d(
    world: &ContinuumWorld3D,
    cam: &Camera3D,
    local: Vec2,
    width: f32,
    height: f32,
    cutaway_enabled: bool,
    cutaway_z: f32,
) -> Option<usize> {
    if world.len() == 0 {
        return None;
    }
    let (origin, dir) = cam.ray_from_screen(local, width, height);
    let pick_r = (1.6 * world.dx).max(1.2);
    let pick_r2 = pick_r * pick_r;
    let mut best: Option<(usize, f32)> = None;
    for i in 0..world.len() {
        let p = world.pos[i];
        if !p.is_finite() {
            continue;
        }
        if cutaway_enabled && world.det_state[i] != 2 && p.z > cutaway_z {
            continue;
        }
        let rel = p - origin;
        let t = rel.dot(dir);
        if t <= 0.5 {
            continue;
        }
        let perp2 = (rel - dir * t).length_squared();
        if perp2 <= pick_r2 && best.is_none_or(|(_, bt)| t < bt) {
            best = Some((i, t));
        }
    }
    best.map(|(idx, _)| idx)
}

/// Draw crisp X / Y / Z 3D orientation triad in bottom-left viewport corner.
pub fn draw_axis_triad_3d(painter: &egui::Painter, rect: Rect, cam: &Camera3D) {
    let (_, right, up, forward) = cam.basis();
    let center = Pos2::new(rect.min.x + 52.0, rect.max.y - 62.0);
    painter.circle_filled(center, 29.0, crate::ui_theme::BG_HUD);
    painter.circle_stroke(
        center,
        29.0,
        Stroke::new(1.0_f32, crate::ui_theme::BORDER_STRONG),
    );

    let axes = [
        (Vec3::X, "X", Color32::from_rgb(232, 92, 100)),
        (Vec3::Y, "Y", Color32::from_rgb(52, 199, 138)),
        (Vec3::Z, "Z", Color32::from_rgb(59, 152, 246)),
    ];
    let mut sorted: Vec<(f32, Vec2, &str, Color32)> = axes
        .iter()
        .map(|&(a, lbl, col)| {
            let depth = a.dot(forward);
            let scr = Vec2::new(a.dot(right), -a.dot(up));
            (depth, scr, lbl, col)
        })
        .collect();
    sorted.sort_by(|a, b| b.0.total_cmp(&a.0));

    for (_, scr, lbl, col) in sorted {
        let end = Pos2::new(center.x + scr.x * 19.0, center.y + scr.y * 19.0);
        painter.line_segment([center, end], Stroke::new(1.8_f32, col));
        painter.text(
            Pos2::new(center.x + scr.x * 24.5, center.y + scr.y * 24.5),
            Align2::CENTER_CENTER,
            lbl,
            FontId::monospace(9.2),
            col,
        );
    }
    painter.circle_filled(center, 2.2, crate::ui_theme::TEXT_SECONDARY);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics3d::build_world_3d_from_scene;
    use crate::scenarios::{preset_to_scene, ScenarioPreset};

    #[test]
    fn test_3d_renderer_produces_shaded_pixels_and_cutaway() {
        let scene = preset_to_scene(ScenarioPreset::PlanetaryImpact);
        let world = build_world_3d_from_scene(&scene, 1.4);
        let mut cam = Camera3D::default();
        cam.fit_world(&world);

        let mut canvas = PixelCanvas3D::new();
        let opts = Render3DOpts {
            vis_mode: VisMode::MaterialThermal,
            show_starfield: true,
            show_grid: true,
            cutaway_enabled: true,
            cutaway_z: 0.0,
        };
        canvas.render(&world, &cam, 320, 200, opts);
        assert_eq!(canvas.pixels.len(), 320 * 200);
        let bright = canvas
            .pixels
            .iter()
            .filter(|c| c.r() > 50 || c.g() > 50 || c.b() > 50)
            .count();
        assert!(bright > 250, "3D render should draw lit planet pixels (got {bright})");
    }
}
