use std::path::PathBuf;

use crate::color::Color32;
use glam::{Vec2, Vec3};

use crate::materials::{MaterialCategory, MaterialId};
use crate::par::*;
use crate::physics::ContinuumWorld;
use crate::physics3d::ContinuumWorld3D;
use crate::platform::{export_binary_asset, list_binary_files, SystemTime, UNIX_EPOCH};
use crate::render::{particle_color, plume_fbm_lut, Camera2D, VisMode};
use crate::render3d::{particle_color_3d, Camera3D, Render3DOpts};

const BAND_H: usize = 32;
const RPLAY_MAGIC: &[u8; 12] = b"RSSIM_PLAY01";

const FLAG_PLUME: u8 = 0x01;
const FLAG_HOT_HALO: u8 = 0x02;
const FLAG_METALLIC: u8 = 0x04;
const FLAG_MELTED: u8 = 0x08;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mp4Resolution {
    Hd720,
    FullHd1080,
    Viewport,
}

impl Mp4Resolution {
    pub const ALL: [Mp4Resolution; 3] = [
        Mp4Resolution::Hd720,
        Mp4Resolution::FullHd1080,
        Mp4Resolution::Viewport,
    ];

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::Hd720 => "720p",
            Self::FullHd1080 => "1080p",
            Self::Viewport => "Viewport",
        }
    }

    pub fn dimensions(self, vp_w: usize, vp_h: usize) -> (usize, usize) {
        let (w, h) = match self {
            Self::Hd720 => (1280, 720),
            Self::FullHd1080 => (1920, 1080),
            Self::Viewport => (vp_w.clamp(320, 2560), vp_h.clamp(240, 1440)),
        };
        // H.264 yuv420p requires even dimensions
        ((w & !1).max(64), (h & !1).max(64))
    }
}

/// Compact 16-byte pre-baked visual particle (no physics tensors/neighbors required for playback).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BakedParticle {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub rgb_flags: u32, // [r, g, b, flags]
}

impl BakedParticle {
    #[inline]
    pub fn pack(
        pos: Vec3,
        rgb: [u8; 3],
        is_plume: bool,
        hot_halo: bool,
        metallic: bool,
        melted: bool,
        radius_mult: f32,
    ) -> Self {
        let mut flags = 0u8;
        if is_plume {
            flags |= FLAG_PLUME;
        }
        if hot_halo {
            flags |= FLAG_HOT_HALO;
        }
        if metallic {
            flags |= FLAG_METALLIC;
        }
        if melted {
            flags |= FLAG_MELTED;
        }
        let size_code = (((radius_mult - 0.75) / 0.20).round() as i32).clamp(0, 15) as u8;
        flags |= size_code << 4;
        Self {
            x: pos.x,
            y: pos.y,
            z: pos.z,
            rgb_flags: u32::from_le_bytes([rgb[0], rgb[1], rgb[2], flags]),
        }
    }

    #[inline]
    pub fn rgb(self) -> [u8; 3] {
        let b = self.rgb_flags.to_le_bytes();
        [b[0], b[1], b[2]]
    }

    #[inline]
    pub fn flags(self) -> u8 {
        (self.rgb_flags >> 24) as u8
    }

    #[inline]
    pub fn is_plume(self) -> bool {
        (self.flags() & FLAG_PLUME) != 0
    }

    #[inline]
    pub fn hot_halo(self) -> bool {
        (self.flags() & FLAG_HOT_HALO) != 0
    }

    #[inline]
    pub fn is_metallic(self) -> bool {
        (self.flags() & FLAG_METALLIC) != 0
    }

    #[inline]
    pub fn is_melted(self) -> bool {
        (self.flags() & FLAG_MELTED) != 0
    }

    #[inline]
    pub fn radius_mult(self) -> f32 {
        0.75 + ((self.flags() >> 4) as f32) * 0.20
    }
}

#[derive(Clone, Debug)]
pub struct BakedFrame {
    pub time_us: f32,
    pub particles: Vec<BakedParticle>,
}

#[derive(Clone, Debug)]
pub struct BakedAnimation {
    pub name: String,
    pub is_3d: bool,
    pub dx: f32,
    pub fps: u16,
    pub vis_mode: VisMode,
    pub frames: Vec<BakedFrame>,
}

impl BakedAnimation {
    pub fn new(name: impl Into<String>, is_3d: bool, dx: f32, fps: u16, vis_mode: VisMode) -> Self {
        Self {
            name: name.into(),
            is_3d,
            dx,
            fps: fps.clamp(10, 120),
            vis_mode,
            frames: Vec::new(),
        }
    }

    pub fn push_from_world_2d(&mut self, world: &ContinuumWorld) {
        let n = world.len();
        let mut particles = Vec::with_capacity(n);
        for i in 0..n {
            let p = world.pos[i];
            if !p.is_finite() {
                continue;
            }
            let (col, hot_halo) = particle_color(world, i, self.vis_mode);
            let mat = world.mat[i];
            let props = mat.props();
            let det = world.det_state[i];
            let is_plume = det == 2;
            let melted = !is_plume && world.temp[i] >= props.melt_temp;
            let metallic = matches!(props.category, MaterialCategory::Metals);
            let r_mult = if is_plume {
                let det_pow = if mat == MaterialId::ImpactFuze {
                    0.35
                } else {
                    (props.detonation_energy / 0.056)
                        .clamp(0.25, 1.25)
                        .sqrt()
                        .clamp(0.45, 1.15)
                };
                let rho_rel = (world.rho[i] / world.rho0[i].max(1e-4)).clamp(0.05, 2.4);
                let exp_s = (1.0 / rho_rel).sqrt().clamp(1.0, 3.4);
                (1.15 * det_pow * exp_s).clamp(0.95, 3.6)
            } else {
                0.95
            };
            particles.push(BakedParticle::pack(
                Vec3::new(p.x, p.y, 0.0),
                col,
                is_plume,
                hot_halo || det == 1 || mat.is_gravity_material(),
                metallic,
                melted,
                r_mult,
            ));
        }
        self.frames.push(BakedFrame {
            time_us: world.time_us,
            particles,
        });
    }

    pub fn push_from_world_3d(&mut self, world: &ContinuumWorld3D) {
        let n = world.len();
        let mut particles = Vec::with_capacity(n);
        for i in 0..n {
            let p = world.pos[i];
            if !p.is_finite() {
                continue;
            }
            let (col, hot_halo) = particle_color_3d(world, i, self.vis_mode);
            let mat = world.mat[i];
            let props = mat.props();
            let det = world.det_state[i];
            let is_plume = det == 2;
            let melted = !is_plume && world.temp[i] >= props.melt_temp;
            let metallic = matches!(props.category, MaterialCategory::Metals);
            let r_mult = if is_plume {
                let det_pow = if mat == MaterialId::ImpactFuze {
                    0.35
                } else {
                    (props.detonation_energy / 0.056)
                        .clamp(0.25, 1.25)
                        .sqrt()
                        .clamp(0.45, 1.15)
                };
                let rho_rel = (world.rho[i] / world.rho0[i].max(1e-4)).clamp(0.05, 2.4);
                let exp_s = (1.0 / rho_rel).sqrt().clamp(1.0, 3.2);
                (1.20 * det_pow * exp_s).clamp(0.95, 3.4)
            } else {
                0.95
            };
            particles.push(BakedParticle::pack(
                p,
                col,
                is_plume,
                hot_halo || det == 1 || mat.is_gravity_material(),
                metallic,
                melted,
                r_mult,
            ));
        }
        self.frames.push(BakedFrame {
            time_us: world.time_us,
            particles,
        });
    }

    pub fn approx_mem_mb(&self) -> f32 {
        let total_pts: usize = self.frames.iter().map(|f| f.particles.len()).sum();
        (total_pts * std::mem::size_of::<BakedParticle>()) as f32 / (1024.0 * 1024.0)
    }

    pub fn bounds_center_radius(&self) -> (Vec3, f32) {
        let Some(first) = self.frames.first() else {
            return (Vec3::ZERO, 20.0);
        };
        if first.particles.is_empty() {
            return (Vec3::ZERO, 20.0);
        }
        let mut sum = Vec3::ZERO;
        let mut cnt = 0usize;
        for pt in &first.particles {
            if !pt.is_plume() {
                sum += Vec3::new(pt.x, pt.y, pt.z);
                cnt += 1;
            }
        }
        if cnt == 0 {
            for pt in &first.particles {
                sum += Vec3::new(pt.x, pt.y, pt.z);
                cnt += 1;
            }
        }
        let center = sum / cnt.max(1) as f32;
        let mut r2_sum = 0.0f32;
        for pt in &first.particles {
            if !pt.is_plume() {
                r2_sum += (Vec3::new(pt.x, pt.y, pt.z) - center).length_squared();
            }
        }
        let r_rms = (r2_sum / cnt.max(1) as f32).sqrt().max(7.0);
        (center, r_rms)
    }

    pub fn serialize_binary(&self) -> Vec<u8> {
        let name_bytes = self.name.as_bytes();
        let name_len = name_bytes.len().min(u16::MAX as usize);
        let total_pts: usize = self.frames.iter().map(|f| f.particles.len()).sum();
        let mut out = Vec::with_capacity(64 + name_len + self.frames.len() * 8 + total_pts * 16);

        out.extend_from_slice(RPLAY_MAGIC);
        out.push(u8::from(self.is_3d));
        out.push(vis_mode_to_u8(self.vis_mode));
        out.extend_from_slice(&self.fps.to_le_bytes());
        out.extend_from_slice(&self.dx.to_le_bytes());
        out.extend_from_slice(&(name_len as u16).to_le_bytes());
        out.extend_from_slice(&name_bytes[..name_len]);
        out.extend_from_slice(&(self.frames.len() as u32).to_le_bytes());

        for f in &self.frames {
            out.extend_from_slice(&f.time_us.to_le_bytes());
            out.extend_from_slice(&(f.particles.len() as u32).to_le_bytes());
            for p in &f.particles {
                out.extend_from_slice(&p.x.to_le_bytes());
                out.extend_from_slice(&p.y.to_le_bytes());
                out.extend_from_slice(&p.z.to_le_bytes());
                out.extend_from_slice(&p.rgb_flags.to_le_bytes());
            }
        }
        out
    }

    #[cfg(any(not(target_arch = "wasm32"), test))]
    pub fn deserialize_binary(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 26 || &bytes[..12] != RPLAY_MAGIC {
            return Err("Invalid .rplay header".to_string());
        }
        let mut off = 12usize;
        let is_3d = bytes[off] != 0;
        let vis_mode = u8_to_vis_mode(bytes[off + 1]);
        off += 2;
        let fps = u16::from_le_bytes([bytes[off], bytes[off + 1]]).clamp(10, 120);
        off += 2;
        let dx = f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
            .clamp(0.05, 10.0);
        off += 4;
        let name_len = u16::from_le_bytes([bytes[off], bytes[off + 1]]) as usize;
        off += 2;
        if off + name_len + 4 > bytes.len() {
            return Err("Truncated .rplay metadata".to_string());
        }
        let name = String::from_utf8_lossy(&bytes[off..off + name_len]).into_owned();
        off += name_len;
        let frame_count =
            u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
                as usize;
        off += 4;
        if frame_count > 4096 {
            return Err("Frame count exceeds .rplay safety limit".to_string());
        }
        let mut frames = Vec::with_capacity(frame_count);
        for _ in 0..frame_count {
            if off + 8 > bytes.len() {
                return Err("Truncated .rplay frame header".to_string());
            }
            let time_us =
                f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
            let n_pts = u32::from_le_bytes([
                bytes[off + 4],
                bytes[off + 5],
                bytes[off + 6],
                bytes[off + 7],
            ]) as usize;
            off += 8;
            let byte_len = n_pts
                .checked_mul(16)
                .ok_or_else(|| "Corrupt .rplay particle count".to_string())?;
            if n_pts > 500_000 || off + byte_len > bytes.len() {
                return Err("Truncated .rplay particle buffer".to_string());
            }
            let mut particles = Vec::with_capacity(n_pts);
            for _ in 0..n_pts {
                let x = f32::from_le_bytes([
                    bytes[off],
                    bytes[off + 1],
                    bytes[off + 2],
                    bytes[off + 3],
                ]);
                let y = f32::from_le_bytes([
                    bytes[off + 4],
                    bytes[off + 5],
                    bytes[off + 6],
                    bytes[off + 7],
                ]);
                let z = f32::from_le_bytes([
                    bytes[off + 8],
                    bytes[off + 9],
                    bytes[off + 10],
                    bytes[off + 11],
                ]);
                let rgb_flags = u32::from_le_bytes([
                    bytes[off + 12],
                    bytes[off + 13],
                    bytes[off + 14],
                    bytes[off + 15],
                ]);
                off += 16;
                particles.push(BakedParticle { x, y, z, rgb_flags });
            }
            frames.push(BakedFrame { time_us, particles });
        }

        Ok(Self {
            name,
            is_3d,
            dx,
            fps,
            vis_mode,
            frames,
        })
    }
}

fn vis_mode_to_u8(m: VisMode) -> u8 {
    match m {
        VisMode::MaterialThermal => 0,
        VisMode::ShockPressure => 1,
        VisMode::PlasticStrain => 2,
        VisMode::DamageAndPhase => 3,
        VisMode::VelocityField => 4,
        VisMode::TemperatureFlir => 5,
        VisMode::BondNetworkXray => 6,
        VisMode::PenetrationXray => 7,
    }
}

#[cfg(any(not(target_arch = "wasm32"), test))]
fn u8_to_vis_mode(v: u8) -> VisMode {
    match v {
        1 => VisMode::ShockPressure,
        2 => VisMode::PlasticStrain,
        3 => VisMode::DamageAndPhase,
        4 => VisMode::VelocityField,
        5 => VisMode::TemperatureFlir,
        6 => VisMode::BondNetworkXray,
        7 => VisMode::PenetrationXray,
        _ => VisMode::MaterialThermal,
    }
}

fn unix_stamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn safe_prefix(prefix: &str) -> String {
    let s: String = prefix
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .take(28)
        .collect();
    let trimmed = s.trim_matches('_');
    if trimmed.is_empty() {
        "rssim".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn save_baked_rplay(anim: &BakedAnimation) -> Result<PathBuf, String> {
    if anim.frames.is_empty() {
        return Err("No baked frames to save".to_string());
    }
    let tag = if anim.is_3d { "3d" } else { "2d" };
    let file_name = format!("{}_{}_{}.rplay", safe_prefix(&anim.name), tag, unix_stamp());
    let bytes = anim.serialize_binary();
    export_binary_asset("replays", &file_name, "application/octet-stream", &bytes)
}

pub fn list_saved_rplays() -> Vec<(String, PathBuf)> {
    list_binary_files("replays", ".rplay")
}

#[cfg(not(target_arch = "wasm32"))]
pub fn load_baked_rplay(path: &std::path::Path) -> Result<BakedAnimation, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Read failed: {e}"))?;
    BakedAnimation::deserialize_binary(&bytes)
}

// ============================================================================
// ZERO-LAG PARALLEL BAKED PLAYBACK RENDERER (2D & 3D MOVABLE AREA)
// ============================================================================

#[derive(Clone, Copy)]
struct BakedDrawItem {
    sx: f32,
    sy: f32,
    z_cam: f32,
    r_px: f32,
    r_world: f32,
    col: [u8; 3],
    spec: u8,
    emissive: u8,
    cut_edge: u8,
    is_plume: bool,
    hot_halo: bool,
    seed: u32,
}

#[derive(Clone, Copy)]
struct BakedStaged {
    y0: usize,
    y1: usize,
    item: BakedDrawItem,
}

pub struct BakedCanvas {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<Color32>,
    depth_buf: Vec<f32>,
    staged: Vec<BakedStaged>,
    solid_items: Vec<BakedDrawItem>,
    plume_items: Vec<BakedDrawItem>,
    solid_bands: Vec<Vec<u32>>,
    plume_bands: Vec<Vec<u32>>,
}

impl BakedCanvas {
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

    fn prepare_buffers(&mut self, width: usize, height: usize) -> usize {
        let width = width.max(64);
        let height = height.max(64);
        let total = width * height;
        if self.width != width || self.height != height || self.pixels.len() != total {
            self.width = width;
            self.height = height;
            self.pixels.resize(total, Color32::from_rgb(9, 12, 18));
            self.depth_buf.resize(total, f32::INFINITY);
        }
        let num_bands = height.div_ceil(BAND_H);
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
        self.staged.clear();
        self.solid_items.clear();
        self.plume_items.clear();
        num_bands
    }

    pub fn render_2d(
        &mut self,
        frame: &BakedFrame,
        dx: f32,
        cam: &Camera2D,
        width: usize,
        height: usize,
        show_starfield: bool,
    ) {
        let width = width.max(64);
        let height = height.max(64);
        let num_bands = self.prepare_buffers(width, height);
        let wf = width as f32;
        let hf = height as f32;

        // Background + metric grid lines
        let grid_step_cm = if cam.zoom < 3.0 {
            20.0
        } else if cam.zoom < 10.0 {
            10.0
        } else {
            5.0
        };
        self.pixels
            .par_chunks_mut(width * BAND_H)
            .enumerate()
            .for_each(|(b_idx, pix_band)| {
                let y_start = b_idx * BAND_H;
                let rows = pix_band.len() / width;
                for r in 0..rows {
                    let py = y_start + r;
                    let wy = cam.center.y - (py as f32 - 0.5 * hf) / cam.zoom;
                    let on_h = (wy / grid_step_cm).fract().abs() < (1.0 / (grid_step_cm * cam.zoom));
                    let bg = if on_h {
                        Color32::from_rgb(17, 22, 33)
                    } else {
                        Color32::from_rgb(10, 13, 19)
                    };
                    pix_band[r * width..(r + 1) * width].fill(bg);
                }
            });

        // Vertical grid lines
        let x_min = cam.center.x - 0.5 * wf / cam.zoom;
        let x_max = cam.center.x + 0.5 * wf / cam.zoom;
        let gx0 = (x_min / grid_step_cm).floor() as i32;
        let gx1 = (x_max / grid_step_cm).ceil() as i32;
        for gx in gx0..=gx1 {
            let wx = gx as f32 * grid_step_cm;
            let sx = (0.5 * wf + (wx - cam.center.x) * cam.zoom).round() as isize;
            if sx >= 0 && sx < width as isize {
                let col = if gx == 0 {
                    Color32::from_rgb(26, 36, 54)
                } else {
                    Color32::from_rgb(17, 22, 33)
                };
                for y in 0..height {
                    self.pixels[y * width + sx as usize] = col;
                }
            }
        }

        if show_starfield {
            let mut rng = 0x517C_C1B7_2722_0A95u64;
            let mut next_u = || -> f32 {
                rng = rng
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((rng >> 40) as f32) / ((1u64 << 24) as f32)
            };
            for _ in 0..220 {
                let depth = 0.06 + next_u() * 0.16;
                let sx = (next_u() * wf - cam.center.x * cam.zoom * depth).rem_euclid(wf) as usize;
                let sy = (next_u() * hf + cam.center.y * cam.zoom * depth).rem_euclid(hf) as usize;
                let lum = (75.0 + next_u() * 145.0) as u8;
                if sx < width && sy < height {
                    self.pixels[sy * width + sx] = Color32::from_rgb(lum, lum, (lum as u16 + 18).min(255) as u8);
                }
            }
        }

        let w_max_f = (width - 1) as f32;
        let h_max_f = (height - 1) as f32;
        let base_px = 0.72 * dx * cam.zoom;
        let pts = &frame.particles;

        self.staged = pts
            .par_iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let sp = cam.world_to_screen(Vec2::new(p.x, p.y), wf, hf);
                if !sp.x.is_finite() || !sp.y.is_finite() {
                    return None;
                }
                let is_plume = p.is_plume();
                let r_px = (base_px * p.radius_mult()).clamp(0.85, if is_plume { 56.0 } else { 42.0 });
                if sp.x + r_px < 0.0 || sp.x - r_px > w_max_f || sp.y + r_px < 0.0 || sp.y - r_px > h_max_f {
                    return None;
                }
                let y0 = (sp.y - r_px).floor().clamp(0.0, h_max_f) as usize;
                let y1 = (sp.y + r_px).ceil().clamp(0.0, h_max_f) as usize;
                if y0 > y1 {
                    return None;
                }
                let seed = (i as u32).wrapping_mul(0x9E37_79B9) ^ 0xA5A5_1234;
                Some(BakedStaged {
                    y0,
                    y1,
                    item: BakedDrawItem {
                        sx: sp.x,
                        sy: sp.y,
                        z_cam: 0.0,
                        r_px,
                        r_world: dx,
                        col: p.rgb(),
                        spec: if p.is_metallic() { 140 } else { 40 },
                        emissive: if p.hot_halo() { 220 } else { 0 },
                        cut_edge: 0,
                        is_plume,
                        hot_halo: p.hot_halo(),
                        seed,
                    },
                })
            })
            .collect();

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

        let solid_items = &self.solid_items;
        let plume_items = &self.plume_items;
        let solid_bands = &self.solid_bands[..num_bands];
        let plume_bands = &self.plume_bands[..num_bands];
        let fbm_lut = plume_fbm_lut();

        self.pixels
            .par_chunks_mut(width * BAND_H)
            .enumerate()
            .for_each(|(b_idx, pix_band)| {
                let band_y0 = b_idx * BAND_H;
                let band_rows = pix_band.len() / width;
                let band_y1 = band_y0 + band_rows - 1;

                for &idx in &solid_bands[b_idx] {
                    let it = solid_items[idx as usize];
                    let r = it.r_px;
                    let inv_r = 1.0 / r.max(0.5);
                    let x0 = (it.sx - r).floor().max(0.0) as usize;
                    let x1 = (it.sx + r).ceil().min((width - 1) as f32) as usize;
                    let y0 = ((it.sy - r).floor().max(band_y0 as f32) as usize).max(band_y0);
                    let y1 = ((it.sy + r).ceil().min(band_y1 as f32) as usize).min(band_y1);
                    let col = Color32::from_rgb(it.col[0], it.col[1], it.col[2]);

                    for py in y0..=y1 {
                        let dy = ((py as f32 + 0.5) - it.sy) * inv_r;
                        let dy2 = dy * dy;
                        if dy2 > 1.0 {
                            continue;
                        }
                        let row_off = (py - band_y0) * width;
                        for px in x0..=x1 {
                            let dx_n = ((px as f32 + 0.5) - it.sx) * inv_r;
                            let r2 = dx_n * dx_n + dy2;
                            if r2 <= 1.0 {
                                // Subtle bevel highlight for crisp 2D particle readability
                                let bevel = (1.06 - 0.16 * (dx_n + dy)).clamp(0.84, 1.14);
                                pix_band[row_off + px] = Color32::from_rgb(
                                    (col.r() as f32 * bevel).min(255.0) as u8,
                                    (col.g() as f32 * bevel).min(255.0) as u8,
                                    (col.b() as f32 * bevel).min(255.0) as u8,
                                );
                            }
                        }
                    }
                }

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
                            let tx = ((ox + nx * 42.0).rem_euclid(256.0)) as usize & 255;
                            let ty = ((oy + ny * 42.0).rem_euclid(256.0)) as usize & 255;
                            let billow = fbm_lut[ty * 256 + tx][1] as f32 * (1.0 / 255.0);
                            let fall = (1.0 - r2).powf(1.55) * (0.55 + 0.45 * billow);
                            let dst = pix_band[row_off + px];
                            if it.hot_halo {
                                let add_a = (fall * 0.62).clamp(0.0, 0.85);
                                pix_band[row_off + px] = Color32::from_rgb(
                                    (dst.r() as f32 + br * add_a).min(255.0) as u8,
                                    (dst.g() as f32 + bg * add_a).min(255.0) as u8,
                                    (dst.b() as f32 + bb * add_a).min(255.0) as u8,
                                );
                            } else {
                                let alpha = (fall * 0.42).clamp(0.0, 0.58);
                                let inv_a = 1.0 - alpha;
                                pix_band[row_off + px] = Color32::from_rgb(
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

    pub fn render_3d(
        &mut self,
        frame: &BakedFrame,
        dx: f32,
        cam: &Camera3D,
        width: usize,
        height: usize,
        opts: Render3DOpts,
    ) {
        let width = width.max(64);
        let height = height.max(64);
        let num_bands = self.prepare_buffers(width, height);
        let wf = width as f32;
        let hf = height as f32;
        let (eye, right, up, forward) = cam.basis();
        let focal = cam.focal_px(hf);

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
            self.draw_grid_3d(cam, width, height, opts.cutaway_enabled, opts.cutaway_z);
        }

        let base_r_world = 0.68 * dx;
        let w_max_f = (width - 1) as f32;
        let h_max_f = (height - 1) as f32;
        let cut_on = opts.cutaway_enabled;
        let cut_z = opts.cutaway_z;

        self.staged = frame
            .particles
            .par_iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let is_plume = p.is_plume();
                if cut_on && !is_plume && p.z > cut_z {
                    return None;
                }
                let rel = Vec3::new(p.x, p.y, p.z) - eye;
                let z_cam = rel.dot(forward);
                if z_cam <= 1.0 {
                    return None;
                }
                let scale = focal / z_cam;
                let sx = 0.5 * wf + rel.dot(right) * scale;
                let sy = 0.5 * hf - rel.dot(up) * scale;
                let r_world = base_r_world * p.radius_mult();
                let r_px = (r_world * scale).clamp(0.85, if is_plume { 52.0 } else { 36.0 });
                if sx + r_px < 0.0 || sx - r_px > w_max_f || sy + r_px < 0.0 || sy - r_px > h_max_f {
                    return None;
                }
                let y0 = (sy - r_px).floor().clamp(0.0, h_max_f) as usize;
                let y1 = (sy + r_px).ceil().clamp(0.0, h_max_f) as usize;
                if y0 > y1 {
                    return None;
                }
                let spec = if is_plume {
                    0
                } else if p.is_melted() {
                    220
                } else if p.is_metallic() {
                    165
                } else {
                    55
                };
                let emissive = if p.hot_halo() { 215 } else { 0 };
                let cut_edge = if !is_plume && cut_on && (cut_z - p.z) < 1.15 * dx {
                    190
                } else {
                    0
                };
                let seed = (i as u32).wrapping_mul(0x9E37_79B9) ^ 0x55AA_3311;
                Some(BakedStaged {
                    y0,
                    y1,
                    item: BakedDrawItem {
                        sx,
                        sy,
                        z_cam,
                        r_px,
                        r_world,
                        col: p.rgb(),
                        spec,
                        emissive,
                        cut_edge,
                        is_plume,
                        hot_halo: p.hot_halo(),
                        seed,
                    },
                })
            })
            .collect();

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

        let solid_items = &self.solid_items;
        let plume_items = &self.plume_items;
        let solid_bands = &self.solid_bands[..num_bands];
        let plume_bands = &self.plume_bands[..num_bands];
        let fbm_lut = plume_fbm_lut();
        let cam_dist = cam.distance.max(10.0);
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
                            if it.hot_halo {
                                let add_a = (fall * 0.62).clamp(0.0, 0.85);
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
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((rng >> 40) as f32) / ((1u64 << 24) as f32)
        };
        for _ in 0..360 {
            let z = next_u() * 2.0 - 1.0;
            let phi = next_u() * std::f32::consts::TAU;
            let r_xy = (1.0 - z * z).max(0.0).sqrt();
            let dir = Vec3::new(r_xy * phi.cos(), z, r_xy * phi.sin());
            let dz = dir.dot(forward);
            if dz <= 0.15 {
                continue;
            }
            let sx = (0.5 * wf + (dir.dot(right) / dz) * focal).round() as isize;
            let sy = (0.5 * hf - (dir.dot(up) / dz) * focal).round() as isize;
            if sx < 1 || sy < 1 || sx >= width as isize - 1 || sy >= height as isize - 1 {
                continue;
            }
            let lum = (85.0 + next_u() * 145.0) as u8;
            self.pixels[sy as usize * width + sx as usize] = Color32::from_rgb(lum, lum, lum);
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

    fn draw_grid_3d(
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
            let col = if k == 0 {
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

// ============================================================================
// MP4 VIDEO EXPORT VIA FFMPEG (H.264 YUV420P WITH MPEG4 FALLBACK)
// ============================================================================

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
pub fn export_baked_mp4(
    anim: &BakedAnimation,
    cam2d: &Camera2D,
    cam3d: &Camera3D,
    opts3d: Render3DOpts,
    show_starfield: bool,
    width: usize,
    height: usize,
    fps: u16,
) -> Result<PathBuf, String> {
    if anim.frames.is_empty() {
        return Err("No baked frames available for MP4 export".to_string());
    }
    let width = (width & !1).max(64);
    let height = (height & !1).max(64);
    let fps = fps.clamp(10, 120);
    let tag = if anim.is_3d { "3d" } else { "2d" };
    let file_name = format!("{}_{}_{}.mp4", safe_prefix(&anim.name), tag, unix_stamp());
    let out_path = crate::platform::storage_dir("captures").join(file_name);

    let mut scratch = BakedCanvas::new();
    let mut rgb_buf = vec![0u8; width * height * 3];

    let try_encode = |codec_args: &[&str],
                      scratch: &mut BakedCanvas,
                      rgb_buf: &mut [u8]|
     -> Result<(), String> {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgb24",
            "-video_size",
            &format!("{width}x{height}"),
            "-framerate",
            &fps.to_string(),
            "-i",
            "pipe:0",
        ]);
        cmd.args(codec_args);
        cmd.args(["-movflags", "+faststart"]);
        cmd.arg(&out_path);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "ffmpeg not found in PATH — install ffmpeg for MP4 export (or use Movable .html / .rplay / GIF)".to_string()
            } else {
                format!("Failed to launch ffmpeg: {e}")
            }
        })?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Failed to open ffmpeg stdin".to_string())?;

        for frame in &anim.frames {
            if anim.is_3d {
                scratch.render_3d(frame, anim.dx, cam3d, width, height, opts3d);
            } else {
                scratch.render_2d(frame, anim.dx, cam2d, width, height, show_starfield);
            }
            for (k, px) in scratch.pixels.iter().enumerate() {
                let o = k * 3;
                rgb_buf[o] = px.r();
                rgb_buf[o + 1] = px.g();
                rgb_buf[o + 2] = px.b();
            }
            if let Err(e) = stdin.write_all(rgb_buf) {
                drop(stdin);
                let out = child.wait_with_output().ok();
                let err_txt = out
                    .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string())
                    .unwrap_or_default();
                return Err(format!("ffmpeg pipe error: {e} ({err_txt})"));
            }
        }
        drop(stdin);
        let output = child
            .wait_with_output()
            .map_err(|e| format!("ffmpeg wait failed: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            let err_txt = String::from_utf8_lossy(&output.stderr).trim().to_string();
            Err(format!("ffmpeg exited with {}: {err_txt}", output.status))
        }
    };

    // Primary: universal H.264 yuv420p; fallback: built-in MPEG-4 if libx264 unavailable
    let h264_args = [
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-preset", "medium", "-crf", "18",
    ];
    match try_encode(&h264_args, &mut scratch, &mut rgb_buf) {
        Ok(()) => Ok(out_path),
        Err(e) if e.contains("not found in PATH") => Err(e),
        Err(_) => {
            let mpeg4_args = ["-c:v", "mpeg4", "-pix_fmt", "yuv420p", "-q:v", "3"];
            try_encode(&mpeg4_args, &mut scratch, &mut rgb_buf)?;
            Ok(out_path)
        }
    }
}

#[cfg(target_arch = "wasm32")]
#[allow(clippy::too_many_arguments)]
pub fn export_baked_mp4(
    _anim: &BakedAnimation,
    _cam2d: &Camera2D,
    _cam3d: &Camera3D,
    _opts3d: Render3DOpts,
    _show_starfield: bool,
    _width: usize,
    _height: usize,
    _fps: u16,
) -> Result<PathBuf, String> {
    Err("MP4 encoding requires desktop ffmpeg; use Movable .html, .rplay, or GIF on web".to_string())
}

// ============================================================================
// STANDALONE SELF-CONTAINED MOVABLE AREA HTML5 VIEWER EXPORT (ZERO PHYSICS!)
// ============================================================================

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Build a standalone single-file HTML5 Canvas viewer with quantized baked frames embedded.
/// Opens offline in any browser with smooth Pan/Zoom (2D) or 360° Orbit/Pan/Zoom/Cutaway (3D) and zero physics lag.
pub fn encode_movable_html(anim: &BakedAnimation) -> Result<String, String> {
    if anim.frames.is_empty() {
        return Err("No baked frames available to export".to_string());
    }
    let mut min_p = Vec3::splat(f32::INFINITY);
    let mut max_p = Vec3::splat(f32::NEG_INFINITY);
    let mut max_frame_pts = 0usize;
    for f in &anim.frames {
        max_frame_pts = max_frame_pts.max(f.particles.len());
        for p in &f.particles {
            let v = Vec3::new(p.x, p.y, p.z);
            if v.is_finite() {
                min_p = min_p.min(v);
                max_p = max_p.max(v);
            }
        }
    }
    if !min_p.is_finite() {
        min_p = Vec3::splat(-20.0);
        max_p = Vec3::splat(20.0);
    }
    let center = 0.5 * (min_p + max_p);
    let half_ext = (0.5 * (max_p - min_p)).max(Vec3::splat(1.0));
    let scale = (half_ext.x.max(half_ext.y).max(half_ext.z) * 1.05).max(1.0);
    // Keep browser viewer snappy: stride only if >16,000 particles/frame
    let stride = (max_frame_pts / 16_000).max(1);

    // Compact binary stream: [u32 n_frames, f32 cx, cy, cz, scale, dx, u16 fps, u8 is_3d, u8 pad]
    // Per frame: [f32 time_us, u32 n_pts, then n_pts * (i16 qx, i16 qy, i16 qz, u32 rgb_flags) = 10B]
    let est_pts: usize = anim
        .frames
        .iter()
        .map(|f| f.particles.len().div_ceil(stride))
        .sum();
    let mut bin = Vec::with_capacity(32 + anim.frames.len() * 8 + est_pts * 10);
    bin.extend_from_slice(&(anim.frames.len() as u32).to_le_bytes());
    bin.extend_from_slice(&center.x.to_le_bytes());
    bin.extend_from_slice(&center.y.to_le_bytes());
    bin.extend_from_slice(&center.z.to_le_bytes());
    bin.extend_from_slice(&scale.to_le_bytes());
    bin.extend_from_slice(&(anim.dx * (stride as f32).sqrt().min(2.0)).to_le_bytes());
    bin.extend_from_slice(&anim.fps.to_le_bytes());
    bin.push(u8::from(anim.is_3d));
    bin.push(0);

    let inv_s = 32760.0 / scale;
    for f in &anim.frames {
        let count = f.particles.len().div_ceil(stride);
        bin.extend_from_slice(&f.time_us.to_le_bytes());
        bin.extend_from_slice(&(count as u32).to_le_bytes());
        for p in f.particles.iter().step_by(stride) {
            let qx = ((p.x - center.x) * inv_s).clamp(-32767.0, 32767.0) as i16;
            let qy = ((p.y - center.y) * inv_s).clamp(-32767.0, 32767.0) as i16;
            let qz = ((p.z - center.z) * inv_s).clamp(-32767.0, 32767.0) as i16;
            bin.extend_from_slice(&qx.to_le_bytes());
            bin.extend_from_slice(&qy.to_le_bytes());
            bin.extend_from_slice(&qz.to_le_bytes());
            bin.extend_from_slice(&p.rgb_flags.to_le_bytes());
        }
    }

    let b64 = base64_encode(&bin);
    let title = anim
        .name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");

    Ok(format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width,initial-scale=1"/>
<title>{title} — rssim Pre-Rendered Movable Area</title>
<style>
*{{box-sizing:border-box}}html,body{{margin:0;width:100%;height:100%;overflow:hidden;background:#090c12;color:#e8f0fa;font:12px/1.4 ui-monospace,SFMono-Regular,Menlo,monospace}}
canvas{{display:block;width:100vw;height:100vh;cursor:grab}}canvas:active{{cursor:grabbing}}
#hud{{position:fixed;top:10px;left:50%;transform:translateX(-50%);display:flex;gap:8px;align-items:center;padding:6px 12px;border-radius:10px;background:rgba(12,17,27,.88);border:1px solid #344460;backdrop-filter:blur(8px);flex-wrap:wrap;max-width:96vw}}
#bar{{position:fixed;bottom:10px;left:50%;transform:translateX(-50%);display:flex;gap:8px;align-items:center;padding:7px 12px;border-radius:10px;background:rgba(12,17,27,.88);border:1px solid #344460;width:min(94vw,860px)}}
button{{background:#18202f;color:#e8f0fa;border:1px solid #344460;border-radius:6px;padding:4px 9px;cursor:pointer;font:inherit}}
button:hover{{border-color:#38bdf8}}button.on{{background:#163c5a;border-color:#38bdf8;color:#fff}}
input[type=range]{{accent-color:#38bdf8}}#scrub{{flex:1}}
.tag{{color:#38bdf8;font-weight:700}}.dim{{color:#94a3b8}}
</style>
</head>
<body>
<canvas id="cv"></canvas>
<div id="hud">
  <span class="tag">RSSIM PRE-RENDERED · ZERO PHYSICS</span>
  <span id="meta" class="dim"></span>
  <button id="btnReset">Reset View</button>
  <label id="cutWrap" style="display:none"><input id="cutOn" type="checkbox"/> Cutaway Z:<input id="cutZ" type="range" min="-1" max="1" step="0.01" value="0" style="width:90px"/></label>
  <span class="dim" id="hint"></span>
</div>
<div id="bar">
  <button id="btnPlay" class="on">Pause</button>
  <button id="btnLoop" class="on">Loop</button>
  <input id="scrub" type="range" min="0" max="0" value="0"/>
  <span id="timeLbl" style="min-width:130px;text-align:right"></span>
  <select id="spd" style="background:#18202f;color:#e8f0fa;border:1px solid #344460;border-radius:6px;padding:3px">
    <option value="0.25">0.25x</option><option value="0.5">0.5x</option><option value="1" selected>1x</option><option value="2">2x</option>
  </select>
</div>
<script>
const B64="{b64}";
const raw=Uint8Array.from(atob(B64),c=>c.charCodeAt(0));
const dv=new DataView(raw.buffer);
let o=0;
const nFrames=dv.getUint32(o,true);o+=4;
const cx0=dv.getFloat32(o,true),cy0=dv.getFloat32(o+4,true),cz0=dv.getFloat32(o+8,true);o+=12;
const scale=dv.getFloat32(o,true),dx=dv.getFloat32(o+4,true);o+=8;
const fps=dv.getUint16(o,true),is3D=dv.getUint8(o+2)!==0;o+=4;
const frames=[];
for(let f=0;f<nFrames;f++){{
  const t=dv.getFloat32(o,true),n=dv.getUint32(o+4,true);o+=8;
  const x=new Float32Array(n),y=new Float32Array(n),z=new Float32Array(n);
  const r=new Uint8Array(n),g=new Uint8Array(n),b=new Uint8Array(n),fl=new Uint8Array(n);
  const s=scale/32760;
  for(let i=0;i<n;i++){{
    x[i]=cx0+dv.getInt16(o,true)*s;y[i]=cy0+dv.getInt16(o+2,true)*s;z[i]=cz0+dv.getInt16(o+4,true)*s;
    r[i]=raw[o+6];g[i]=raw[o+7];b[i]=raw[o+8];fl[i]=raw[o+9];o+=10;
  }}
  frames.push({{t,n,x,y,z,r,g,b,fl}});
}}
const cv=document.getElementById('cv'),ctx=cv.getContext('2d');
const scrub=document.getElementById('scrub'),timeLbl=document.getElementById('timeLbl');
const btnPlay=document.getElementById('btnPlay'),btnLoop=document.getElementById('btnLoop'),spdEl=document.getElementById('spd');
const cutOn=document.getElementById('cutOn'),cutZ=document.getElementById('cutZ');
scrub.max=Math.max(0,nFrames-1);
document.getElementById('meta').textContent=`${{is3D?'3D':'2D'}} | ${{nFrames}}f @ ${{fps}} FPS`;
document.getElementById('hint').textContent=is3D?'Drag:Orbit · Shift/Right:Pan · Scroll:Zoom':'Drag:Pan · Scroll:Zoom';
if(is3D){{document.getElementById('cutWrap').style.display='inline-flex';cutZ.min=(-scale).toFixed(1);cutZ.max=scale.toFixed(1);cutZ.step=(scale/100).toFixed(2);cutZ.value=cz0.toFixed(1);}}

let cam={{tx:cx0,ty:cy0,tz:cz0,zoom:12,yaw:0.55,pitch:0.32,dist:scale*2.8}};
function resetCam(){{cam={{tx:cx0,ty:cy0,tz:cz0,zoom:Math.min(innerWidth,innerHeight)/(scale*2.4),yaw:0.55,pitch:0.32,dist:scale*2.8}};}}
resetCam();
function resize(){{cv.width=innerWidth*devicePixelRatio;cv.height=innerHeight*devicePixelRatio;ctx.setTransform(devicePixelRatio,0,0,devicePixelRatio,0,0);}}
addEventListener('resize',resize);resize();

let playing=true,loop=true,frameF=0,lastMs=performance.now(),drag=null;
btnPlay.onclick=()=>{{playing=!playing;btnPlay.textContent=playing?'Pause':'Play';btnPlay.classList.toggle('on',playing);}};
btnLoop.onclick=()=>{{loop=!loop;btnLoop.classList.toggle('on',loop);}};
document.getElementById('btnReset').onclick=resetCam;
scrub.oninput=()=>{{frameF=+scrub.value;playing=false;btnPlay.textContent='Play';btnPlay.classList.remove('on');}};
addEventListener('keydown',e=>{{if(e.code==='Space'){{e.preventDefault();btnPlay.click();}}}});

cv.oncontextmenu=e=>e.preventDefault();
cv.onpointerdown=e=>{{cv.setPointerCapture(e.pointerId);drag={{x:e.clientX,y:e.clientY,pan:!is3D||e.shiftKey||e.button!==0}};}};
cv.onpointerup=()=>drag=null;
cv.onpointermove=e=>{{
  if(!drag)return;const dxp=e.clientX-drag.x,dyp=e.clientY-drag.y;drag.x=e.clientX;drag.y=e.clientY;
  if(!is3D){{cam.tx-=dxp/cam.zoom;cam.ty+=dyp/cam.zoom;}}
  else if(drag.pan){{const sy=Math.sin(cam.yaw),cy=Math.cos(cam.yaw),sp=Math.sin(cam.pitch),cp=Math.cos(cam.pitch);
    const rx=cy,rz=-sy,ux=-sy*sp,uy=cp,uz=-cy*sp,sc=cam.dist/(innerHeight*0.9);
    cam.tx-=(rx*dxp-ux*dyp)*sc;cam.ty-=(-uy*dyp)*sc;cam.tz-=(rz*dxp-uz*dyp)*sc;}}
  else{{cam.yaw-=dxp*0.008;cam.pitch=Math.max(-1.48,Math.min(1.48,cam.pitch+dyp*0.007));}}
}};
cv.onwheel=e=>{{e.preventDefault();const f=Math.exp(-e.deltaY*0.0014);if(is3D)cam.dist=Math.max(5,Math.min(scale*12,cam.dist/f));else cam.zoom=Math.max(0.3,Math.min(160,cam.zoom*f));}};

let orderBuf=new Int32Array(0),zBuf=new Float32Array(0),sxBuf=new Float32Array(0),syBuf=new Float32Array(0),rBuf=new Float32Array(0);
function draw(now){{
  const dt=Math.min(0.05,(now-lastMs)/1000);lastMs=now;
  if(playing&&nFrames>1){{
    frameF+=dt*fps*(+spdEl.value);
    if(frameF>=nFrames)frameF=loop?(frameF%nFrames):(playing=false,btnPlay.textContent='Play',nFrames-1);
    scrub.value=Math.floor(frameF);
  }}
  const fi=Math.max(0,Math.min(nFrames-1,Math.floor(frameF))),fr=frames[fi];
  timeLbl.textContent=`F ${{fi+1}}/${{nFrames}} · ${{fr.t.toFixed(1)}} µs`;
  const W=innerWidth,H=innerHeight;
  ctx.fillStyle='#090c12';ctx.fillRect(0,0,W,H);
  const n=fr.n;
  if(!is3D){{
    const baseR=0.72*dx*cam.zoom;
    for(let pass=0;pass<2;pass++){{
      ctx.globalCompositeOperation=pass?'lighter':'source-over';
      for(let i=0;i<n;i++){{
        const pl=(fr.fl[i]&1)!==0;if((pass===1)!==pl)continue;
        const sx=W*0.5+(fr.x[i]-cam.tx)*cam.zoom,sy=H*0.5-(fr.y[i]-cam.ty)*cam.zoom;
        const rp=Math.max(0.9,baseR*(0.75+(fr.fl[i]>>4)*0.2));
        if(sx+rp<0||sx-rp>W||sy+rp<0||sy-rp>H)continue;
        ctx.fillStyle=pl?`rgba(${{fr.r[i]}},${{fr.g[i]}},${{fr.b[i]}},${{(fr.fl[i]&2)?0.42:0.28}})`:`rgb(${{fr.r[i]}},${{fr.g[i]}},${{fr.b[i]}})`;
        ctx.beginPath();ctx.arc(sx,sy,rp,0,6.2832);ctx.fill();
      }}
    }}
    ctx.globalCompositeOperation='source-over';
  }}else{{
    if(orderBuf.length<n){{orderBuf=new Int32Array(n);zBuf=new Float32Array(n);sxBuf=new Float32Array(n);syBuf=new Float32Array(n);rBuf=new Float32Array(n);}}
    const sy=Math.sin(cam.yaw),cy=Math.cos(cam.yaw),sp=Math.sin(cam.pitch),cp=Math.cos(cam.pitch);
    const ex=cam.tx+sy*cp*cam.dist,ey=cam.ty+sp*cam.dist,ez=cam.tz+cy*cp*cam.dist;
    const fx=-sy*cp,fy=-sp,fz=-cy*cp,rx=cy,ry=0,rz=-sy,ux=-sy*sp,uy=cp,uz=-cy*sp;
    const focal=0.5*H/Math.tan(0.3665),cut=cutOn.checked,cz=+cutZ.value;
    let m=0;
    for(let i=0;i<n;i++){{
      const pl=(fr.fl[i]&1)!==0;if(cut&&!pl&&fr.z[i]>cz)continue;
      const dxw=fr.x[i]-ex,dyw=fr.y[i]-ey,dzw=fr.z[i]-ez;
      const zc=dxw*fx+dyw*fy+dzw*fz;if(zc<=1)continue;
      const sc=focal/zc,px=0.5*W+(dxw*rx+dyw*ry+dzw*rz)*sc,py=0.5*H-(dxw*ux+dyw*uy+dzw*uz)*sc;
      const rp=Math.max(1,0.68*dx*(0.75+(fr.fl[i]>>4)*0.2)*sc);
      if(px+rp<0||px-rp>W||py+rp<0||py-rp>H)continue;
      zBuf[i]=zc;sxBuf[i]=px;syBuf[i]=py;rBuf[i]=rp;orderBuf[m++]=i;
    }}
    const vis=orderBuf.subarray(0,m);vis.sort((a,b)=>zBuf[b]-zBuf[a]);
    for(let k=0;k<m;k++){{
      const i=vis[k],pl=(fr.fl[i]&1)!==0,hot=(fr.fl[i]&2)!==0;
      const shade=Math.max(0.55,Math.min(1.12,1.15-0.22*(zBuf[i]/cam.dist)));
      ctx.globalCompositeOperation=(pl&&hot)?'lighter':'source-over';
      ctx.fillStyle=pl?`rgba(${{fr.r[i]}},${{fr.g[i]}},${{fr.b[i]}},${{hot?0.40:0.26}})`:`rgb(${{(fr.r[i]*shade)|0}},${{(fr.g[i]*shade)|0}},${{(fr.b[i]*shade)|0}})`;
      ctx.beginPath();ctx.arc(sxBuf[i],syBuf[i],rBuf[i],0,6.2832);ctx.fill();
    }}
    ctx.globalCompositeOperation='source-over';
  }}
  requestAnimationFrame(draw);
}}
requestAnimationFrame(draw);
</script>
</body>
</html>
"#
    ))
}

pub fn export_movable_html(anim: &BakedAnimation) -> Result<PathBuf, String> {
    let html = encode_movable_html(anim)?;
    let tag = if anim.is_3d { "3d" } else { "2d" };
    let file_name = format!(
        "{}_{}_movable_{}.html",
        safe_prefix(&anim.name),
        tag,
        unix_stamp()
    );
    export_binary_asset("captures", &file_name, "text/html", html.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics3d::build_world_3d_from_scene;
    use crate::scenarios::{preset_to_scene, ScenarioPreset};

    #[test]
    fn test_rplay_roundtrip_and_corruption_guard() {
        let scene = preset_to_scene(ScenarioPreset::LowSpeedPlasticRicochet);
        let mut w = scene.build_world(0.46);
        let mut anim = BakedAnimation::new("TestClip", false, w.dx, 30, VisMode::MaterialThermal);
        anim.push_from_world_2d(&w);
        let dt = w.compute_cfl_dt();
        w.step(dt);
        anim.push_from_world_2d(&w);

        let bytes = anim.serialize_binary();
        let decoded = BakedAnimation::deserialize_binary(&bytes).expect("valid rplay");
        assert_eq!(decoded.name, "TestClip");
        assert!(!decoded.is_3d);
        assert_eq!(decoded.fps, 30);
        assert_eq!(decoded.frames.len(), 2);
        assert_eq!(decoded.frames[0].particles.len(), anim.frames[0].particles.len());

        assert!(BakedAnimation::deserialize_binary(b"BAD_HEADER").is_err());
        assert!(BakedAnimation::deserialize_binary(&bytes[..bytes.len() - 10]).is_err());
    }

    #[test]
    fn test_baked_canvas_2d_and_3d_and_movable_html() {
        let scene = preset_to_scene(ScenarioPreset::PlanetaryImpact);
        let w3 = build_world_3d_from_scene(&scene, 1.5);
        let mut anim3 = BakedAnimation::new("Planet3D", true, w3.dx, 30, VisMode::MaterialThermal);
        anim3.push_from_world_3d(&w3);

        let mut cam3 = Camera3D::default();
        cam3.fit_world(&w3);
        let mut bc = BakedCanvas::new();
        bc.render_3d(
            &anim3.frames[0],
            anim3.dx,
            &cam3,
            320,
            200,
            Render3DOpts {
                vis_mode: VisMode::MaterialThermal,
                show_starfield: true,
                show_grid: true,
                cutaway_enabled: true,
                cutaway_z: 0.0,
            },
        );
        let lit = bc
            .pixels
            .iter()
            .filter(|c| c.r() > 50 || c.g() > 50 || c.b() > 50)
            .count();
        assert!(lit > 200, "3D baked renderer should produce shaded pixels (got {lit})");

        let html = encode_movable_html(&anim3).expect("movable html");
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("RSSIM PRE-RENDERED"));
        assert!(html.contains("const B64=\""));

        // Also test 2D baked render
        let w2 = scene.build_world(0.46);
        let mut anim2 = BakedAnimation::new("Planet2D", false, w2.dx, 30, VisMode::MaterialThermal);
        anim2.push_from_world_2d(&w2);
        let cam2 = Camera2D::default();
        bc.render_2d(&anim2.frames[0], anim2.dx, &cam2, 320, 200, true);
        let lit2 = bc
            .pixels
            .iter()
            .filter(|c| c.r() > 45 || c.g() > 45 || c.b() > 45)
            .count();
        assert!(lit2 > 150, "2D baked renderer should draw particles (got {lit2})");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_mp4_export_produces_valid_iso_mp4_when_ffmpeg_installed() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let scene = preset_to_scene(ScenarioPreset::LowSpeedPlasticRicochet);
        let mut w = scene.build_world(0.46);
        let mut anim = BakedAnimation::new("Mp4Smoke", false, w.dx, 30, VisMode::MaterialThermal);
        for _ in 0..4 {
            anim.push_from_world_2d(&w);
            let dt = w.compute_cfl_dt();
            w.step(dt);
        }
        let cam2 = Camera2D::default();
        let cam3 = Camera3D::default();
        let opts3 = Render3DOpts {
            vis_mode: VisMode::MaterialThermal,
            show_starfield: false,
            show_grid: false,
            cutaway_enabled: false,
            cutaway_z: 0.0,
        };
        let path = export_baked_mp4(&anim, &cam2, &cam3, opts3, false, 320, 180, 30)
            .expect("ffmpeg mp4 export should succeed");
        let bytes = std::fs::read(&path).expect("read exported mp4");
        assert!(bytes.len() > 512, "MP4 output too small");
        assert_eq!(&bytes[4..8], b"ftyp", "MP4 missing ISO ftyp box");
        let _ = std::fs::remove_file(path);
    }
}
