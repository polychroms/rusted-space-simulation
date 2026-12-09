use std::path::PathBuf;

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::analysis::{
    analyze_caliper_ray, analyze_remnant_clusters, export_animated_gif, export_telemetry_csv,
    export_viewport_png, quantize_rgba_downsampled, GaugeBank, GaugeChannel, GifFrame,
    RemnantAnalysis, TimelineRecorder,
};
use crate::bake::{
    export_baked_mp4, export_movable_html, list_saved_rplays, load_baked_rplay, save_baked_rplay,
    BakedAnimation, BakedCanvas, Mp4Resolution,
};
use crate::blueprint::{
    list_saved_blueprints, save_blueprint_to_disk, BuiltinProjectileBp, BuiltinTargetBp,
    PixelBlueprint, SymmetryMode,
};
use crate::color::Color32;
use crate::materials::{MaterialCategory, MaterialId};
use crate::physics::{ContinuumWorld, TelemetrySample};
use crate::physics3d::{
    build_world_3d_from_scene, spawn_projectile_3d, ContinuumWorld3D, TimelineRecorder3D,
};
use crate::platform::Instant;
use crate::render::{Camera2D, PixelCanvas, VisMode};
use crate::render3d::{pick_particle_3d, Camera3D, PixelCanvas3D, Render3DOpts, ViewPreset3D};
use crate::scenarios::{preset_to_scene, ProjectileShape, ScenarioCategory, ScenarioPreset};
use crate::scene::{
    list_saved_scenes, save_scene_to_disk, ArmorLayer, PlanetShell, ProjectileSpec, SceneSelection,
    SceneSpec, TargetKind, TargetSpec, TrajectoryTrace,
};
use crate::vulkan_gpu::VulkanPhysicsEngine;
use crate::vulkan_gpu3d::VulkanPhysicsEngine3D;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SimDimension {
    #[serde(rename = "2d")]
    Mode2D,
    #[serde(rename = "3d")]
    Mode3D,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceTab {
    Targets,
    Projectiles,
    Simulation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BuilderSubMode {
    Cad,
    Parametric,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SimPhase {
    Staging,
    Running,
    Baked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActiveTool {
    Interact,
    Brush,
    Erase,
    Laser,
    Gravity,
    Blast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CameraTrackMode {
    Free,
    Fastest,
    Com,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetBuildShape {
    Line,
    Rect,
    Ellipse,
    Circle,
    Ring,
    Wedge,
    Composite,
    Planet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SimResolution {
    Fast,
    Balanced,
    Ultra,
    Extreme,
}

impl SimResolution {
    pub fn dx(self) -> f32 {
        match self {
            Self::Fast => 0.46,
            Self::Balanced => 0.35,
            Self::Ultra => 0.27,
            Self::Extreme => 0.21,
        }
    }

    pub fn dx_3d(self) -> f32 {
        match self {
            Self::Fast => 1.30,
            Self::Balanced => 1.00,
            Self::Ultra => 0.80,
            Self::Extreme => 0.65,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum CanvasDrag {
    MoveObject { sel: SceneSelection, grab_offset: Vec2 },
    AimVelocity { sel: SceneSelection },
    CreateTargetShape { shape: TargetBuildShape, start: Vec2 },
    CreateProjectile { start: Vec2 },
    CreateProjectile3D { start: Vec3 },
    MeasureCaliper,
    PanCamera { last: Vec2 },
    Orbit3D { last: Vec2 },
    Pan3D { last: Vec2 },
    UseToolBrush { body_id: u16 },
    UseToolErase,
    UseToolLaser,
    UseToolGravity { repel: bool },
}

#[derive(Clone)]
struct SceneSnapshot {
    scene: SceneSpec,
    selection: Option<SceneSelection>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ViewportRenderKey {
    world_id: u64,
    state_epoch: u64,
    world_len: usize,
    width: usize,
    height: usize,
    cx: u32,
    cy: u32,
    zoom: u32,
    vis_idx: usize,
    trails: bool,
    stars: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ViewportRenderKey3D {
    world_id: u64,
    state_epoch: u64,
    world_len: usize,
    width: usize,
    height: usize,
    cam: [u32; 6],
    vis_idx: usize,
    stars: bool,
    grid: bool,
    cut_on: bool,
    cut_z: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ViewportRenderKeyBaked {
    anim_id: u64,
    frame_idx: usize,
    is_3d: bool,
    width: usize,
    height: usize,
    cam: [u32; 6],
    stars: bool,
    grid: bool,
    cut_on: bool,
    cut_z: u32,
}

enum BakeWorld {
    W2D(Box<ContinuumWorld>),
    W3D(Box<ContinuumWorld3D>),
}

struct BakeJob {
    world: BakeWorld,
    anim: BakedAnimation,
    total_frames: usize,
    substeps_per_frame: usize,
    auto_export_mp4: bool,
    started_at: Instant,
}

pub struct CadEditorState {
    subfolder: &'static str,
    bp: PixelBlueprint,
    undo: Vec<PixelBlueprint>,
    redo: Vec<PixelBlueprint>,
    saved: Vec<PixelBlueprint>,
}

impl CadEditorState {
    fn new(subfolder: &'static str, bp: PixelBlueprint) -> Self {
        let saved = list_saved_blueprints(subfolder);
        Self {
            subfolder,
            bp,
            undo: Vec::new(),
            redo: Vec::new(),
            saved,
        }
    }

    fn push_undo(&mut self) {
        if self.undo.last().is_some_and(|b| b == &self.bp) {
            return;
        }
        if self.undo.len() >= 48 {
            self.undo.remove(0);
        }
        self.undo.push(self.bp.clone());
        self.redo.clear();
    }

    fn undo(&mut self) {
        if let Some(prev) = self.undo.pop() {
            let cur = std::mem::replace(&mut self.bp, prev);
            self.redo.push(cur);
        }
    }

    fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            let cur = std::mem::replace(&mut self.bp, next);
            self.undo.push(cur);
        }
    }

    pub fn grid_bytes(&self) -> Vec<u8> {
        encode_cad_grid(&self.bp)
    }

    fn info(&self, dx: f32) -> CadInfoDto {
        let (charge, inert, c_over_m, v_frag) = self.bp.warhead_gurney_estimate(dx);
        CadInfoDto {
            name: self.bp.name.clone(),
            width: self.bp.width,
            height: self.bp.height,
            filled: self.bp.filled_count(),
            can_undo: !self.undo.is_empty(),
            can_redo: !self.redo.is_empty(),
            charge,
            inert,
            c_over_m,
            v_frag,
            saved: self.saved.iter().map(|b| b.name.clone()).collect(),
        }
    }
}

pub fn encode_cad_grid(bp: &PixelBlueprint) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + bp.cells.len());
    out.extend_from_slice(&(bp.width as u32).to_le_bytes());
    out.extend_from_slice(&(bp.height as u32).to_le_bytes());
    for cell in &bp.cells {
        out.push(cell.map_or(255u8, |m| m as u8));
    }
    out
}

pub fn encode_frame_packet(
    width: u32,
    height: u32,
    meta_json: &[u8],
    pixels: Option<&[Color32]>,
) -> Vec<u8> {
    let px_bytes = pixels.map_or(0, |p| p.len() * 4);
    let mut out = Vec::with_capacity(12 + meta_json.len() + px_bytes);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&(meta_json.len() as u32).to_le_bytes());
    out.extend_from_slice(meta_json);
    if let Some(px) = pixels {
        out.extend_from_slice(bytemuck::cast_slice(px));
    }
    out
}

// ============================================================================
// SERIALIZABLE IPC DTOs
// ============================================================================

#[derive(Serialize)]
pub struct CatalogDto {
    version: &'static str,
    categories: Vec<CategoryDto>,
    materials: Vec<MaterialDto>,
    scenario_categories: Vec<CategoryDto>,
    scenarios: Vec<ScenarioDto>,
    vis_modes: Vec<VisModeDto>,
    view_presets_3d: Vec<String>,
    projectile_shapes: Vec<KeyLabelDto>,
    target_shapes: Vec<KeyLabelDto>,
    builtin_proj_bps: Vec<BuiltinBpDto>,
    builtin_target_bps: Vec<BuiltinBpDto>,
    symmetry_modes: Vec<KeyLabelDto>,
    gpu_available: bool,
    gpu3d_available: bool,
    gpu_name: String,
    gpu_err: Option<String>,
}

#[derive(Serialize)]
struct CategoryDto {
    id: usize,
    label: String,
}

#[derive(Serialize)]
struct KeyLabelDto {
    id: String,
    label: String,
}

#[derive(Serialize)]
struct BuiltinBpDto {
    idx: usize,
    label: String,
    default_speed_kms: f32,
}

#[derive(Serialize)]
struct MaterialDto {
    idx: u8,
    code: &'static str,
    name: &'static str,
    short_name: &'static str,
    cat: usize,
    color: [u8; 3],
    rho0: f32,
    sound_kms: f32,
    yield_gpa: f32,
    spall_gpa: f32,
    bulk_gpa: f32,
    melt_k: f32,
    energetic: bool,
}

#[derive(Serialize)]
struct ScenarioDto {
    idx: usize,
    cat: usize,
    title: &'static str,
    description: &'static str,
}

#[derive(Serialize)]
struct VisModeDto {
    idx: usize,
    label: &'static str,
    bar: Option<ColorbarDto>,
}

#[derive(Serialize)]
struct ColorbarDto {
    title: &'static str,
    min: &'static str,
    mid: &'static str,
    max: &'static str,
    stops: [[u8; 3]; 5],
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ArmorLayerDto {
    thickness: f32,
    mat: u8,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PlanetShellDto {
    thickness: f32,
    mat: u8,
    temp_k: f32,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum TargetKindDto {
    Box { width: f32, height: f32, mat: u8 },
    Ellipse { rx: f32, ry: f32, mat: u8 },
    Ring { outer_r: f32, wall_thick: f32, mat: u8 },
    Wedge { width: f32, height: f32, mat: u8 },
    Composite { height: f32, layers: Vec<ArmorLayerDto> },
    Planet { shells: Vec<PlanetShellDto> },
    Blueprint { bp_name: String, width: usize, height: usize, filled: usize },
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TargetDto {
    name: String,
    x: f32,
    y: f32,
    angle_deg: f32,
    speed_kms: f32,
    vel_angle_deg: f32,
    temp_k: f32,
    mass: f32,
    kind: TargetKindDto,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ProjectileDto {
    name: String,
    shape: String,
    x: f32,
    y: f32,
    speed_kms: f32,
    angle_deg: f32,
    mat: u8,
    core_mat: u8,
    length_cm: f32,
    radius_cm: f32,
    core_frac: f32,
    temp_k: f32,
    mass: f32,
    bp_name: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "idx", rename_all = "lowercase")]
pub enum SelectionDto {
    Target(usize),
    Projectile(usize),
}

#[derive(Serialize)]
pub struct CadInfoDto {
    name: String,
    width: usize,
    height: usize,
    filled: usize,
    can_undo: bool,
    can_redo: bool,
    charge: f32,
    inert: f32,
    c_over_m: f32,
    v_frag: f32,
    saved: Vec<String>,
}

#[derive(Serialize)]
pub struct RemnantDto {
    cluster_count: usize,
    largest_pct: f32,
    second_pct: f32,
    bound_pct: f32,
    escaped_pct: f32,
    peak_ejecta_kms: f32,
}

#[derive(Serialize)]
pub struct BakedSummaryDto {
    name: String,
    is_3d: bool,
    frames: usize,
    fps: u16,
    mem_mb: f32,
}

#[derive(Serialize)]
pub struct FullStateDto {
    scene_rev: u64,
    sim_dim: SimDimension,
    tab: WorkspaceTab,
    phase: SimPhase,
    preset_idx: usize,
    resolution: SimResolution,
    paused: bool,
    vis_idx: usize,
    motion_trails: bool,
    show_starfield: bool,
    show_vel_vectors: bool,
    show_hud_graphs: bool,
    show_grid_3d: bool,
    cutaway_3d: bool,
    cutaway_z: f32,
    substeps_per_frame: usize,
    time_scale: f32,
    use_vulkan_gpu: bool,
    self_gravity: bool,
    effective_self_gravity: bool,
    grav_g: f32,
    camera_track: CameraTrackMode,
    auto_slowmo: bool,
    active_tool: ActiveTool,
    tool_radius: f32,
    brush_mat: u8,
    brush_temp_k: f32,
    laser_power: f32,
    laser_angle_deg: f32,
    gravity_strength: f32,
    gravity_swirl: f32,
    blast_radius: f32,
    blast_vel: f32,
    live_fire_speed_mult: f32,
    caliper_mode: bool,
    has_caliper_line: bool,
    gauge_channel: usize,
    gauge_count: usize,
    target_submode: BuilderSubMode,
    proj_submode: BuilderSubMode,
    target_shape: TargetBuildShape,
    target_template: TargetDto,
    proj_template: ProjectileDto,
    targets: Vec<TargetDto>,
    projectiles: Vec<ProjectileDto>,
    selection: Option<SelectionDto>,
    can_undo: bool,
    can_redo: bool,
    saved_scenes: Vec<String>,
    saved_rplays: Vec<String>,
    bake_frames: usize,
    bake_substeps: usize,
    bake_fps: u16,
    mp4_res: usize,
    baked_loop: bool,
    baked_speed: f32,
    tl_speed: f32,
    baked: Option<BakedSummaryDto>,
    remnant: Option<RemnantDto>,
    target_cad: CadInfoDto,
    proj_cad: CadInfoDto,
}

#[derive(Deserialize, Default)]
pub struct SettingsPatch {
    pub tab: Option<WorkspaceTab>,
    pub resolution: Option<SimResolution>,
    pub paused: Option<bool>,
    pub vis_idx: Option<usize>,
    pub motion_trails: Option<bool>,
    pub show_starfield: Option<bool>,
    pub show_vel_vectors: Option<bool>,
    pub show_hud_graphs: Option<bool>,
    pub show_grid_3d: Option<bool>,
    pub cutaway_3d: Option<bool>,
    pub cutaway_z: Option<f32>,
    pub substeps_per_frame: Option<usize>,
    pub time_scale: Option<f32>,
    pub use_vulkan_gpu: Option<bool>,
    pub self_gravity: Option<bool>,
    pub grav_g: Option<f32>,
    pub camera_track: Option<CameraTrackMode>,
    pub auto_slowmo: Option<bool>,
    pub active_tool: Option<ActiveTool>,
    pub tool_radius: Option<f32>,
    pub brush_mat: Option<u8>,
    pub brush_temp_k: Option<f32>,
    pub laser_power: Option<f32>,
    pub laser_angle_deg: Option<f32>,
    pub gravity_strength: Option<f32>,
    pub gravity_swirl: Option<f32>,
    pub blast_radius: Option<f32>,
    pub blast_vel: Option<f32>,
    pub live_fire_speed_mult: Option<f32>,
    pub caliper_mode: Option<bool>,
    pub gauge_channel: Option<usize>,
    pub target_submode: Option<BuilderSubMode>,
    pub proj_submode: Option<BuilderSubMode>,
    pub target_shape: Option<TargetBuildShape>,
    pub bake_frames: Option<usize>,
    pub bake_substeps: Option<usize>,
    pub bake_fps: Option<u16>,
    pub mp4_res: Option<usize>,
    pub baked_playing: Option<bool>,
    pub baked_loop: Option<bool>,
    pub baked_speed: Option<f32>,
    pub tl_speed: Option<f32>,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum CadOp {
    BeginUndo,
    Disk { x: i32, y: i32, radius: i32, mat: Option<u8>, sym: usize },
    Line { x0: i32, y0: i32, x1: i32, y1: i32, radius: i32, mat: Option<u8>, sym: usize },
    Rect { x0: i32, y0: i32, x1: i32, y1: i32, filled: bool, thickness: i32, mat: Option<u8>, sym: usize },
    Ellipse { x0: i32, y0: i32, x1: i32, y1: i32, filled: bool, thickness: i32, mat: Option<u8>, sym: usize },
    Wedge { x0: i32, y0: i32, x1: i32, y1: i32, filled: bool, thickness: i32, mat: Option<u8>, sym: usize },
    Fill { x: i32, y: i32, mat: Option<u8> },
    Clear,
    Resize { width: usize, height: usize },
    FlipH,
    FlipV,
    RotateCw,
    Center,
    Crop,
    Undo,
    Redo,
    SetName { name: String },
    LoadBuiltin { idx: usize },
    Save { name: String },
    LoadSaved { idx: usize },
    Deploy { speed_kms: f32, angle_deg: f32, set_template_only: bool },
}

#[derive(Serialize)]
struct FrameMetaDto {
    scene_rev: u64,
    phase: SimPhase,
    sim_dim: SimDimension,
    paused: bool,
    baked_playing: bool,
    pts: usize,
    time_us: f32,
    dt_ns: f32,
    fps: f32,
    phys_ms: f32,
    ren_ms: f32,
    vis_idx: usize,
    gif_rec: bool,
    gif_frames: usize,
    has_energetics: bool,
    hover: Option<Vec<f32>>,
    toast: Option<ToastDto>,
    bake: Option<BakeProgressDto>,
    baked_idx: usize,
    baked_len: usize,
    baked_is_3d: bool,
    baked_mem_mb: f32,
    baked_name: String,
    baked_fps: u16,
    tl_idx: usize,
    tl_len: usize,
    tl_branched: bool,
    tl_playing: bool,
    peak_p_gpa: f32,
    peak_v_kms: f32,
    det: usize,
    spall: usize,
    melt: usize,
    energy: Option<[f32; 3]>,
    triad: Option<[[f32; 3]; 3]>,
    handles: Vec<HandleOverlayDto>,
    trajs: Vec<TrajOverlayDto>,
    drag_preview: Option<DragPreviewDto>,
    laser: Option<[f32; 4]>,
    grav_well: Option<[f32; 3]>,
    vectors: Vec<[f32; 5]>,
    caliper: Option<CaliperOverlayDto>,
    gauges: Option<GaugeOverlayDto>,
    probes: Vec<ProbeDto>,
    hud_hist: Option<HudHistDto>,
}

#[derive(Serialize)]
struct ToastDto {
    msg: String,
    alpha: f32,
}

#[derive(Serialize)]
struct BakeProgressDto {
    done: usize,
    total: usize,
    elapsed_s: f32,
    auto_mp4: bool,
}

#[derive(Serialize)]
struct HandleOverlayDto {
    x: f32,
    y: f32,
    r_px: f32,
    tx: f32,
    ty: f32,
    has_vel: bool,
    speed_kms: f32,
    label: String,
    is_proj: bool,
    selected: bool,
}

#[derive(Serialize)]
struct TrajOverlayDto {
    is_proj: bool,
    pts: Vec<[f32; 2]>,
    impact: Option<[f32; 2]>,
}

#[derive(Serialize)]
struct DragPreviewDto {
    kind: &'static str,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    label: String,
}

#[derive(Serialize)]
struct CaliperOverlayDto {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    span_cm: f32,
    dx_cm: f32,
    dy_cm: f32,
    angle_deg: f32,
    obliquity_deg: f32,
    solid_mm: f32,
    areal_kg_m2: f32,
    mass_rhae: f32,
    ke_rhae: f32,
}

#[derive(Serialize)]
struct GaugeOverlayDto {
    channel_label: &'static str,
    markers: Vec<GaugeMarkerDto>,
    t_min: f32,
    t_max: f32,
    v_min: f32,
    v_max: f32,
    series: Vec<GaugeSeriesDto>,
}

#[derive(Serialize)]
struct GaugeMarkerDto {
    id: usize,
    x: f32,
    y: f32,
    color: [u8; 3],
}

#[derive(Serialize)]
struct GaugeSeriesDto {
    id: usize,
    color: [u8; 3],
    latest: f32,
    pts: Vec<[f32; 2]>,
}

#[derive(Serialize)]
struct ProbeDto {
    pinned: bool,
    sx: f32,
    sy: f32,
    idx: usize,
    mat: &'static str,
    speed_kms: f32,
    press_gpa: f32,
    temp_k: f32,
    damage_pct: f32,
    strain: f32,
    rho: f32,
    det_state: u8,
}

#[derive(Serialize)]
struct HudHistDto {
    ke: Vec<f32>,
    ie: Vec<f32>,
    p: Vec<f32>,
    max_e: f32,
    max_p: f32,
    det: usize,
}

// ============================================================================
// APP STATE
// ============================================================================

pub struct AppState {
    scene_rev: u64,
    sim_dim: SimDimension,
    tab: WorkspaceTab,
    phase: SimPhase,
    preset: ScenarioPreset,
    resolution: SimResolution,

    scene: SceneSpec,
    selection: Option<SceneSelection>,
    undo_stack: Vec<SceneSnapshot>,
    redo_stack: Vec<SceneSnapshot>,
    pending_drag_undo: Option<SceneSnapshot>,
    cached_trajs: Vec<TrajectoryTrace>,
    cached_traj_rev: u64,

    world: ContinuumWorld,
    world3d: ContinuumWorld3D,
    cam: Camera2D,
    cam3d: Camera3D,
    canvas: PixelCanvas,
    canvas3d: PixelCanvas3D,
    last_key_2d: Option<ViewportRenderKey>,
    last_key_3d: Option<ViewportRenderKey3D>,
    last_key_baked: Option<ViewportRenderKeyBaked>,
    vp_w: f32,
    vp_h: f32,

    cutaway_3d: bool,
    cutaway_z: f32,
    show_grid_3d: bool,
    hover_local: Option<Vec2>,
    hover_world_2d: Option<Vec2>,
    hover_world_3d: Option<Vec3>,
    pinned_probe_2d: Option<usize>,
    pinned_probe_3d: Option<usize>,
    last_laser_2d: Option<(Vec2, Vec2)>,
    last_laser_3d: Option<(Vec3, Vec3)>,
    last_grav_2d: Option<(Vec2, bool)>,
    last_grav_3d: Option<(Vec3, bool)>,

    timeline: TimelineRecorder,
    timeline3d: TimelineRecorder3D,
    gauges: GaugeBank,
    caliper_mode: bool,
    caliper_line: Option<(Vec2, Vec2)>,
    saved_scenes: Vec<(String, SceneSpec)>,
    status_toast: Option<(String, Instant)>,

    paused: bool,
    vis_mode: VisMode,
    motion_trails: bool,
    show_starfield: bool,
    show_vel_vectors: bool,
    show_hud_graphs: bool,
    substeps_per_frame: usize,
    time_scale: f32,
    substep_accum: f32,
    wall_dt_last: f32,

    target_submode: BuilderSubMode,
    proj_submode: BuilderSubMode,
    target_cad: CadEditorState,
    proj_cad: CadEditorState,
    target_shape: TargetBuildShape,
    target_box_tpl: TargetSpec,
    target_ellipse_tpl: TargetSpec,
    target_ring_tpl: TargetSpec,
    target_wedge_tpl: TargetSpec,
    target_comp_tpl: TargetSpec,
    target_planet_tpl: TargetSpec,
    proj_tpl: ProjectileSpec,
    live_fire_speed_mult: f32,

    canvas_drag: Option<CanvasDrag>,
    pointer_held_left: bool,
    active_tool: ActiveTool,
    tool_radius: f32,
    brush_mat: MaterialId,
    brush_temp_k: f32,
    laser_power: f32,
    laser_angle_deg: f32,
    gravity_strength: f32,
    gravity_swirl: f32,
    blast_radius: f32,
    blast_vel: f32,

    camera_track: CameraTrackMode,
    auto_slowmo: bool,
    slowmo_timer: f32,
    prev_detonated_count: usize,

    gif_recording: bool,
    gif_frames: Vec<GifFrame>,
    last_gif_step: u64,
    remnant_report: Option<RemnantAnalysis>,
    peak_vel_kms: f32,
    peak_press_gpa: f32,

    vulkan_engine: Option<VulkanPhysicsEngine>,
    vulkan_engine_3d: Option<VulkanPhysicsEngine3D>,
    vulkan_init_err: Option<String>,
    use_vulkan_gpu: bool,

    bake_frames: usize,
    bake_substeps: usize,
    bake_fps: u16,
    mp4_res: Mp4Resolution,
    bake_job: Option<BakeJob>,
    baked_anim: Option<BakedAnimation>,
    baked_anim_id: u64,
    baked_canvas: BakedCanvas,
    baked_frame_f: f32,
    baked_playing: bool,
    baked_loop: bool,
    baked_speed: f32,
    tl_playing: bool,
    tl_play_f: f32,
    tl_speed: f32,
    saved_rplays: Vec<(String, PathBuf)>,

    last_frame_instant: Instant,
    fps_smooth: f32,
    physics_ms: f32,
    render_ms: f32,
}

impl AppState {
    pub fn new() -> Self {
        let preset = ScenarioPreset::EmptySpace;
        let resolution = SimResolution::Balanced;
        let scene = preset_to_scene(preset);
        let world = scene.build_world(resolution.dx());
        let (vulkan_engine, vulkan_engine_3d, vulkan_init_err, use_vulkan_gpu) =
            match VulkanPhysicsEngine::new() {
                Ok(vk) => {
                    let vk3 = VulkanPhysicsEngine3D::new().ok();
                    (Some(vk), vk3, None, true)
                }
                Err(e) => (None, None, Some(e), false),
            };
        let target_cad = CadEditorState::new("targets", BuiltinTargetBp::Kontakt5EraHull.build());
        let proj_cad = CadEditorState::new("projectiles", BuiltinProjectileBp::HeatWarhead.build());
        let proj_tpl = ProjectileSpec::from_blueprint(
            Vec2::new(-16.0, 0.0),
            BuiltinProjectileBp::HeatWarhead.default_speed_kms(),
            0.0,
            BuiltinProjectileBp::HeatWarhead.build(),
        );
        Self {
            scene_rev: 1,
            sim_dim: SimDimension::Mode2D,
            tab: WorkspaceTab::Simulation,
            phase: SimPhase::Staging,
            preset,
            resolution,
            scene,
            selection: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            pending_drag_undo: None,
            cached_trajs: Vec::new(),
            cached_traj_rev: 0,
            world,
            world3d: ContinuumWorld3D::new(resolution.dx_3d()),
            cam: Camera2D { center: Vec2::ZERO, zoom: 12.5 },
            cam3d: Camera3D::default(),
            canvas: PixelCanvas::new(),
            canvas3d: PixelCanvas3D::new(),
            last_key_2d: None,
            last_key_3d: None,
            last_key_baked: None,
            vp_w: 1280.0,
            vp_h: 720.0,
            cutaway_3d: false,
            cutaway_z: 0.0,
            show_grid_3d: true,
            hover_local: None,
            hover_world_2d: None,
            hover_world_3d: None,
            pinned_probe_2d: None,
            pinned_probe_3d: None,
            last_laser_2d: None,
            last_laser_3d: None,
            last_grav_2d: None,
            last_grav_3d: None,
            timeline: TimelineRecorder::new(),
            timeline3d: TimelineRecorder3D::new(),
            gauges: GaugeBank::new(),
            caliper_mode: false,
            caliper_line: None,
            saved_scenes: list_saved_scenes(),
            status_toast: None,
            paused: false,
            vis_mode: VisMode::MaterialThermal,
            motion_trails: false,
            show_starfield: true,
            show_vel_vectors: false,
            show_hud_graphs: true,
            substeps_per_frame: 8,
            time_scale: 1.0,
            substep_accum: 0.0,
            wall_dt_last: 0.016,
            target_submode: BuilderSubMode::Cad,
            proj_submode: BuilderSubMode::Cad,
            target_cad,
            proj_cad,
            target_shape: TargetBuildShape::Rect,
            target_box_tpl: TargetSpec::default_box(Vec2::new(10.0, 0.0), MaterialId::RhaSteel),
            target_ellipse_tpl: TargetSpec::default_ellipse(Vec2::new(10.0, 0.0), MaterialId::RhaSteel),
            target_ring_tpl: TargetSpec::default_ring(Vec2::new(10.0, 0.0), MaterialId::Aluminum),
            target_wedge_tpl: TargetSpec::default_wedge(Vec2::new(10.0, 0.0), MaterialId::RhaSteel),
            target_comp_tpl: TargetSpec::default_composite(Vec2::new(10.0, 0.0)),
            target_planet_tpl: TargetSpec::default_planet(Vec2::new(10.0, 0.0), MaterialId::BasaltRock),
            proj_tpl,
            live_fire_speed_mult: 1.0,
            canvas_drag: None,
            pointer_held_left: false,
            active_tool: ActiveTool::Interact,
            tool_radius: 3.5,
            brush_mat: MaterialId::RhaSteel,
            brush_temp_k: 293.0,
            laser_power: 2.5,
            laser_angle_deg: -25.0,
            gravity_strength: 0.22,
            gravity_swirl: 0.14,
            blast_radius: 6.0,
            blast_vel: 0.38,
            camera_track: CameraTrackMode::Free,
            auto_slowmo: false,
            slowmo_timer: 0.0,
            prev_detonated_count: 0,
            gif_recording: false,
            gif_frames: Vec::new(),
            last_gif_step: 0,
            remnant_report: None,
            peak_vel_kms: 0.0,
            peak_press_gpa: 0.0,
            vulkan_engine,
            vulkan_engine_3d,
            vulkan_init_err,
            use_vulkan_gpu,
            bake_frames: 120,
            bake_substeps: 6,
            bake_fps: 30,
            mp4_res: Mp4Resolution::Hd720,
            bake_job: None,
            baked_anim: None,
            baked_anim_id: 0,
            baked_canvas: BakedCanvas::new(),
            baked_frame_f: 0.0,
            baked_playing: true,
            baked_loop: true,
            baked_speed: 1.0,
            tl_playing: false,
            tl_play_f: 0.0,
            tl_speed: 1.0,
            saved_rplays: list_saved_rplays(),
            last_frame_instant: Instant::now(),
            fps_smooth: 60.0,
            physics_ms: 0.0,
            render_ms: 0.0,
        }
    }

    #[inline]
    fn bump(&mut self) {
        self.scene_rev = self.scene_rev.wrapping_add(1);
    }

    #[inline]
    fn is_3d(&self) -> bool {
        self.sim_dim == SimDimension::Mode3D
    }

    #[inline]
    fn is_in_cad(&self) -> bool {
        (self.tab == WorkspaceTab::Targets && self.target_submode == BuilderSubMode::Cad)
            || (self.tab == WorkspaceTab::Projectiles && self.proj_submode == BuilderSubMode::Cad)
    }

    #[inline]
    fn active_world_len(&self) -> usize {
        if self.is_3d() { self.world3d.len() } else { self.world.len() }
    }

    #[inline]
    fn active_time_us(&self) -> f32 {
        if self.is_3d() { self.world3d.time_us } else { self.world.time_us }
    }

    #[inline]
    fn active_last_dt(&self) -> f32 {
        if self.is_3d() { self.world3d.last_dt } else { self.world.last_dt }
    }

    #[inline]
    fn active_cfl_dt(&self) -> f32 {
        if self.is_3d() { self.world3d.compute_cfl_dt() } else { self.world.compute_cfl_dt() }
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.status_toast = Some((msg.into(), Instant::now()));
    }

    fn vis_index(m: VisMode) -> usize {
        VisMode::ALL.iter().position(|&v| v == m).unwrap_or(0)
    }

    pub fn catalog(&self) -> CatalogDto {
        let cat_idx = |c: MaterialCategory| {
            MaterialCategory::ALL.iter().position(|&x| x == c).unwrap_or(0)
        };
        let scat_idx = |c: ScenarioCategory| {
            ScenarioCategory::ALL.iter().position(|&x| x == c).unwrap_or(0)
        };
        CatalogDto {
            version: env!("CARGO_PKG_VERSION"),
            categories: MaterialCategory::ALL
                .iter()
                .enumerate()
                .map(|(id, c)| CategoryDto { id, label: c.label().to_string() })
                .collect(),
            materials: MaterialId::ALL
                .iter()
                .map(|&m| {
                    let p = m.props();
                    MaterialDto {
                        idx: m as u8,
                        code: p.code,
                        name: p.name,
                        short_name: p.short_name,
                        cat: cat_idx(p.category),
                        color: p.color,
                        rho0: p.rho0,
                        sound_kms: p.sound_speed_kms(),
                        yield_gpa: p.yield_gpa(),
                        spall_gpa: p.spall_gpa(),
                        bulk_gpa: p.bulk_modulus_gpa(),
                        melt_k: p.melt_temp,
                        energetic: p.is_energetic,
                    }
                })
                .collect(),
            scenario_categories: ScenarioCategory::ALL
                .iter()
                .enumerate()
                .map(|(id, c)| CategoryDto { id, label: c.label().to_string() })
                .collect(),
            scenarios: ScenarioPreset::ALL
                .iter()
                .enumerate()
                .map(|(idx, &p)| ScenarioDto {
                    idx,
                    cat: scat_idx(p.category()),
                    title: p.title(),
                    description: p.description(),
                })
                .collect(),
            vis_modes: VisMode::ALL
                .iter()
                .enumerate()
                .map(|(idx, &m)| VisModeDto {
                    idx,
                    label: m.label(),
                    bar: colorbar_for(m),
                })
                .collect(),
            view_presets_3d: ViewPreset3D::ALL.iter().map(|v| v.label().to_string()).collect(),
            projectile_shapes: ProjectileShape::ALL
                .iter()
                .map(|s| KeyLabelDto { id: s.code().to_string(), label: s.name().to_string() })
                .collect(),
            target_shapes: [
                ("line", "Line / Wall"),
                ("rect", "Rect / Block"),
                ("ellipse", "Ellipse"),
                ("circle", "Circle / Disk"),
                ("ring", "Hollow Ring"),
                ("wedge", "Triangle Wedge"),
                ("composite", "Composite Layers"),
                ("planet", "Layered Planet"),
            ]
            .into_iter()
            .map(|(id, label)| KeyLabelDto { id: id.to_string(), label: label.to_string() })
            .collect(),
            builtin_proj_bps: BuiltinProjectileBp::ALL
                .iter()
                .enumerate()
                .map(|(idx, b)| BuiltinBpDto {
                    idx,
                    label: b.label().to_string(),
                    default_speed_kms: b.default_speed_kms(),
                })
                .collect(),
            builtin_target_bps: BuiltinTargetBp::ALL
                .iter()
                .enumerate()
                .map(|(idx, b)| BuiltinBpDto {
                    idx,
                    label: b.label().to_string(),
                    default_speed_kms: 0.0,
                })
                .collect(),
            symmetry_modes: SymmetryMode::ALL
                .iter()
                .enumerate()
                .map(|(i, s)| KeyLabelDto { id: i.to_string(), label: s.label().to_string() })
                .collect(),
            gpu_available: self.vulkan_engine.is_some(),
            gpu3d_available: self.vulkan_engine_3d.is_some(),
            gpu_name: self
                .vulkan_engine
                .as_ref()
                .map_or_else(|| "CPU Rayon".to_string(), |v| v.device_name.clone()),
            gpu_err: self.vulkan_init_err.clone(),
        }
    }

    pub fn full_state(&self) -> FullStateDto {
        let preset_idx = ScenarioPreset::ALL
            .iter()
            .position(|&p| p == self.preset)
            .unwrap_or(0);
        let mp4_res = Mp4Resolution::ALL
            .iter()
            .position(|&r| r == self.mp4_res)
            .unwrap_or(0);
        let gauge_channel = GaugeChannel::ALL
            .iter()
            .position(|&c| c == self.gauges.channel)
            .unwrap_or(0);
        let (eff_grav, _) = self.scene.effective_self_gravity();
        let dx = self.resolution.dx();
        FullStateDto {
            scene_rev: self.scene_rev,
            sim_dim: self.sim_dim,
            tab: self.tab,
            phase: self.phase,
            preset_idx,
            resolution: self.resolution,
            paused: self.paused,
            vis_idx: Self::vis_index(self.vis_mode),
            motion_trails: self.motion_trails,
            show_starfield: self.show_starfield,
            show_vel_vectors: self.show_vel_vectors,
            show_hud_graphs: self.show_hud_graphs,
            show_grid_3d: self.show_grid_3d,
            cutaway_3d: self.cutaway_3d,
            cutaway_z: self.cutaway_z,
            substeps_per_frame: self.substeps_per_frame,
            time_scale: self.time_scale,
            use_vulkan_gpu: self.use_vulkan_gpu,
            self_gravity: self.scene.self_gravity,
            effective_self_gravity: eff_grav,
            grav_g: self.scene.grav_g,
            camera_track: self.camera_track,
            auto_slowmo: self.auto_slowmo,
            active_tool: self.active_tool,
            tool_radius: self.tool_radius,
            brush_mat: self.brush_mat as u8,
            brush_temp_k: self.brush_temp_k,
            laser_power: self.laser_power,
            laser_angle_deg: self.laser_angle_deg,
            gravity_strength: self.gravity_strength,
            gravity_swirl: self.gravity_swirl,
            blast_radius: self.blast_radius,
            blast_vel: self.blast_vel,
            live_fire_speed_mult: self.live_fire_speed_mult,
            caliper_mode: self.caliper_mode,
            has_caliper_line: self.caliper_line.is_some(),
            gauge_channel,
            gauge_count: self.gauges.gauges.len(),
            target_submode: self.target_submode,
            proj_submode: self.proj_submode,
            target_shape: self.target_shape,
            target_template: target_to_dto(self.current_target_tpl()),
            proj_template: proj_to_dto(&self.proj_tpl),
            targets: self.scene.targets.iter().map(target_to_dto).collect(),
            projectiles: self.scene.projectiles.iter().map(proj_to_dto).collect(),
            selection: self.selection.map(|s| match s {
                SceneSelection::Target(i) => SelectionDto::Target(i),
                SceneSelection::Projectile(i) => SelectionDto::Projectile(i),
            }),
            can_undo: self.can_undo_active(),
            can_redo: self.can_redo_active(),
            saved_scenes: self.saved_scenes.iter().map(|(n, _)| n.clone()).collect(),
            saved_rplays: self.saved_rplays.iter().map(|(n, _)| n.clone()).collect(),
            bake_frames: self.bake_frames,
            bake_substeps: self.bake_substeps,
            bake_fps: self.bake_fps,
            mp4_res,
            baked_loop: self.baked_loop,
            baked_speed: self.baked_speed,
            tl_speed: self.tl_speed,
            baked: self.baked_anim.as_ref().map(|a| BakedSummaryDto {
                name: a.name.clone(),
                is_3d: a.is_3d,
                frames: a.frames.len(),
                fps: a.fps,
                mem_mb: a.approx_mem_mb(),
            }),
            remnant: self.remnant_report.as_ref().map(|r| RemnantDto {
                cluster_count: r.cluster_count,
                largest_pct: r.largest_mass_frac * 100.0,
                second_pct: r.second_mass_frac * 100.0,
                bound_pct: r.bound_mass_frac * 100.0,
                escaped_pct: r.escaped_mass_frac * 100.0,
                peak_ejecta_kms: r.peak_ejecta_kms,
            }),
            target_cad: self.target_cad.info(dx),
            proj_cad: self.proj_cad.info(dx),
        }
    }

    pub fn update_settings(&mut self, p: SettingsPatch) {
        let mut rebuild = false;
        if let Some(v) = p.tab { self.tab = v; self.invalidate_renders(); }
        if let Some(v) = p.resolution {
            if self.resolution != v {
                self.resolution = v;
                if self.phase == SimPhase::Staging { rebuild = true; } else { self.reset_to_staging(); }
            }
        }
        if let Some(v) = p.paused {
            self.paused = v;
            if !v {
                self.tl_playing = false;
            }
        }
        if let Some(v) = p.vis_idx {
            if let Some(&m) = VisMode::ALL.get(v) { self.vis_mode = m; }
        }
        if let Some(v) = p.motion_trails { self.motion_trails = v; }
        if let Some(v) = p.show_starfield { self.show_starfield = v; }
        if let Some(v) = p.show_vel_vectors { self.show_vel_vectors = v; }
        if let Some(v) = p.show_hud_graphs { self.show_hud_graphs = v; }
        if let Some(v) = p.show_grid_3d { self.show_grid_3d = v; }
        if let Some(v) = p.cutaway_3d { self.cutaway_3d = v; }
        if let Some(v) = p.cutaway_z { self.cutaway_z = v.clamp(-60.0, 60.0); }
        if let Some(v) = p.substeps_per_frame { self.substeps_per_frame = v.clamp(1, 32); }
        if let Some(v) = p.time_scale { self.time_scale = v.clamp(0.05, 4.0); }
        if let Some(v) = p.use_vulkan_gpu { self.use_vulkan_gpu = v && self.vulkan_engine.is_some(); }
        if let Some(v) = p.self_gravity {
            self.scene.self_gravity = v;
            self.world.self_gravity = v;
            self.world3d.self_gravity = v;
        }
        if let Some(v) = p.grav_g {
            let g = v.clamp(0.0, 4.0e-4);
            self.scene.grav_g = g;
            self.world.grav_g = g;
            self.world3d.grav_g = g;
        }
        if let Some(v) = p.camera_track { self.camera_track = v; }
        if let Some(v) = p.auto_slowmo { self.auto_slowmo = v; }
        if let Some(v) = p.active_tool { self.active_tool = v; }
        if let Some(v) = p.tool_radius { self.tool_radius = v.clamp(0.6, 24.0); }
        if let Some(v) = p.brush_mat { self.brush_mat = MaterialId::from_index(v as usize); }
        if let Some(v) = p.brush_temp_k { self.brush_temp_k = v.clamp(50.0, 6000.0); }
        if let Some(v) = p.laser_power { self.laser_power = v.clamp(0.2, 10.0); }
        if let Some(v) = p.laser_angle_deg { self.laser_angle_deg = v.clamp(-180.0, 180.0); }
        if let Some(v) = p.gravity_strength { self.gravity_strength = v.clamp(0.02, 1.5); }
        if let Some(v) = p.gravity_swirl { self.gravity_swirl = v.clamp(-0.8, 0.8); }
        if let Some(v) = p.blast_radius { self.blast_radius = v.clamp(1.0, 28.0); }
        if let Some(v) = p.blast_vel { self.blast_vel = v.clamp(0.05, 2.0); }
        if let Some(v) = p.live_fire_speed_mult { self.live_fire_speed_mult = v.clamp(0.2, 5.0); }
        if let Some(v) = p.caliper_mode { self.caliper_mode = v; }
        if let Some(v) = p.gauge_channel {
            if let Some(&c) = GaugeChannel::ALL.get(v) { self.gauges.channel = c; }
        }
        if let Some(v) = p.target_submode { self.target_submode = v; self.invalidate_renders(); }
        if let Some(v) = p.proj_submode { self.proj_submode = v; self.invalidate_renders(); }
        if let Some(v) = p.target_shape { self.target_shape = v; }
        if let Some(v) = p.bake_frames { self.bake_frames = v.clamp(10, 600); }
        if let Some(v) = p.bake_substeps { self.bake_substeps = v.clamp(1, 32); }
        if let Some(v) = p.bake_fps { self.bake_fps = v.clamp(10, 120); }
        if let Some(v) = p.mp4_res {
            if let Some(&r) = Mp4Resolution::ALL.get(v) { self.mp4_res = r; }
        }
        if let Some(v) = p.baked_playing { self.baked_playing = v; }
        if let Some(v) = p.baked_loop { self.baked_loop = v; }
        if let Some(v) = p.baked_speed { self.baked_speed = v.clamp(0.1, 4.0); }
        if let Some(v) = p.tl_speed { self.tl_speed = v.clamp(0.1, 4.0); }
        if rebuild { self.rebuild_staging_world(); }
        self.bump();
    }

    fn invalidate_renders(&mut self) {
        self.last_key_2d = None;
        self.last_key_3d = None;
        self.last_key_baked = None;
    }

    pub fn set_sim_dimension(&mut self, dim: SimDimension) {
        if self.sim_dim == dim && self.phase != SimPhase::Baked {
            return;
        }
        self.cancel_bake_job();
        self.sim_dim = dim;
        self.phase = SimPhase::Staging;
        self.paused = false;
        self.tl_playing = false;
        self.canvas_drag = None;
        self.invalidate_renders();
        self.pinned_probe_2d = None;
        self.pinned_probe_3d = None;
        self.last_laser_2d = None;
        self.last_laser_3d = None;
        self.last_grav_2d = None;
        self.last_grav_3d = None;
        self.rebuild_staging_world();
        if self.is_3d() {
            self.cam3d.apply_preset(ViewPreset3D::Iso34);
            self.cam3d.fit_world(&self.world3d);
            self.set_toast(format!(
                "Switched to 3D Volumetric Mode ({} pts, dx={:.2} cm)",
                self.world3d.len(),
                self.world3d.dx
            ));
        } else {
            self.set_toast(format!("Switched to 2D Continuum Mode ({} pts)", self.world.len()));
        }
        self.bump();
    }

    pub fn apply_view_preset_3d(&mut self, idx: usize) {
        if let Some(&vp) = ViewPreset3D::ALL.get(idx) {
            self.cam3d.apply_preset(vp);
            if vp == ViewPreset3D::Cutaway34 {
                self.cutaway_3d = true;
                self.cutaway_z = 0.0;
                self.bump();
            }
        }
    }

    pub fn load_preset(&mut self, idx: usize) {
        let Some(&preset) = ScenarioPreset::ALL.get(idx) else { return; };
        self.cancel_bake_job();
        let next_scene = preset_to_scene(preset);
        if self.scene != next_scene {
            let snap = self.snapshot();
            self.push_undo(snap);
        }
        self.preset = preset;
        self.scene = next_scene;
        self.phase = SimPhase::Staging;
        self.tab = WorkspaceTab::Simulation;
        self.paused = false;
        self.tl_playing = false;
        self.canvas_drag = None;
        self.pending_drag_undo = None;
        self.gauges.clear();
        self.caliper_line = None;
        self.remnant_report = None;
        self.selection = if !self.scene.projectiles.is_empty() {
            Some(SceneSelection::Projectile(0))
        } else if !self.scene.targets.is_empty() {
            Some(SceneSelection::Target(0))
        } else {
            None
        };
        self.rebuild_staging_world();
        if self.is_3d() {
            self.cam3d.apply_preset(ViewPreset3D::Iso34);
            self.cam3d.fit_world(&self.world3d);
        }
        match preset {
            ScenarioPreset::PlanetaryImpact | ScenarioPreset::IcyCometCollision => {
                self.cam = Camera2D { center: Vec2::new(2.0, 0.0), zoom: 11.5 };
            }
            ScenarioPreset::RocheLimitRingFormation
            | ScenarioPreset::BinaryPlanetInspiral
            | ScenarioPreset::GravitySlingshotOrbits => {
                self.cam = Camera2D { center: Vec2::ZERO, zoom: 8.5 };
            }
            ScenarioPreset::OceanMoonHyperImpact => {
                self.cam = Camera2D { center: Vec2::new(1.0, 0.0), zoom: 9.5 };
            }
            ScenarioPreset::KineticRodBunkerBuster
            | ScenarioPreset::EfpVsSpacedArmor
            | ScenarioPreset::OctolFragDemolition => {
                self.cam = Camera2D { center: Vec2::new(8.0, 0.0), zoom: 11.5 };
            }
            ScenarioPreset::EmptySpace => {
                self.cam = Camera2D { center: Vec2::ZERO, zoom: 12.5 };
            }
            _ => {
                self.cam = Camera2D { center: Vec2::new(2.0, 0.0), zoom: 12.5 };
            }
        }
        self.bump();
    }

    pub fn transport(&mut self, action: &str) {
        match action {
            "play_toggle" => {
                self.cancel_bake_job();
                match self.phase {
                    SimPhase::Baked => self.baked_playing = !self.baked_playing,
                    SimPhase::Staging => {
                        if self.active_world_len() > 0 {
                            self.rebuild_staging_world();
                            self.phase = SimPhase::Running;
                            self.paused = false;
                            self.tl_playing = false;
                            self.prev_detonated_count = if self.is_3d() {
                                self.world3d.detonated_count
                            } else {
                                self.world.detonated_count
                            };
                            self.slowmo_timer = 0.0;
                            self.substep_accum = 0.0;
                            self.tab = WorkspaceTab::Simulation;
                        }
                    }
                    SimPhase::Running => {
                        self.tl_playing = false;
                        self.paused = !self.paused;
                    }
                }
            }
            "step" => {
                if self.phase == SimPhase::Baked {
                    self.step_baked(1);
                    return;
                }
                self.tl_playing = false;
                if self.phase == SimPhase::Staging {
                    self.phase = SimPhase::Running;
                }
                let dt = self.active_cfl_dt();
                self.advance_physics_steps(1, dt);
                self.paused = true;
            }
            "edit" => {
                if self.phase == SimPhase::Baked {
                    self.exit_baked_playback();
                } else {
                    self.reset_to_staging();
                }
            }
            "clear" => self.clear_scene(),
            "fit" => self.fit_camera_to_world(),
            "detonate" => self.command_detonate_now(false),
            "detonate_cursor" => self.command_detonate_now(true),
            "pin_probe" => self.toggle_pin_probe(),
            "clear_caliper" => self.caliper_line = None,
            "clear_gauges" => self.gauges.clear(),
            "remnants" => {
                self.remnant_report = Some(analyze_remnant_clusters(&self.world));
            }
            "undo" => self.undo_active(),
            "redo" => self.redo_active(),
            "delete_selected" => self.delete_selected(),
            "bake" => self.start_bake(false),
            "bake_mp4" => self.start_bake(true),
            "cancel_bake" => {
                self.cancel_bake_job();
                self.set_toast("Bake cancelled");
            }
            "open_baked" => {
                if self.baked_anim.is_some() {
                    self.phase = SimPhase::Baked;
                    self.tl_playing = false;
                    self.canvas_drag = None;
                    self.last_key_baked = None;
                    self.tab = WorkspaceTab::Simulation;
                }
            }
            "exit_baked" => self.exit_baked_playback(),
            "export_png" => self.export_png_now(),
            "export_csv" => self.export_csv_now(),
            "toggle_gif" => self.toggle_or_save_gif_now(),
            "replay_gif" => self.export_replay_gif_now(),
            "export_mp4" => self.export_baked_mp4_now(),
            "save_rplay" => self.save_baked_rplay_now(),
            "export_html" => self.export_movable_html_now(),
            "tl_play_toggle" => {
                if self.phase == SimPhase::Running {
                    let (len, active) = self.active_timeline_info();
                    if len > 1 {
                        if self.tl_playing {
                            self.tl_playing = false;
                        } else {
                            self.paused = true;
                            let cur = active.unwrap_or(len - 1);
                            if cur >= len - 1 {
                                self.scrub_timeline_internal(0);
                                self.tl_play_f = 0.0;
                            } else {
                                self.tl_play_f = cur as f32;
                            }
                            self.tl_playing = true;
                            self.last_frame_instant = Instant::now();
                        }
                    } else {
                        self.tl_playing = false;
                    }
                }
            }
            "tl_resume" => {
                self.tl_playing = false;
                if self.is_3d() {
                    self.timeline3d.commit_branch(&mut self.world3d);
                } else {
                    self.timeline.commit_branch(&mut self.world);
                }
                self.paused = false;
            }
            _ => {}
        }
        self.bump();
    }

    fn active_timeline_info(&self) -> (usize, Option<usize>) {
        if self.is_3d() {
            (self.timeline3d.keyframes.len(), self.timeline3d.active_index)
        } else {
            (self.timeline.keyframes.len(), self.timeline.active_index)
        }
    }

    fn scrub_timeline_internal(&mut self, idx: usize) {
        if self.is_3d() && !self.timeline3d.keyframes.is_empty() {
            let t = idx.min(self.timeline3d.keyframes.len() - 1);
            self.timeline3d.scrub_to(t, &mut self.world3d);
        } else if !self.is_3d() && !self.timeline.keyframes.is_empty() {
            let t = idx.min(self.timeline.keyframes.len() - 1);
            self.timeline.scrub_to(t, &mut self.world);
        }
    }

    fn advance_timeline_replay(&mut self, wall_dt: f32) {
        let (len, active) = self.active_timeline_info();
        if len <= 1 {
            self.tl_playing = false;
            return;
        }
        self.tl_play_f += wall_dt * 12.0 * self.tl_speed;
        let target = (self.tl_play_f.floor() as usize).min(len - 1);
        if active != Some(target) {
            self.scrub_timeline_internal(target);
        }
        if target >= len - 1 {
            self.tl_play_f = (len - 1) as f32;
            self.tl_playing = false;
        }
    }

    pub fn scrub_timeline(&mut self, idx: usize) {
        self.paused = true;
        self.tl_playing = false;
        self.scrub_timeline_internal(idx);
    }

    pub fn step_timeline(&mut self, delta: i32) {
        if self.phase == SimPhase::Baked {
            self.step_baked(delta);
            return;
        }
        if self.phase != SimPhase::Running {
            return;
        }
        let (len, active) = self.active_timeline_info();
        if len > 0 {
            let cur = active.unwrap_or(len - 1);
            let next = (cur as isize + delta as isize).clamp(0, len as isize - 1) as usize;
            self.scrub_timeline(next);
        }
    }

    pub fn scrub_baked(&mut self, idx: usize) {
        if let Some(anim) = &self.baked_anim {
            if !anim.frames.is_empty() {
                self.baked_frame_f = idx.min(anim.frames.len() - 1) as f32;
                self.baked_playing = false;
            }
        }
    }

    fn step_baked(&mut self, delta: i32) {
        if let Some(anim) = &self.baked_anim {
            if !anim.frames.is_empty() {
                self.baked_playing = false;
                let cur = self.baked_frame_f.floor() as isize;
                self.baked_frame_f =
                    (cur + delta as isize).clamp(0, anim.frames.len() as isize - 1) as f32;
            }
        }
    }

    pub fn save_scene(&mut self, name: &str) {
        let trimmed = name.trim();
        let label = if trimmed.is_empty() { "Custom_Scene" } else { trimmed };
        match save_scene_to_disk(label, &self.scene) {
            Ok(path) => {
                self.saved_scenes = list_saved_scenes();
                self.set_toast(format!("Saved scene: {}", path.display()));
                self.bump();
            }
            Err(e) => self.set_toast(format!("Scene save failed: {e}")),
        }
    }

    pub fn load_saved_scene(&mut self, idx: usize) {
        let Some((name, scene)) = self.saved_scenes.get(idx).cloned() else { return; };
        self.cancel_bake_job();
        let snap = self.snapshot();
        self.push_undo(snap);
        self.scene = scene;
        self.phase = SimPhase::Staging;
        self.paused = false;
        self.selection = None;
        self.rebuild_staging_world();
        self.fit_camera_to_world();
        self.set_toast(format!("Loaded scene '{name}'"));
        self.bump();
    }

    pub fn load_saved_rplay(&mut self, idx: usize) {
        let Some((_, path)) = self.saved_rplays.get(idx).cloned() else { return; };
        self.cancel_bake_job();
        match load_baked_rplay(&path) {
            Ok(anim) => {
                let n = anim.frames.len();
                let mem = anim.approx_mem_mb();
                let tag = if anim.is_3d { "3D" } else { "2D" };
                let name = anim.name.clone();
                self.set_baked_animation(anim, true);
                self.fit_camera_to_baked();
                self.set_toast(format!("Loaded {tag} replay '{name}' ({n}f, {mem:.1} MB)"));
                self.bump();
            }
            Err(e) => self.set_toast(format!("Load .rplay failed: {e}")),
        }
    }

    pub fn select_object(&mut self, sel: Option<SelectionDto>) {
        self.selection = sel.map(|s| match s {
            SelectionDto::Target(i) => SceneSelection::Target(i),
            SelectionDto::Projectile(i) => SceneSelection::Projectile(i),
        });
        self.bump();
    }

    pub fn update_target_template(&mut self, dto: TargetDto) {
        let tpl = self.current_target_tpl_mut();
        apply_target_dto(tpl, &dto);
        self.bump();
    }

    pub fn add_target_from_template(&mut self) {
        let snap = self.snapshot();
        self.push_undo(snap);
        let spec = self.current_target_tpl().clone();
        let idx = self.scene.targets.len();
        self.scene.targets.push(spec);
        self.selection = Some(SceneSelection::Target(idx));
        if self.phase == SimPhase::Staging {
            self.rebuild_staging_world();
        } else {
            self.scene.targets[idx].spawn_into(&mut self.world);
            if self.is_3d() {
                self.world3d = build_world_3d_from_scene(&self.scene, self.resolution.dx_3d());
            }
        }
        self.bump();
    }

    pub fn update_scene_target(&mut self, idx: usize, dto: TargetDto) {
        if idx >= self.scene.targets.len() { return; }
        let snap = self.snapshot();
        apply_target_dto(&mut self.scene.targets[idx], &dto);
        if snap.scene != self.scene {
            self.push_undo(snap);
            if self.phase == SimPhase::Staging {
                self.rebuild_staging_world();
            }
        }
        self.bump();
    }

    pub fn duplicate_target(&mut self, idx: usize) {
        let Some(mut spec) = self.scene.targets.get(idx).cloned() else { return; };
        let snap = self.snapshot();
        self.push_undo(snap);
        spec.pos += Vec2::new(6.0, -4.0);
        let new_i = self.scene.targets.len();
        self.scene.targets.push(spec);
        self.selection = Some(SceneSelection::Target(new_i));
        if self.phase == SimPhase::Staging { self.rebuild_staging_world(); }
        self.bump();
    }

    pub fn delete_target(&mut self, idx: usize) {
        if idx >= self.scene.targets.len() { return; }
        let snap = self.snapshot();
        self.push_undo(snap);
        self.scene.targets.remove(idx);
        self.selection = None;
        if self.phase == SimPhase::Staging { self.rebuild_staging_world(); }
        self.bump();
    }

    pub fn update_proj_template(&mut self, dto: ProjectileDto) {
        let prev_shape = self.proj_tpl.shape;
        let next_shape = ProjectileShape::from_code(&dto.shape).unwrap_or(prev_shape);
        let mat = MaterialId::from_index(dto.mat as usize);
        if next_shape != prev_shape {
            let pos = Vec2::new(dto.x, dto.y);
            if next_shape == ProjectileShape::CustomBlueprint {
                let bp = self.proj_cad.bp.clone();
                self.proj_tpl = ProjectileSpec::from_blueprint(pos, dto.speed_kms, dto.angle_deg, bp);
            } else {
                self.proj_tpl = ProjectileSpec::default_with_shape(next_shape, pos, mat);
            }
        } else {
            apply_proj_dto(&mut self.proj_tpl, &dto);
        }
        self.bump();
    }

    pub fn add_proj_from_template(&mut self) {
        let snap = self.snapshot();
        self.push_undo(snap);
        let spec = self.proj_tpl.clone();
        let idx = self.scene.projectiles.len();
        self.scene.projectiles.push(spec.clone());
        self.selection = Some(SceneSelection::Projectile(idx));
        if self.phase == SimPhase::Staging {
            self.rebuild_staging_world();
        } else if self.is_3d() {
            spawn_projectile_3d(&mut self.world3d, &spec, 0.0);
        } else {
            spec.spawn_into(&mut self.world);
        }
        self.bump();
    }

    pub fn update_scene_proj(&mut self, idx: usize, dto: ProjectileDto) {
        if idx >= self.scene.projectiles.len() { return; }
        let snap = self.snapshot();
        apply_proj_dto(&mut self.scene.projectiles[idx], &dto);
        if snap.scene != self.scene {
            self.push_undo(snap);
            if self.phase == SimPhase::Staging {
                self.rebuild_staging_world();
            }
        }
        self.bump();
    }

    pub fn delete_proj(&mut self, idx: usize) {
        if idx >= self.scene.projectiles.len() { return; }
        let snap = self.snapshot();
        self.push_undo(snap);
        self.scene.projectiles.remove(idx);
        self.selection = None;
        if self.phase == SimPhase::Staging { self.rebuild_staging_world(); }
        self.bump();
    }

    pub fn set_orbit_velocity(&mut self, is_proj: bool, idx: usize, retrograde: bool, factor: f32) {
        let snap = self.snapshot();
        let prev_grav = self.scene.self_gravity;
        self.scene.self_gravity = true;
        let res = if is_proj {
            self.scene.compute_orbit_velocity(idx, retrograde, factor)
        } else if let Some(t) = self.scene.targets.get(idx) {
            let mut probe_scene = self.scene.clone();
            probe_scene.targets.remove(idx);
            probe_scene.projectiles.push(ProjectileSpec::default_with_shape(
                ProjectileShape::Sphere,
                t.pos,
                MaterialId::BasaltRock,
            ));
            let p_idx = probe_scene.projectiles.len() - 1;
            probe_scene.compute_orbit_velocity(p_idx, retrograde, factor)
        } else {
            None
        };
        if let Some((speed_kms, angle_deg)) = res {
            self.push_undo(snap);
            if is_proj {
                self.scene.projectiles[idx].speed_kms = speed_kms;
                self.scene.projectiles[idx].angle_deg = angle_deg;
            } else {
                self.scene.targets[idx].set_speed_and_angle(speed_kms, angle_deg);
            }
            if self.phase == SimPhase::Staging {
                self.rebuild_staging_world();
            }
            self.set_toast(format!("Applied orbit ({speed_kms:.2} km/s @ {angle_deg:.1}°)"));
            self.bump();
        } else {
            self.scene.self_gravity = prev_grav;
            self.set_toast("Place a massive primary body first to compute orbit");
        }
    }

    pub fn cad_grid(&self, kind: &str) -> Vec<u8> {
        if kind == "target" {
            self.target_cad.grid_bytes()
        } else {
            self.proj_cad.grid_bytes()
        }
    }

    pub fn cad_pick(&self, kind: &str, x: i32, y: i32) -> Option<u8> {
        let ed = if kind == "target" { &self.target_cad } else { &self.proj_cad };
        ed.bp.get(x, y).map(|m| m as u8)
    }

    pub fn cad_op(&mut self, kind: &str, op: CadOp) {
        let is_target = kind == "target";
        let sym_of = |i: usize| SymmetryMode::ALL.get(i).copied().unwrap_or(SymmetryMode::None);
        let mat_of = |m: Option<u8>| m.map(|v| MaterialId::from_index(v as usize));

        if let CadOp::Deploy { speed_kms, angle_deg, set_template_only } = op {
            if is_target {
                let bp = self.target_cad.bp.clone();
                if bp.filled_count() == 0 {
                    self.set_toast("Paint cells on the target canvas first");
                    return;
                }
                let snap = self.snapshot();
                self.push_undo(snap);
                let idx = self.scene.targets.len();
                let spec = TargetSpec::from_blueprint(Vec2::new(10.0, 0.0), bp);
                self.scene.targets.push(spec);
                self.selection = Some(SceneSelection::Target(idx));
                self.phase = SimPhase::Staging;
                self.tab = WorkspaceTab::Simulation;
                self.rebuild_staging_world();
                self.set_toast("Placed target blueprint in staging scene");
            } else {
                let bp = self.proj_cad.bp.clone();
                if bp.filled_count() == 0 {
                    self.set_toast("Paint cells on the projectile canvas first");
                    return;
                }
                let spec = ProjectileSpec::from_blueprint(Vec2::new(-16.0, 0.0), speed_kms, angle_deg, bp);
                self.proj_tpl = spec.clone();
                if !set_template_only {
                    let snap = self.snapshot();
                    self.push_undo(snap);
                    let idx = self.scene.projectiles.len();
                    self.scene.projectiles.push(spec);
                    self.selection = Some(SceneSelection::Projectile(idx));
                    self.phase = SimPhase::Staging;
                    self.tab = WorkspaceTab::Simulation;
                    self.rebuild_staging_world();
                    self.set_toast("Added projectile blueprint to staging scene");
                } else {
                    self.set_toast("Set blueprint as active right-drag projectile");
                }
            }
            self.invalidate_renders();
            self.bump();
            return;
        }

        let ed = if is_target { &mut self.target_cad } else { &mut self.proj_cad };
        let mut toast_msg: Option<String> = None;
        match op {
            CadOp::BeginUndo => ed.push_undo(),
            CadOp::Disk { x, y, radius, mat, sym } => {
                ed.bp.paint_disk(x, y, radius, mat_of(mat), sym_of(sym));
            }
            CadOp::Line { x0, y0, x1, y1, radius, mat, sym } => {
                ed.push_undo();
                ed.bp.paint_line((x0, y0), (x1, y1), radius, mat_of(mat), sym_of(sym));
            }
            CadOp::Rect { x0, y0, x1, y1, filled, thickness, mat, sym } => {
                ed.push_undo();
                ed.bp.paint_rect((x0, y0), (x1, y1), filled, thickness, mat_of(mat), sym_of(sym));
            }
            CadOp::Ellipse { x0, y0, x1, y1, filled, thickness, mat, sym } => {
                ed.push_undo();
                ed.bp.paint_ellipse((x0, y0), (x1, y1), filled, thickness, mat_of(mat), sym_of(sym));
            }
            CadOp::Wedge { x0, y0, x1, y1, filled, thickness, mat, sym } => {
                ed.push_undo();
                ed.bp.paint_wedge((x0, y0), (x1, y1), filled, thickness, mat_of(mat), sym_of(sym));
            }
            CadOp::Fill { x, y, mat } => {
                ed.push_undo();
                ed.bp.flood_fill(x, y, mat_of(mat));
            }
            CadOp::Clear => { ed.push_undo(); ed.bp.clear(); }
            CadOp::Resize { width, height } => { ed.push_undo(); ed.bp.resize_centered(width, height); }
            CadOp::FlipH => { ed.push_undo(); ed.bp.flip_horizontal(); }
            CadOp::FlipV => { ed.push_undo(); ed.bp.flip_vertical(); }
            CadOp::RotateCw => { ed.push_undo(); ed.bp.rotate_cw_90(); }
            CadOp::Center => { ed.push_undo(); ed.bp.auto_center(); }
            CadOp::Crop => { ed.push_undo(); ed.bp.auto_crop(4); }
            CadOp::Undo => ed.undo(),
            CadOp::Redo => ed.redo(),
            CadOp::SetName { name } => ed.bp.name = name,
            CadOp::LoadBuiltin { idx } => {
                ed.push_undo();
                if is_target {
                    if let Some(&b) = BuiltinTargetBp::ALL.get(idx) {
                        ed.bp = b.build();
                        toast_msg = Some(format!("Loaded template '{}'", ed.bp.name));
                    }
                } else if let Some(&b) = BuiltinProjectileBp::ALL.get(idx) {
                    ed.bp = b.build();
                    toast_msg = Some(format!("Loaded template '{}'", ed.bp.name));
                }
            }
            CadOp::Save { name } => {
                if !name.trim().is_empty() {
                    ed.bp.name = name.trim().to_string();
                }
                match save_blueprint_to_disk(ed.subfolder, &ed.bp) {
                    Ok(path) => {
                        ed.saved = list_saved_blueprints(ed.subfolder);
                        toast_msg = Some(format!("Saved blueprint: {}", path.display()));
                    }
                    Err(e) => toast_msg = Some(format!("Blueprint save failed: {e}")),
                }
            }
            CadOp::LoadSaved { idx } => {
                if let Some(bp) = ed.saved.get(idx).cloned() {
                    ed.push_undo();
                    toast_msg = Some(format!("Loaded blueprint '{}'", bp.name));
                    ed.bp = bp;
                }
            }
            CadOp::Deploy { .. } => unreachable!(),
        }
        if let Some(msg) = toast_msg {
            self.set_toast(msg);
        }
        self.bump();
    }

    // ------------------------------------------------------------------------
    // VIEWPORT POINTER & WHEEL INPUT
    // ------------------------------------------------------------------------

    pub fn wheel_zoom(&mut self, x: f32, y: f32, w: f32, h: f32, delta_y: f32) {
        let vp_w = w.max(64.0);
        let vp_h = h.max(64.0);
        self.vp_w = vp_w;
        self.vp_h = vp_h;
        let mode_3d = if self.phase == SimPhase::Baked {
            self.baked_anim.as_ref().is_some_and(|a| a.is_3d)
        } else {
            self.is_3d()
        };
        if mode_3d {
            let factor = (delta_y * 0.0018).exp();
            self.cam3d.distance = (self.cam3d.distance * factor).clamp(10.0, 680.0);
        } else {
            let factor = (-delta_y * 0.0018).exp();
            let local = Vec2::new(x, y);
            let before = self.cam.screen_to_world(local, vp_w, vp_h);
            self.cam.zoom = (self.cam.zoom * factor).clamp(0.20, 180.0);
            let after = self.cam.screen_to_world(local, vp_w, vp_h);
            self.cam.center += before - after;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn pointer_down(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        button: u8,
        shift: bool,
        alt: bool,
    ) {
        let vp_w = w.max(64.0);
        let vp_h = h.max(64.0);
        self.vp_w = vp_w;
        self.vp_h = vp_h;
        let local = Vec2::new(x, y);
        self.hover_local = Some(local);
        if button == 0 {
            self.pointer_held_left = true;
        }

        if self.phase == SimPhase::Baked {
            let is_3d = self.baked_anim.as_ref().is_some_and(|a| a.is_3d);
            self.canvas_drag = Some(if is_3d {
                if button != 0 || shift {
                    CanvasDrag::Pan3D { last: local }
                } else {
                    CanvasDrag::Orbit3D { last: local }
                }
            } else {
                CanvasDrag::PanCamera { last: local }
            });
            return;
        }

        if self.is_3d() {
            let plane_z = if self.cutaway_3d { self.cutaway_z } else { 0.0 };
            let world_p = self.cam3d.screen_to_plane_z(local, vp_w, vp_h, plane_z);
            let (ray_o, ray_d) = self.cam3d.ray_from_screen(local, vp_w, vp_h);
            self.hover_world_3d = Some(world_p);
            if button == 1 {
                self.canvas_drag = Some(CanvasDrag::Pan3D { last: local });
            } else if button == 2 {
                self.canvas_drag = Some(CanvasDrag::CreateProjectile3D { start: world_p });
            } else if button == 0 && self.active_tool != ActiveTool::Interact {
                if self.phase == SimPhase::Staging {
                    self.phase = SimPhase::Running;
                    self.paused = matches!(self.active_tool, ActiveTool::Brush | ActiveTool::Erase);
                    self.prev_detonated_count = self.world3d.detonated_count;
                    self.bump();
                }
                match self.active_tool {
                    ActiveTool::Brush => {
                        let bid = self.world3d.alloc_body_id();
                        self.canvas_drag = Some(CanvasDrag::UseToolBrush { body_id: bid });
                        self.apply_live_tool_3d(world_p, ray_o, ray_d);
                    }
                    ActiveTool::Erase => {
                        self.canvas_drag = Some(CanvasDrag::UseToolErase);
                        self.apply_live_tool_3d(world_p, ray_o, ray_d);
                    }
                    ActiveTool::Laser => {
                        self.canvas_drag = Some(CanvasDrag::UseToolLaser);
                        self.apply_live_tool_3d(world_p, ray_o, ray_d);
                    }
                    ActiveTool::Gravity => {
                        self.canvas_drag = Some(CanvasDrag::UseToolGravity { repel: shift });
                        self.apply_live_tool_3d(world_p, ray_o, ray_d);
                    }
                    ActiveTool::Blast => {
                        self.timeline3d.commit_branch(&mut self.world3d);
                        let hit = self.world3d.trigger_shock_blast(
                            world_p,
                            self.blast_radius,
                            self.blast_vel,
                            4800.0,
                        );
                        self.paused = false;
                        if hit > 0 && self.auto_slowmo {
                            self.slowmo_timer = 0.45;
                        }
                    }
                    ActiveTool::Interact => {}
                }
            } else if button == 0 {
                self.canvas_drag = Some(if shift {
                    CanvasDrag::Pan3D { last: local }
                } else {
                    CanvasDrag::Orbit3D { last: local }
                });
            }
            return;
        }

        // 2D mode
        let world_p = self.cam.screen_to_world(local, vp_w, vp_h);
        self.hover_world_2d = Some(world_p);
        if button == 1 {
            self.canvas_drag = Some(CanvasDrag::PanCamera { last: local });
            return;
        }
        if button == 2 {
            self.canvas_drag = Some(CanvasDrag::CreateProjectile { start: world_p });
            return;
        }
        if button != 0 {
            return;
        }
        if alt {
            if let Some(msg) = self.gauges.toggle_or_pin_at(&self.world, world_p) {
                self.set_toast(msg);
                self.bump();
            }
            return;
        }
        if self.caliper_mode {
            self.caliper_line = Some((world_p, world_p));
            self.canvas_drag = Some(CanvasDrag::MeasureCaliper);
            self.bump();
            return;
        }
        if self.active_tool != ActiveTool::Interact {
            if self.phase == SimPhase::Staging {
                self.phase = SimPhase::Running;
                self.paused = matches!(self.active_tool, ActiveTool::Brush | ActiveTool::Erase);
                self.prev_detonated_count = self.world.detonated_count;
                self.bump();
            }
            match self.active_tool {
                ActiveTool::Brush => {
                    let bid = self.world.alloc_body_id();
                    self.canvas_drag = Some(CanvasDrag::UseToolBrush { body_id: bid });
                    self.apply_live_tool_2d(world_p);
                }
                ActiveTool::Erase => {
                    self.canvas_drag = Some(CanvasDrag::UseToolErase);
                    self.apply_live_tool_2d(world_p);
                }
                ActiveTool::Laser => {
                    self.canvas_drag = Some(CanvasDrag::UseToolLaser);
                    self.apply_live_tool_2d(world_p);
                }
                ActiveTool::Gravity => {
                    self.canvas_drag = Some(CanvasDrag::UseToolGravity { repel: shift });
                    self.apply_live_tool_2d(world_p);
                }
                ActiveTool::Blast => {
                    self.timeline.commit_branch(&mut self.world);
                    let hit = self.world.trigger_shock_blast(
                        world_p,
                        self.blast_radius,
                        self.blast_vel,
                        4800.0,
                    );
                    self.paused = false;
                    if hit > 0 && self.auto_slowmo {
                        self.slowmo_timer = 0.45;
                    }
                    self.gauges.record_now(&self.world);
                }
                ActiveTool::Interact => {}
            }
            return;
        }
        if self.phase == SimPhase::Staging {
            let tol = (14.0 / self.cam.zoom).max(2.2);
            let mut picked = None;
            for (i, p) in self.scene.projectiles.iter().enumerate() {
                if (world_p - velocity_handle_world(p.pos, p.vel_cm_per_us())).length() <= tol {
                    picked = Some(SceneSelection::Projectile(i));
                    break;
                }
            }
            if picked.is_none() {
                for (i, t) in self.scene.targets.iter().enumerate() {
                    if t.vel.length_squared() > 1e-10
                        && (world_p - velocity_handle_world(t.pos, t.vel)).length() <= tol
                    {
                        picked = Some(SceneSelection::Target(i));
                        break;
                    }
                }
            }
            if let Some(sel) = picked {
                self.pending_drag_undo = Some(self.snapshot());
                self.selection = Some(sel);
                self.canvas_drag = Some(CanvasDrag::AimVelocity { sel });
                self.bump();
            } else if let Some((sel, obj_pos)) = self.hit_test_scene(world_p) {
                self.pending_drag_undo = Some(self.snapshot());
                self.selection = Some(sel);
                self.canvas_drag = Some(CanvasDrag::MoveObject { sel, grab_offset: obj_pos - world_p });
                self.bump();
            } else {
                self.canvas_drag = Some(match self.tab {
                    WorkspaceTab::Targets => CanvasDrag::CreateTargetShape {
                        shape: self.target_shape,
                        start: world_p,
                    },
                    WorkspaceTab::Projectiles => CanvasDrag::CreateProjectile { start: world_p },
                    WorkspaceTab::Simulation => CanvasDrag::PanCamera { last: local },
                });
            }
        } else {
            self.canvas_drag = Some(CanvasDrag::PanCamera { last: local });
        }
    }

    pub fn pointer_move(&mut self, x: f32, y: f32, w: f32, h: f32, shift: bool) {
        let vp_w = w.max(64.0);
        let vp_h = h.max(64.0);
        self.vp_w = vp_w;
        self.vp_h = vp_h;
        let local = Vec2::new(x, y);
        self.hover_local = Some(local);
        let plane_z = if self.cutaway_3d { self.cutaway_z } else { 0.0 };
        if self.is_3d() {
            self.hover_world_3d = Some(self.cam3d.screen_to_plane_z(local, vp_w, vp_h, plane_z));
        } else {
            self.hover_world_2d = Some(self.cam.screen_to_world(local, vp_w, vp_h));
        }

        match self.canvas_drag {
            Some(CanvasDrag::PanCamera { last }) => {
                let d = local - last;
                self.cam.center.x -= d.x / self.cam.zoom;
                self.cam.center.y += d.y / self.cam.zoom;
                self.canvas_drag = Some(CanvasDrag::PanCamera { last: local });
            }
            Some(CanvasDrag::Orbit3D { last }) => {
                let d = local - last;
                self.cam3d.yaw -= d.x * 0.0085;
                self.cam3d.pitch = (self.cam3d.pitch + d.y * 0.0075).clamp(-1.48, 1.48);
                self.canvas_drag = Some(CanvasDrag::Orbit3D { last: local });
            }
            Some(CanvasDrag::Pan3D { last }) => {
                let d = local - last;
                let (_, right, up, _) = self.cam3d.basis();
                let scale = self.cam3d.distance / self.cam3d.focal_px(vp_h).max(1.0);
                self.cam3d.target -= right * (d.x * scale);
                self.cam3d.target += up * (d.y * scale);
                self.canvas_drag = Some(CanvasDrag::Pan3D { last: local });
            }
            Some(CanvasDrag::MoveObject { sel, grab_offset }) => {
                let wp = self.cam.screen_to_world(local, vp_w, vp_h) + grab_offset;
                match sel {
                    SceneSelection::Target(i) if i < self.scene.targets.len() => {
                        self.scene.targets[i].pos = wp;
                    }
                    SceneSelection::Projectile(i) if i < self.scene.projectiles.len() => {
                        self.scene.projectiles[i].pos = wp;
                    }
                    _ => {}
                }
                self.rebuild_staging_world();
            }
            Some(CanvasDrag::AimVelocity { sel }) => {
                let wp = self.cam.screen_to_world(local, vp_w, vp_h);
                match sel {
                    SceneSelection::Projectile(i) if i < self.scene.projectiles.len() => {
                        let d = wp - self.scene.projectiles[i].pos;
                        let speed_kms = ((d.length() - 4.5).max(0.0) / 2.2).powf(1.0 / 0.65).clamp(0.0, 100.0);
                        let ang = d.y.atan2(d.x).to_degrees();
                        self.scene.projectiles[i].speed_kms = speed_kms;
                        self.scene.projectiles[i].angle_deg = ang;
                    }
                    SceneSelection::Target(i) if i < self.scene.targets.len() => {
                        let d = wp - self.scene.targets[i].pos;
                        let speed_kms = ((d.length() - 4.5).max(0.0) / 2.2).powf(1.0 / 0.65).clamp(0.0, 100.0);
                        let ang = d.y.atan2(d.x).to_degrees();
                        self.scene.targets[i].set_speed_and_angle(speed_kms, ang);
                    }
                    _ => {}
                }
                self.rebuild_staging_world();
                self.bump();
            }
            Some(CanvasDrag::MeasureCaliper) => {
                let wp = self.cam.screen_to_world(local, vp_w, vp_h);
                if let Some((a, _)) = self.caliper_line {
                    self.caliper_line = Some((a, wp));
                }
            }
            Some(CanvasDrag::UseToolGravity { .. }) => {
                self.canvas_drag = Some(CanvasDrag::UseToolGravity { repel: shift });
            }
            _ => {}
        }
    }

    pub fn pointer_up(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let vp_w = w.max(64.0);
        let vp_h = h.max(64.0);
        let local = Vec2::new(x, y);
        self.pointer_held_left = false;
        let drag = self.canvas_drag.take();
        self.last_grav_2d = None;
        self.last_grav_3d = None;

        if let Some(pre) = self.pending_drag_undo.take() {
            if pre.scene != self.scene {
                self.push_undo(pre);
            }
            self.bump();
        }
        match drag {
            Some(CanvasDrag::CreateTargetShape { shape, start }) => {
                let end = self.cam.screen_to_world(local, vp_w, vp_h);
                if let Some(spec) = self.build_target_from_drag(shape, start, end) {
                    let snap = self.snapshot();
                    self.push_undo(snap);
                    let idx = self.scene.targets.len();
                    self.scene.targets.push(spec);
                    self.selection = Some(SceneSelection::Target(idx));
                    self.rebuild_staging_world();
                    self.bump();
                }
            }
            Some(CanvasDrag::CreateProjectile { start }) => {
                let end = self.cam.screen_to_world(local, vp_w, vp_h);
                let pull = end - start;
                let mut spec = self.proj_tpl.clone();
                spec.pos = start;
                if pull.length() > 0.6 {
                    spec.set_vel_cm_per_us((pull * 0.024 * self.live_fire_speed_mult).clamp_length_max(10.0));
                }
                if self.phase == SimPhase::Staging {
                    let snap = self.snapshot();
                    self.push_undo(snap);
                    let idx = self.scene.projectiles.len();
                    self.scene.projectiles.push(spec);
                    self.selection = Some(SceneSelection::Projectile(idx));
                    self.rebuild_staging_world();
                    self.bump();
                } else {
                    self.timeline.commit_branch(&mut self.world);
                    spec.spawn_into(&mut self.world);
                }
            }
            Some(CanvasDrag::CreateProjectile3D { start }) => {
                let end = self.cam3d.screen_to_plane_z(local, vp_w, vp_h, start.z);
                let pull2 = Vec2::new(end.x - start.x, end.y - start.y);
                let mut spec = self.proj_tpl.clone();
                spec.pos = Vec2::new(start.x, start.y);
                if pull2.length() > 0.6 {
                    spec.set_vel_cm_per_us((pull2 * 0.024 * self.live_fire_speed_mult).clamp_length_max(10.0));
                }
                if self.phase == SimPhase::Staging {
                    let snap = self.snapshot();
                    self.push_undo(snap);
                    let idx = self.scene.projectiles.len();
                    self.scene.projectiles.push(spec);
                    self.selection = Some(SceneSelection::Projectile(idx));
                    self.rebuild_staging_world();
                    self.bump();
                } else {
                    self.timeline3d.commit_branch(&mut self.world3d);
                    spawn_projectile_3d(&mut self.world3d, &spec, start.z);
                }
            }
            _ => {}
        }
    }

    pub fn pointer_leave(&mut self) {
        self.hover_local = None;
        self.hover_world_2d = None;
        self.hover_world_3d = None;
    }

    // ------------------------------------------------------------------------
    // MAIN TICK & BINARY FRAME PACKET
    // ------------------------------------------------------------------------

    pub fn tick_frame(&mut self, width: usize, height: usize, force_render: bool) -> Vec<u8> {
        let now = Instant::now();
        let wall_dt = now.duration_since(self.last_frame_instant).as_secs_f32();
        self.last_frame_instant = now;
        self.wall_dt_last = wall_dt.clamp(0.001, 0.05);
        if wall_dt > 1e-5 && wall_dt < 0.25 {
            self.fps_smooth = 0.90 * self.fps_smooth + 0.10 * (1.0 / wall_dt).min(240.0);
        }

        self.last_laser_2d = None;
        self.last_laser_3d = None;
        if !matches!(self.canvas_drag, Some(CanvasDrag::UseToolGravity { .. })) {
            self.last_grav_2d = None;
            self.last_grav_3d = None;
        }
        if self.pointer_held_left
            && matches!(
                self.canvas_drag,
                Some(
                    CanvasDrag::UseToolBrush { .. }
                        | CanvasDrag::UseToolErase
                        | CanvasDrag::UseToolLaser
                        | CanvasDrag::UseToolGravity { .. }
                )
            )
        {
            if self.is_3d() {
                if let (Some(lp), Some(wp)) = (self.hover_local, self.hover_world_3d) {
                    let (ro, rd) = self.cam3d.ray_from_screen(lp, self.vp_w, self.vp_h);
                    self.apply_live_tool_3d(wp, ro, rd);
                }
            } else if let Some(wp) = self.hover_world_2d {
                self.apply_live_tool_2d(wp);
            }
        }

        if !self.paused && self.slowmo_timer > 0.0 {
            self.slowmo_timer = (self.slowmo_timer - wall_dt).max(0.0);
        }
        if self.bake_job.is_some() {
            self.tick_bake_job();
        }
        if self.phase == SimPhase::Baked {
            self.physics_ms = 0.0;
            if self.baked_playing {
                if let Some(anim) = &self.baked_anim {
                    let n = anim.frames.len();
                    if n > 1 {
                        self.baked_frame_f += self.wall_dt_last * anim.fps as f32 * self.baked_speed;
                        if self.baked_frame_f >= n as f32 {
                            if self.baked_loop {
                                self.baked_frame_f %= n as f32;
                            } else {
                                self.baked_frame_f = (n - 1) as f32;
                                self.baked_playing = false;
                            }
                        }
                    }
                }
            }
        } else if self.phase == SimPhase::Running && !self.paused && self.active_world_len() > 0 {
            let t0 = Instant::now();
            let slowmo_mult = if self.auto_slowmo && self.slowmo_timer > 0.0 { 0.22 } else { 1.0 };
            let eff_scale = (self.time_scale * slowmo_mult).clamp(0.02, 4.0);
            let desired = self.substeps_per_frame as f32 * eff_scale;
            let dt_mult = if desired < 0.35 { (desired / 0.35).clamp(0.25, 1.0) } else { 1.0 };
            self.substep_accum += desired / dt_mult;
            let total_steps = (self.substep_accum.floor() as usize).min(40);
            self.substep_accum = (self.substep_accum - total_steps as f32).clamp(0.0, 1.0);
            self.advance_physics_steps_chunked(total_steps, dt_mult);
            self.physics_ms = 0.85 * self.physics_ms + 0.15 * (t0.elapsed().as_secs_f32() * 1000.0);
        } else if self.phase == SimPhase::Running && self.paused && self.tl_playing {
            self.physics_ms *= 0.9;
            let dt = self.wall_dt_last;
            self.advance_timeline_replay(dt);
        } else {
            self.physics_ms *= 0.9;
        }
        self.update_camera_tracking(wall_dt.min(0.1));

        let vp_w = (width as f32).clamp(64.0, 3840.0);
        let vp_h = (height as f32).clamp(64.0, 2160.0);
        self.vp_w = vp_w;
        self.vp_h = vp_h;
        // Cap software raster + IPC bandwidth cleanly at ~1.05 MP while preserving 1:1 on <=1280x820 windows.
        let area = vp_w * vp_h;
        let render_scale = if area > 1_050_000.0 {
            (1_050_000.0 / area).sqrt()
        } else {
            1.0
        };
        let rw = (vp_w * render_scale).round().clamp(64.0, 2048.0) as usize;
        let rh = (vp_h * render_scale).round().clamp(64.0, 1440.0) as usize;
        let cam_2d_scaled = Camera2D {
            center: self.cam.center,
            zoom: self.cam.zoom * (rw as f32 / vp_w),
        };

        let mut frame_updated = false;
        if !self.is_in_cad() {
            match self.phase {
                SimPhase::Baked => {
                    if let Some(anim) = &self.baked_anim {
                        if !anim.frames.is_empty() {
                            let fi = (self.baked_frame_f.floor() as usize).min(anim.frames.len() - 1);
                            let cam_bits = if anim.is_3d {
                                cam3_bits(&self.cam3d)
                            } else {
                                [cam_2d_scaled.center.x.to_bits(), cam_2d_scaled.center.y.to_bits(), cam_2d_scaled.zoom.to_bits(), 0, 0, 0]
                            };
                            let key = ViewportRenderKeyBaked {
                                anim_id: self.baked_anim_id,
                                frame_idx: fi,
                                is_3d: anim.is_3d,
                                width: rw,
                                height: rh,
                                cam: cam_bits,
                                stars: self.show_starfield,
                                grid: self.show_grid_3d,
                                cut_on: self.cutaway_3d,
                                cut_z: self.cutaway_z.to_bits(),
                            };
                            if force_render || self.last_key_baked != Some(key) {
                                let t_ren = Instant::now();
                                let frame = &anim.frames[fi];
                                if anim.is_3d {
                                    self.baked_canvas.render_3d(
                                        frame,
                                        anim.dx,
                                        &self.cam3d,
                                        rw,
                                        rh,
                                        Render3DOpts {
                                            vis_mode: anim.vis_mode,
                                            show_starfield: self.show_starfield,
                                            show_grid: self.show_grid_3d,
                                            cutaway_enabled: self.cutaway_3d,
                                            cutaway_z: self.cutaway_z,
                                        },
                                    );
                                } else {
                                    self.baked_canvas.render_2d(frame, anim.dx, &cam_2d_scaled, rw, rh, self.show_starfield);
                                }
                                self.render_ms = 0.85 * self.render_ms + 0.15 * (t_ren.elapsed().as_secs_f32() * 1000.0);
                                self.last_key_baked = Some(key);
                                frame_updated = true;
                            }
                        }
                    }
                }
                _ if self.is_3d() => {
                    let key = ViewportRenderKey3D {
                        world_id: self.world3d.world_id,
                        state_epoch: self.world3d.state_epoch,
                        world_len: self.world3d.len(),
                        width: rw,
                        height: rh,
                        cam: cam3_bits(&self.cam3d),
                        vis_idx: Self::vis_index(self.vis_mode),
                        stars: self.show_starfield,
                        grid: self.show_grid_3d,
                        cut_on: self.cutaway_3d,
                        cut_z: self.cutaway_z.to_bits(),
                    };
                    if force_render || self.last_key_3d != Some(key) {
                        let t_ren = Instant::now();
                        self.canvas3d.render(
                            &self.world3d,
                            &self.cam3d,
                            rw,
                            rh,
                            Render3DOpts {
                                vis_mode: self.vis_mode,
                                show_starfield: self.show_starfield,
                                show_grid: self.show_grid_3d,
                                cutaway_enabled: self.cutaway_3d,
                                cutaway_z: self.cutaway_z,
                            },
                        );
                        self.render_ms = 0.85 * self.render_ms + 0.15 * (t_ren.elapsed().as_secs_f32() * 1000.0);
                        if self.gif_recording
                            && self.phase == SimPhase::Running
                            && !self.paused
                            && self.world3d.step_count >= self.last_gif_step + 4
                        {
                            self.gif_frames.push(quantize_rgba_downsampled(&self.canvas3d.pixels, rw, rh, 520));
                            self.last_gif_step = self.world3d.step_count;
                            if self.gif_frames.len() >= 120 {
                                self.toggle_or_save_gif_now();
                            }
                        }
                        self.last_key_3d = Some(key);
                        frame_updated = true;
                    }
                }
                _ => {
                    let trails = self.motion_trails && self.phase == SimPhase::Running && !self.paused;
                    let key = ViewportRenderKey {
                        world_id: self.world.world_id,
                        state_epoch: self.world.state_epoch,
                        world_len: self.world.len(),
                        width: rw,
                        height: rh,
                        cx: cam_2d_scaled.center.x.to_bits(),
                        cy: cam_2d_scaled.center.y.to_bits(),
                        zoom: cam_2d_scaled.zoom.to_bits(),
                        vis_idx: Self::vis_index(self.vis_mode),
                        trails,
                        stars: self.show_starfield,
                    };
                    if force_render || self.last_key_2d != Some(key) {
                        let t_ren = Instant::now();
                        self.canvas.render_with_opts(
                            &self.world,
                            &cam_2d_scaled,
                            rw,
                            rh,
                            self.vis_mode,
                            trails,
                            self.show_starfield,
                        );
                        self.render_ms = 0.85 * self.render_ms + 0.15 * (t_ren.elapsed().as_secs_f32() * 1000.0);
                        if self.gif_recording
                            && self.phase == SimPhase::Running
                            && !self.paused
                            && self.world.step_count >= self.last_gif_step + 4
                        {
                            self.gif_frames.push(quantize_rgba_downsampled(&self.canvas.pixels, rw, rh, 520));
                            self.last_gif_step = self.world.step_count;
                            if self.gif_frames.len() >= 120 {
                                self.toggle_or_save_gif_now();
                            }
                        }
                        self.last_key_2d = Some(key);
                        frame_updated = true;
                    }
                }
            }
        }

        let meta = self.build_frame_meta(vp_w, vp_h);
        let meta_bytes = serde_json::to_vec(&meta).unwrap_or_else(|_| b"{}".to_vec());
        if frame_updated {
            let px: &[Color32] = match self.phase {
                SimPhase::Baked => &self.baked_canvas.pixels,
                _ if self.is_3d() => &self.canvas3d.pixels,
                _ => &self.canvas.pixels,
            };
            encode_frame_packet(rw as u32, rh as u32, &meta_bytes, Some(px))
        } else {
            encode_frame_packet(0, 0, &meta_bytes, None)
        }
    }

    fn build_frame_meta(&mut self, vp_w: f32, vp_h: f32) -> FrameMetaDto {
        let toast = self.status_toast.as_ref().and_then(|(msg, ts)| {
            let age = ts.elapsed().as_secs_f32();
            if age < 4.2 {
                Some(ToastDto {
                    msg: msg.clone(),
                    alpha: ((4.2 - age) / 0.8).clamp(0.0, 1.0),
                })
            } else {
                None
            }
        });
        if toast.is_none() {
            self.status_toast = None;
        }

        let (pts, time_us, baked_idx, baked_len, baked_is_3d, baked_mem_mb, baked_name, baked_fps) =
            if let Some(anim) = &self.baked_anim {
                let len = anim.frames.len();
                let fi = (self.baked_frame_f.floor() as usize).min(len.saturating_sub(1));
                let (bp, bt) = anim.frames.get(fi).map_or((0, 0.0), |f| (f.particles.len(), f.time_us));
                let (p, t) = if self.phase == SimPhase::Baked {
                    (bp, bt)
                } else {
                    (self.active_world_len(), self.active_time_us())
                };
                (p, t, fi, len, anim.is_3d, anim.approx_mem_mb(), anim.name.clone(), anim.fps)
            } else {
                (self.active_world_len(), self.active_time_us(), 0, 0, false, 0.0, String::new(), self.bake_fps)
            };

        let (tl_len, tl_active) = self.active_timeline_info();
        let tl_idx = tl_active.unwrap_or_else(|| tl_len.saturating_sub(1));

        let (hist, det, spall, melt): (&[TelemetrySample], usize, usize, usize) = if self.is_3d() {
            (&self.world3d.history, self.world3d.detonated_count, self.world3d.fractured_count, self.world3d.melted_count)
        } else {
            (&self.world.history, self.world.detonated_count, self.world.fractured_count, self.world.melted_count)
        };
        let (peak_p_gpa, peak_v_kms, energy) = if let Some(last) = hist.last() {
            let ke = last.kinetic_energy.max(0.0);
            let ie = last.internal_energy.max(0.0);
            let ee = last.elastic_energy.max(0.0);
            let tot = (ke + ie + ee).max(1e-6);
            (
                self.peak_press_gpa.max(last.peak_pressure_gpa),
                self.peak_vel_kms.max(last.max_speed_kms),
                Some([100.0 * ke / tot, 100.0 * ie / tot, 100.0 * ee / tot]),
            )
        } else {
            (self.peak_press_gpa, self.peak_vel_kms, None)
        };

        let show_3d = (self.phase == SimPhase::Baked && baked_is_3d)
            || (self.phase != SimPhase::Baked && self.is_3d());
        let triad = show_3d.then(|| {
            let (_, right, up, forward) = self.cam3d.basis();
            let axis = |a: Vec3| [a.dot(right), -a.dot(up), a.dot(forward)];
            [axis(Vec3::X), axis(Vec3::Y), axis(Vec3::Z)]
        });

        let mut handles = Vec::new();
        let mut trajs = Vec::new();
        if self.phase == SimPhase::Staging && !self.is_in_cad() {
            if self.is_3d() {
                for (i, p) in self.scene.projectiles.iter().enumerate() {
                    let p0 = Vec3::new(p.pos.x, p.pos.y, 0.0);
                    let v2 = p.vel_cm_per_us();
                    let dir = if v2.length_squared() > 1e-8 { v2.normalize() } else { Vec2::X };
                    let len = (6.0 + p.speed_kms.powf(0.65) * 2.4).clamp(6.0, 42.0);
                    if let (Some(s0), Some(s1)) = (
                        self.cam3d.project(p0, vp_w, vp_h),
                        self.cam3d.project(p0 + Vec3::new(dir.x * len, dir.y * len, 0.0), vp_w, vp_h),
                    ) {
                        handles.push(HandleOverlayDto {
                            x: s0.0,
                            y: s0.1,
                            r_px: 8.0,
                            tx: s1.0,
                            ty: s1.1,
                            has_vel: true,
                            speed_kms: p.speed_kms,
                            label: format!("{:.2} km/s", p.speed_kms),
                            is_proj: true,
                            selected: self.selection == Some(SceneSelection::Projectile(i)),
                        });
                    }
                }
            } else {
                for (i, t) in self.scene.targets.iter().enumerate() {
                    let s0 = self.cam.world_to_screen(t.pos, vp_w, vp_h);
                    let has_vel = t.vel.length_squared() > 1e-10;
                    let tip = velocity_handle_world(t.pos, t.vel);
                    let s1 = self.cam.world_to_screen(tip, vp_w, vp_h);
                    handles.push(HandleOverlayDto {
                        x: s0.x,
                        y: s0.y,
                        r_px: (t.bounding_radius() * self.cam.zoom).clamp(8.0, 420.0),
                        tx: s1.x,
                        ty: s1.y,
                        has_vel,
                        speed_kms: t.speed_kms(),
                        label: t.name.clone(),
                        is_proj: false,
                        selected: self.selection == Some(SceneSelection::Target(i)),
                    });
                }
                for (i, p) in self.scene.projectiles.iter().enumerate() {
                    let s0 = self.cam.world_to_screen(p.pos, vp_w, vp_h);
                    let tip = velocity_handle_world(p.pos, p.vel_cm_per_us());
                    let s1 = self.cam.world_to_screen(tip, vp_w, vp_h);
                    handles.push(HandleOverlayDto {
                        x: s0.x,
                        y: s0.y,
                        r_px: (p.bounding_radius() * self.cam.zoom).clamp(8.0, 320.0),
                        tx: s1.x,
                        ty: s1.y,
                        has_vel: true,
                        speed_kms: p.speed_kms,
                        label: format!("{:.2} km/s", p.speed_kms),
                        is_proj: true,
                        selected: self.selection == Some(SceneSelection::Projectile(i)),
                    });
                }
                if self.cached_traj_rev != self.scene_rev {
                    self.cached_trajs = if !self.scene.projectiles.is_empty() || self.scene.targets.iter().any(|t| t.vel.length_squared() > 1e-10) {
                        self.scene.predict_staging_trajectories_with_dx(self.resolution.dx())
                    } else {
                        Vec::new()
                    };
                    self.cached_traj_rev = self.scene_rev;
                }
                for tr in &self.cached_trajs {
                    let stride = (tr.points.len() / 160).max(1);
                    let mut pts_s: Vec<[f32; 2]> = tr
                        .points
                        .iter()
                        .step_by(stride)
                        .map(|&p| {
                            let s = self.cam.world_to_screen(p, vp_w, vp_h);
                            [s.x, s.y]
                        })
                        .collect();
                    if let Some(&last) = tr.points.last() {
                        let s = self.cam.world_to_screen(last, vp_w, vp_h);
                        pts_s.push([s.x, s.y]);
                    }
                    trajs.push(TrajOverlayDto {
                        is_proj: tr.is_projectile,
                        pts: pts_s,
                        impact: tr.impact.map(|ip| {
                            let s = self.cam.world_to_screen(ip, vp_w, vp_h);
                            [s.x, s.y]
                        }),
                    });
                }
            }
        }

        let drag_preview = match (self.canvas_drag, self.hover_local) {
            (Some(CanvasDrag::CreateProjectile { start }), Some(lp)) => {
                let end = self.cam.screen_to_world(lp, vp_w, vp_h);
                let pull = end - start;
                let spd = if pull.length() > 0.6 {
                    (pull * 0.024 * self.live_fire_speed_mult).clamp_length_max(10.0).length() * 10.0
                } else {
                    self.proj_tpl.speed_kms
                };
                let s0 = self.cam.world_to_screen(start, vp_w, vp_h);
                Some(DragPreviewDto {
                    kind: "sling",
                    x0: s0.x,
                    y0: s0.y,
                    x1: lp.x,
                    y1: lp.y,
                    label: format!("Launch {:.2} km/s · {}", spd, self.proj_tpl.name),
                })
            }
            (Some(CanvasDrag::CreateProjectile3D { start }), Some(lp)) => {
                let end = self.cam3d.screen_to_plane_z(lp, vp_w, vp_h, start.z);
                let pull2 = Vec2::new(end.x - start.x, end.y - start.y);
                let spd = if pull2.length() > 0.6 {
                    (pull2 * 0.024 * self.live_fire_speed_mult).clamp_length_max(10.0).length() * 10.0
                } else {
                    self.proj_tpl.speed_kms
                };
                self.cam3d.project(start, vp_w, vp_h).map(|s0| DragPreviewDto {
                    kind: "sling",
                    x0: s0.0,
                    y0: s0.1,
                    x1: lp.x,
                    y1: lp.y,
                    label: format!("3D Launch {:.2} km/s · {}", spd, self.proj_tpl.name),
                })
            }
            (Some(CanvasDrag::CreateTargetShape { shape, start }), Some(lp)) => {
                let s0 = self.cam.world_to_screen(start, vp_w, vp_h);
                let end = self.cam.screen_to_world(lp, vp_w, vp_h);
                let seg = end - start;
                let kind = match shape {
                    TargetBuildShape::Line | TargetBuildShape::Composite => "line",
                    TargetBuildShape::Circle | TargetBuildShape::Ring | TargetBuildShape::Planet => "circle",
                    TargetBuildShape::Ellipse => "ellipse",
                    TargetBuildShape::Rect | TargetBuildShape::Wedge => "rect",
                };
                Some(DragPreviewDto {
                    kind,
                    x0: s0.x,
                    y0: s0.y,
                    x1: lp.x,
                    y1: lp.y,
                    label: format!("{:.1} × {:.1} cm", seg.x.abs(), seg.y.abs()),
                })
            }
            _ => None,
        };

        let laser = if self.is_3d() {
            self.last_laser_3d.and_then(|(a, b)| {
                let sa = self.cam3d.project(a, vp_w, vp_h)?;
                let sb = self.cam3d.project(b, vp_w, vp_h)?;
                Some([sa.0, sa.1, sb.0, sb.1])
            })
        } else {
            self.last_laser_2d.map(|(a, b)| {
                let sa = self.cam.world_to_screen(a, vp_w, vp_h);
                let sb = self.cam.world_to_screen(b, vp_w, vp_h);
                [sa.x, sa.y, sb.x, sb.y]
            })
        };

        let grav_well = if self.is_3d() {
            self.last_grav_3d.and_then(|(c, repel)| {
                let s = self.cam3d.project(c, vp_w, vp_h)?;
                Some([s.0, s.1, if repel { 1.0 } else { 0.0 }])
            })
        } else {
            self.last_grav_2d.map(|(c, repel)| {
                let s = self.cam.world_to_screen(c, vp_w, vp_h);
                [s.x, s.y, if repel { 1.0 } else { 0.0 }]
            })
        };

        let mut vectors = Vec::new();
        if self.show_vel_vectors && !self.is_3d() && self.phase != SimPhase::Baked && self.world.len() > 0 {
            let n = self.world.len();
            let stride = (n / 360).max(1);
            let mut i = 0;
            while i < n {
                let v = self.world.vel[i];
                let spd = v.length() * 10.0;
                if spd >= 0.18 {
                    let s0 = self.cam.world_to_screen(self.world.pos[i], vp_w, vp_h);
                    if s0.x >= 0.0 && s0.y >= 0.0 && s0.x <= vp_w && s0.y <= vp_h {
                        let d = v.normalize_or_zero();
                        let l = (5.0 + spd * 4.2).clamp(6.0, 28.0);
                        vectors.push([s0.x, s0.y, s0.x + d.x * l, s0.y - d.y * l, spd]);
                    }
                }
                i += stride;
            }
        }

        let caliper = if !self.is_3d() && self.phase != SimPhase::Baked {
            self.caliper_line.map(|(a, b)| {
                let rep = analyze_caliper_ray(&self.world, a, b);
                let sa = self.cam.world_to_screen(a, vp_w, vp_h);
                let sb = self.cam.world_to_screen(b, vp_w, vp_h);
                CaliperOverlayDto {
                    x0: sa.x,
                    y0: sa.y,
                    x1: sb.x,
                    y1: sb.y,
                    span_cm: rep.span_cm,
                    dx_cm: rep.dx_cm,
                    dy_cm: rep.dy_cm,
                    angle_deg: rep.angle_deg,
                    obliquity_deg: rep.obliquity_deg,
                    solid_mm: rep.solid_chord_mm,
                    areal_kg_m2: rep.areal_density_kg_m2,
                    mass_rhae: rep.mass_rhae_mm,
                    ke_rhae: rep.ke_rhae_mm,
                }
            })
        } else {
            None
        };

        let gauges = if !self.is_3d() && self.phase != SimPhase::Baked && !self.gauges.gauges.is_empty() {
            let ch = self.gauges.channel;
            let mut t_min = f32::INFINITY;
            let mut t_max = 1.0f32;
            let mut v_min = 0.0f32;
            let mut v_max = 1.0f32;
            for g in &self.gauges.gauges {
                for s in &g.samples {
                    t_min = t_min.min(s.time_us);
                    t_max = t_max.max(s.time_us);
                    let v = s.value(ch);
                    v_min = v_min.min(v);
                    v_max = v_max.max(v);
                }
            }
            if !t_min.is_finite() { t_min = 0.0; }
            let markers = self.gauges.gauges.iter().filter_map(|g| {
                let p = *self.world.pos.get(g.particle_idx)?;
                let s = self.cam.world_to_screen(p, vp_w, vp_h);
                Some(GaugeMarkerDto { id: g.id, x: s.x, y: s.y, color: [g.color.r(), g.color.g(), g.color.b()] })
            }).collect();
            let series = self.gauges.gauges.iter().map(|g| {
                let st = (g.samples.len() / 120).max(1);
                GaugeSeriesDto {
                    id: g.id,
                    color: [g.color.r(), g.color.g(), g.color.b()],
                    latest: g.samples.last().map_or(0.0, |s| s.value(ch)),
                    pts: g.samples.iter().step_by(st).map(|s| [s.time_us, s.value(ch)]).collect(),
                }
            }).collect();
            Some(GaugeOverlayDto { channel_label: ch.short_label(), markers, t_min, t_max, v_min, v_max, series })
        } else {
            None
        };

        let mut probes = Vec::new();
        if self.phase != SimPhase::Baked && !self.is_in_cad() {
            if self.is_3d() {
                if let Some(idx) = self.pinned_probe_3d.filter(|&i| i < self.world3d.len()) {
                    if let Some(p) = self.probe_3d(idx, true, vp_w, vp_h) { probes.push(p); }
                }
                if let Some(lp) = self.hover_local {
                    if let Some(idx) = pick_particle_3d(&self.world3d, &self.cam3d, lp, vp_w, vp_h, self.cutaway_3d, self.cutaway_z) {
                        if Some(idx) != self.pinned_probe_3d {
                            if let Some(p) = self.probe_3d(idx, false, vp_w, vp_h) { probes.push(p); }
                        }
                    }
                }
            } else {
                if let Some(idx) = self.pinned_probe_2d.filter(|&i| i < self.world.len()) {
                    probes.push(self.probe_2d(idx, true, vp_w, vp_h));
                }
                if let Some(wp) = self.hover_world_2d {
                    if let Some(idx) = self.pick_particle_2d(wp) {
                        if Some(idx) != self.pinned_probe_2d {
                            probes.push(self.probe_2d(idx, false, vp_w, vp_h));
                        }
                    }
                }
            }
        }

        let hud_hist = if self.show_hud_graphs && self.phase != SimPhase::Baked && hist.len() >= 2 {
            let st = (hist.len() / 120).max(1);
            let mut max_e = 1e-4f32;
            let mut max_p = 1.0f32;
            let mut ke = Vec::new();
            let mut ie = Vec::new();
            let mut p = Vec::new();
            for s in hist.iter().step_by(st) {
                let k = s.kinetic_energy.max(0.0);
                let i = s.internal_energy.max(0.0);
                let pr = s.peak_pressure_gpa.max(0.0);
                max_e = max_e.max(k).max(i);
                max_p = max_p.max(pr);
                ke.push(k);
                ie.push(i);
                p.push(pr);
            }
            Some(HudHistDto { ke, ie, p, max_e, max_p, det })
        } else {
            None
        };

        let hover = if self.is_3d() {
            self.hover_world_3d.map(|p| vec![p.x, p.y, p.z])
        } else {
            self.hover_world_2d.map(|p| vec![p.x, p.y])
        };

        FrameMetaDto {
            scene_rev: self.scene_rev,
            phase: self.phase,
            sim_dim: self.sim_dim,
            paused: self.paused,
            baked_playing: self.baked_playing,
            pts,
            time_us,
            dt_ns: self.active_last_dt() * 1000.0,
            fps: self.fps_smooth,
            phys_ms: self.physics_ms,
            ren_ms: self.render_ms,
            vis_idx: if self.phase == SimPhase::Baked {
                self.baked_anim.as_ref().map_or(0, |a| Self::vis_index(a.vis_mode))
            } else {
                Self::vis_index(self.vis_mode)
            },
            gif_rec: self.gif_recording,
            gif_frames: self.gif_frames.len(),
            has_energetics: self.phase != SimPhase::Baked && self.has_unreacted_energetics(),
            hover,
            toast,
            bake: self.bake_job.as_ref().map(|j| BakeProgressDto {
                done: j.anim.frames.len(),
                total: j.total_frames,
                elapsed_s: j.started_at.elapsed().as_secs_f32(),
                auto_mp4: j.auto_export_mp4,
            }),
            baked_idx,
            baked_len,
            baked_is_3d,
            baked_mem_mb,
            baked_name,
            baked_fps,
            tl_idx,
            tl_len,
            tl_branched: tl_active.is_some(),
            tl_playing: self.tl_playing,
            peak_p_gpa,
            peak_v_kms,
            det,
            spall,
            melt,
            energy,
            triad,
            handles,
            trajs,
            drag_preview,
            laser,
            grav_well,
            vectors,
            caliper,
            gauges,
            probes,
            hud_hist,
        }
    }

    // ------------------------------------------------------------------------
    // INTERNAL PHYSICS, BAKE & EXPORT HELPERS
    // ------------------------------------------------------------------------

    fn pick_particle_2d(&self, wp: Vec2) -> Option<usize> {
        let mut best = None;
        let mut best_d2 = (3.0 * self.world.dx).max(8.0 / self.cam.zoom).powi(2);
        for (i, &p) in self.world.pos.iter().enumerate() {
            let d2 = (p - wp).length_squared();
            if d2 < best_d2 {
                best_d2 = d2;
                best = Some(i);
            }
        }
        best
    }

    fn probe_2d(&self, idx: usize, pinned: bool, vp_w: f32, vp_h: f32) -> ProbeDto {
        let s = self.cam.world_to_screen(self.world.pos[idx], vp_w, vp_h);
        ProbeDto {
            pinned,
            sx: s.x,
            sy: s.y,
            idx,
            mat: self.world.mat[idx].props().short_name,
            speed_kms: self.world.vel[idx].length() * 10.0,
            press_gpa: self.world.net_pressure[idx] * 100.0,
            temp_k: self.world.temp[idx],
            damage_pct: self.world.damage[idx] * 100.0,
            strain: self.world.plastic_strain[idx],
            rho: self.world.rho[idx],
            det_state: self.world.det_state[idx],
        }
    }

    fn probe_3d(&self, idx: usize, pinned: bool, vp_w: f32, vp_h: f32) -> Option<ProbeDto> {
        let s = self.cam3d.project(self.world3d.pos[idx], vp_w, vp_h)?;
        Some(ProbeDto {
            pinned,
            sx: s.0,
            sy: s.1,
            idx,
            mat: self.world3d.mat[idx].props().short_name,
            speed_kms: self.world3d.vel[idx].length() * 10.0,
            press_gpa: self.world3d.net_pressure[idx] * 100.0,
            temp_k: self.world3d.temp[idx],
            damage_pct: self.world3d.damage[idx] * 100.0,
            strain: self.world3d.plastic_strain[idx],
            rho: self.world3d.rho[idx],
            det_state: self.world3d.det_state[idx],
        })
    }

    fn toggle_pin_probe(&mut self) {
        if self.is_3d() {
            if self.pinned_probe_3d.take().is_some() {
                self.set_toast("Unpinned 3D particle inspector");
            } else if let Some(lp) = self.hover_local {
                if let Some(idx) = pick_particle_3d(&self.world3d, &self.cam3d, lp, self.vp_w, self.vp_h, self.cutaway_3d, self.cutaway_z) {
                    self.pinned_probe_3d = Some(idx);
                    self.set_toast(format!("Pinned #{} ({})", idx, self.world3d.mat[idx].props().short_name));
                }
            }
        } else if self.pinned_probe_2d.take().is_some() {
            self.set_toast("Unpinned particle inspector");
        } else if let Some(wp) = self.hover_world_2d {
            if let Some(idx) = self.pick_particle_2d(wp) {
                self.pinned_probe_2d = Some(idx);
                self.set_toast(format!("Pinned #{} ({})", idx, self.world.mat[idx].props().short_name));
            }
        }
    }

    fn hit_test_scene(&self, wp: Vec2) -> Option<(SceneSelection, Vec2)> {
        for (i, p) in self.scene.projectiles.iter().enumerate().rev() {
            if p.hit_test(wp) {
                return Some((SceneSelection::Projectile(i), p.pos));
            }
        }
        for (i, t) in self.scene.targets.iter().enumerate().rev() {
            if t.hit_test(wp) {
                return Some((SceneSelection::Target(i), t.pos));
            }
        }
        None
    }

    fn current_target_tpl(&self) -> &TargetSpec {
        match self.target_shape {
            TargetBuildShape::Line | TargetBuildShape::Rect => &self.target_box_tpl,
            TargetBuildShape::Ellipse | TargetBuildShape::Circle => &self.target_ellipse_tpl,
            TargetBuildShape::Ring => &self.target_ring_tpl,
            TargetBuildShape::Wedge => &self.target_wedge_tpl,
            TargetBuildShape::Composite => &self.target_comp_tpl,
            TargetBuildShape::Planet => &self.target_planet_tpl,
        }
    }

    fn current_target_tpl_mut(&mut self) -> &mut TargetSpec {
        match self.target_shape {
            TargetBuildShape::Line | TargetBuildShape::Rect => &mut self.target_box_tpl,
            TargetBuildShape::Ellipse | TargetBuildShape::Circle => &mut self.target_ellipse_tpl,
            TargetBuildShape::Ring => &mut self.target_ring_tpl,
            TargetBuildShape::Wedge => &mut self.target_wedge_tpl,
            TargetBuildShape::Composite => &mut self.target_comp_tpl,
            TargetBuildShape::Planet => &mut self.target_planet_tpl,
        }
    }

    fn build_target_from_drag(&self, shape: TargetBuildShape, start: Vec2, end: Vec2) -> Option<TargetSpec> {
        let seg = end - start;
        let aligned_angle = |v: Vec2| -> f32 {
            let mut a = v.y.atan2(v.x).to_degrees() - 90.0;
            while a > 90.0 { a -= 180.0; }
            while a < -90.0 { a += 180.0; }
            a
        };
        match shape {
            TargetBuildShape::Line | TargetBuildShape::Composite => {
                if seg.length() < 1.5 { return None; }
                let mut spec = if shape == TargetBuildShape::Line {
                    self.target_box_tpl.clone()
                } else {
                    self.target_comp_tpl.clone()
                };
                spec.pos = 0.5 * (start + end);
                spec.angle_deg = aligned_angle(seg);
                match &mut spec.kind {
                    TargetKind::SolidBox { height, .. } | TargetKind::CompositePlate { height, .. } => {
                        *height = seg.length();
                    }
                    _ => {}
                }
                Some(spec)
            }
            TargetBuildShape::Rect => {
                if seg.x.abs() < 1.5 || seg.y.abs() < 1.5 { return None; }
                let mut spec = self.target_box_tpl.clone();
                spec.pos = 0.5 * (start + end);
                spec.angle_deg = 0.0;
                if let TargetKind::SolidBox { width, height, .. } = &mut spec.kind {
                    *width = seg.x.abs();
                    *height = seg.y.abs();
                }
                Some(spec)
            }
            TargetBuildShape::Ellipse => {
                if seg.x.abs() < 1.5 || seg.y.abs() < 1.5 { return None; }
                let mut spec = self.target_ellipse_tpl.clone();
                spec.pos = 0.5 * (start + end);
                spec.angle_deg = 0.0;
                if let TargetKind::Ellipse { rx, ry, .. } = &mut spec.kind {
                    *rx = 0.5 * seg.x.abs();
                    *ry = 0.5 * seg.y.abs();
                }
                Some(spec)
            }
            TargetBuildShape::Circle => {
                let mut spec = self.target_ellipse_tpl.clone();
                spec.pos = start;
                spec.angle_deg = 0.0;
                let r = seg.length();
                if let TargetKind::Ellipse { rx, ry, .. } = &mut spec.kind {
                    let rad = if r >= 1.2 { r } else { *rx };
                    *rx = rad;
                    *ry = rad;
                }
                Some(spec)
            }
            TargetBuildShape::Ring => {
                let mut spec = self.target_ring_tpl.clone();
                spec.pos = start;
                let r = seg.length();
                if let TargetKind::HollowRing { outer_r, wall_thick, .. } = &mut spec.kind {
                    if r >= 1.6 {
                        *outer_r = r;
                        *wall_thick = (*wall_thick).min(0.8 * r);
                    }
                }
                Some(spec)
            }
            TargetBuildShape::Wedge => {
                if seg.x.abs() < 1.5 || seg.y.abs() < 1.5 { return None; }
                let mut spec = self.target_wedge_tpl.clone();
                spec.pos = 0.5 * (start + end);
                spec.angle_deg = if seg.x >= 0.0 { 0.0 } else { 180.0 };
                if let TargetKind::TriangleWedge { width, height, .. } = &mut spec.kind {
                    *width = seg.x.abs();
                    *height = seg.y.abs();
                }
                Some(spec)
            }
            TargetBuildShape::Planet => {
                let mut spec = self.target_planet_tpl.clone();
                spec.pos = start;
                let r = seg.length();
                if r >= 2.0 {
                    if let TargetKind::LayeredPlanet { shells } = &mut spec.kind {
                        let cur: f32 = shells.iter().map(|s| s.thickness).sum();
                        if cur > 0.1 {
                            let sc = r / cur;
                            for s in shells.iter_mut() { s.thickness *= sc; }
                        }
                    }
                }
                Some(spec)
            }
        }
    }

    fn apply_live_tool_2d(&mut self, wp: Vec2) {
        let dt_eff = (self.wall_dt_last.clamp(0.002, 0.033) * 1.8).min(0.055);
        match self.canvas_drag {
            Some(CanvasDrag::UseToolBrush { body_id }) => {
                self.timeline.commit_branch(&mut self.world);
                self.world.paint_matter_disc(wp, self.tool_radius, self.brush_mat, Vec2::ZERO, Some(self.brush_temp_k), body_id);
            }
            Some(CanvasDrag::UseToolErase) => {
                self.timeline.commit_branch(&mut self.world);
                let (removed, remap) = self.world.erase_matter_disc(wp, self.tool_radius);
                if removed > 0 { self.gauges.remap_indices(&remap); }
            }
            Some(CanvasDrag::UseToolLaser) => {
                self.timeline.commit_branch(&mut self.world);
                let dir = Vec2::from_angle(self.laser_angle_deg.to_radians());
                let origin = wp - dir * 160.0;
                let hit = self.world.apply_thermal_laser(origin, dir, (0.45 * self.tool_radius).max(0.55), self.laser_power, dt_eff);
                self.last_laser_2d = Some((origin, hit.unwrap_or_else(|| wp + dir * 180.0)));
            }
            Some(CanvasDrag::UseToolGravity { repel }) => {
                self.timeline.commit_branch(&mut self.world);
                let s = if repel { -self.gravity_strength } else { self.gravity_strength };
                self.world.apply_gravity_well(wp, s, self.gravity_swirl, dt_eff);
                self.last_grav_2d = Some((wp, repel));
            }
            _ => {}
        }
    }

    fn apply_live_tool_3d(&mut self, wp: Vec3, ray_o: Vec3, ray_d: Vec3) {
        let dt_eff = (self.wall_dt_last.clamp(0.002, 0.033) * 1.8).min(0.055);
        match self.canvas_drag {
            Some(CanvasDrag::UseToolBrush { body_id }) => {
                self.timeline3d.commit_branch(&mut self.world3d);
                self.world3d.paint_matter_sphere(wp, self.tool_radius, self.brush_mat, Vec3::ZERO, Some(self.brush_temp_k), body_id);
            }
            Some(CanvasDrag::UseToolErase) => {
                self.timeline3d.commit_branch(&mut self.world3d);
                self.world3d.erase_matter_sphere(wp, self.tool_radius);
            }
            Some(CanvasDrag::UseToolLaser) => {
                self.timeline3d.commit_branch(&mut self.world3d);
                let hit = self.world3d.apply_thermal_laser(ray_o, ray_d, (0.45 * self.tool_radius).max(0.9), self.laser_power, dt_eff);
                self.last_laser_3d = Some((ray_o + ray_d * 2.0, hit.unwrap_or_else(|| wp + ray_d * 40.0)));
            }
            Some(CanvasDrag::UseToolGravity { repel }) => {
                self.timeline3d.commit_branch(&mut self.world3d);
                let s = if repel { -self.gravity_strength } else { self.gravity_strength };
                let (_, _, _, fwd) = self.cam3d.basis();
                self.world3d.apply_gravity_well(wp, s, self.gravity_swirl, fwd, dt_eff);
                self.last_grav_3d = Some((wp, repel));
            }
            _ => {}
        }
    }

    fn advance_physics_steps(&mut self, steps: usize, dt: f32) {
        if self.is_3d() {
            if steps == 0 || self.world3d.len() == 0 { return; }
            self.timeline3d.commit_branch(&mut self.world3d);
            if self.use_vulkan_gpu {
                if let Some(vk3) = &mut self.vulkan_engine_3d {
                    vk3.step_batch(&mut self.world3d, steps, dt);
                    self.timeline3d.maybe_record(&self.world3d);
                    self.check_cinematic_triggers();
                    return;
                }
            }
            self.world3d.gpu_dirty = true;
            for _ in 0..steps { self.world3d.step(dt); }
            self.timeline3d.maybe_record(&self.world3d);
            self.check_cinematic_triggers();
            return;
        }
        if steps == 0 || self.world.len() == 0 { return; }
        self.timeline.commit_branch(&mut self.world);
        if self.use_vulkan_gpu {
            if let Some(vk) = &mut self.vulkan_engine {
                vk.step_batch(&mut self.world, steps, dt);
                self.gauges.record_now(&self.world);
                self.timeline.maybe_record(&self.world);
                self.check_cinematic_triggers();
                return;
            }
        }
        self.world.gpu_dirty = true;
        for _ in 0..steps { self.world.step(dt); }
        self.gauges.record_now(&self.world);
        self.timeline.maybe_record(&self.world);
        self.check_cinematic_triggers();
    }

    fn advance_physics_steps_chunked(&mut self, total_steps: usize, dt_mult: f32) {
        if total_steps == 0 || self.active_world_len() == 0 { return; }
        let mult = dt_mult.clamp(0.25, 1.0);
        let mut rem = total_steps;
        if self.is_3d() {
            self.timeline3d.commit_branch(&mut self.world3d);
            if self.use_vulkan_gpu {
                if let Some(vk3) = &mut self.vulkan_engine_3d {
                    while rem > 0 {
                        let c = rem.min(4);
                        let dt = (self.world3d.compute_cfl_dt() * mult).max(0.00025);
                        vk3.step_batch(&mut self.world3d, c, dt);
                        rem -= c;
                    }
                    self.timeline3d.maybe_record(&self.world3d);
                    self.check_cinematic_triggers();
                    return;
                }
            }
            let budget = Instant::now();
            self.world3d.gpu_dirty = true;
            while rem > 0 {
                let c = rem.min(2);
                let dt = (self.world3d.compute_cfl_dt() * mult).max(0.00025);
                for _ in 0..c { self.world3d.step(dt); }
                rem -= c;
                if budget.elapsed().as_secs_f32() > 0.024 { break; }
            }
            self.timeline3d.maybe_record(&self.world3d);
        } else {
            self.timeline.commit_branch(&mut self.world);
            if self.use_vulkan_gpu {
                if let Some(vk) = &mut self.vulkan_engine {
                    while rem > 0 {
                        let c = rem.min(4);
                        let dt = (self.world.compute_cfl_dt() * mult).max(0.00015);
                        vk.step_batch(&mut self.world, c, dt);
                        rem -= c;
                    }
                    self.gauges.record_now(&self.world);
                    self.timeline.maybe_record(&self.world);
                    self.check_cinematic_triggers();
                    return;
                }
            }
            self.world.gpu_dirty = true;
            while rem > 0 {
                let c = rem.min(4);
                let dt = (self.world.compute_cfl_dt() * mult).max(0.00015);
                for _ in 0..c { self.world.step(dt); }
                rem -= c;
            }
            self.gauges.record_now(&self.world);
            self.timeline.maybe_record(&self.world);
        }
        self.check_cinematic_triggers();
    }

    fn update_camera_tracking(&mut self, wall_dt: f32) {
        if self.phase != SimPhase::Running
            || self.paused
            || matches!(
                self.canvas_drag,
                Some(CanvasDrag::PanCamera { .. } | CanvasDrag::Orbit3D { .. } | CanvasDrag::Pan3D { .. })
            )
            || self.camera_track == CameraTrackMode::Free
            || self.active_world_len() == 0
        {
            return;
        }
        let alpha = (wall_dt * 7.5).clamp(0.02, 0.55);
        if self.is_3d() {
            let max_v2 = if self.camera_track == CameraTrackMode::Fastest {
                self.world3d.vel.iter().enumerate()
                    .filter(|&(i, _)| self.world3d.det_state[i] != 2 && self.world3d.pos[i].is_finite())
                    .map(|(_, v)| v.length_squared())
                    .fold(0.0f32, f32::max)
            } else { 0.0 };
            let thresh2 = 0.25 * max_v2;
            let (mut sum, mut m_tot) = (Vec3::ZERO, 0.0f32);
            for i in 0..self.world3d.len() {
                if self.world3d.det_state[i] == 2 || !self.world3d.pos[i].is_finite() { continue; }
                if self.camera_track == CameraTrackMode::Fastest && (max_v2 <= 1e-6 || self.world3d.vel[i].length_squared() < thresh2) { continue; }
                sum += self.world3d.pos[i] * self.world3d.mass[i];
                m_tot += self.world3d.mass[i];
            }
            if m_tot > 0.0 { self.cam3d.target = self.cam3d.target.lerp(sum / m_tot, alpha); }
        } else {
            let max_v2 = if self.camera_track == CameraTrackMode::Fastest {
                self.world.vel.iter().enumerate()
                    .filter(|&(i, _)| self.world.det_state[i] != 2 && self.world.pos[i].is_finite())
                    .map(|(_, v)| v.length_squared())
                    .fold(0.0f32, f32::max)
            } else { 0.0 };
            let thresh2 = 0.25 * max_v2;
            let (mut sum, mut m_tot) = (Vec2::ZERO, 0.0f32);
            for i in 0..self.world.len() {
                if self.world.det_state[i] == 2 || !self.world.pos[i].is_finite() { continue; }
                if self.camera_track == CameraTrackMode::Fastest && (max_v2 <= 1e-6 || self.world.vel[i].length_squared() < thresh2) { continue; }
                sum += self.world.pos[i] * self.world.mass[i];
                m_tot += self.world.mass[i];
            }
            if m_tot > 0.0 { self.cam.center = self.cam.center.lerp(sum / m_tot, alpha); }
        }
    }

    fn has_unreacted_energetics(&self) -> bool {
        let is_chg = |mat: MaterialId, det: u8| {
            det == 0 && ((mat.props().is_energetic && mat != MaterialId::ImpactFuze) || mat == MaterialId::ThermitePyro)
        };
        if self.is_3d() {
            (0..self.world3d.len()).any(|i| is_chg(self.world3d.mat[i], self.world3d.det_state[i]))
        } else {
            (0..self.world.len()).any(|i| is_chg(self.world.mat[i], self.world.det_state[i]))
        }
    }

    fn command_detonate_now(&mut self, near_cursor: bool) {
        if self.active_world_len() == 0 { return; }
        if self.phase == SimPhase::Staging { self.transport("play_toggle"); }
        let n = if self.is_3d() {
            self.timeline3d.commit_branch(&mut self.world3d);
            let f = if near_cursor { self.hover_world_3d.map(|p| (p, (self.tool_radius * 3.0).max(8.0))) } else { None };
            self.world3d.detonate_explosives(f)
        } else {
            self.timeline.commit_branch(&mut self.world);
            let f = if near_cursor { self.hover_world_2d.map(|p| (p, (self.tool_radius * 3.0).max(6.0))) } else { None };
            self.world.detonate_explosives(f)
        };
        if n > 0 {
            self.paused = false;
            self.set_toast(format!("Detonated {n} energetic cell(s)"));
        } else {
            self.set_toast("No unreacted explosives found");
        }
    }

    fn check_cinematic_triggers(&mut self) {
        let (det, last) = if self.is_3d() {
            (self.world3d.detonated_count, self.world3d.history.last().copied())
        } else {
            (self.world.detonated_count, self.world.history.last().copied())
        };
        let new_det = det > self.prev_detonated_count + 3;
        self.prev_detonated_count = det;
        if let Some(s) = last {
            self.peak_press_gpa = self.peak_press_gpa.max(s.peak_pressure_gpa);
            self.peak_vel_kms = self.peak_vel_kms.max(s.max_speed_kms);
            if (new_det || s.peak_pressure_gpa > 18.0) && self.auto_slowmo && self.slowmo_timer <= 0.05 {
                self.slowmo_timer = 0.45;
            }
        }
    }

    fn rebuild_staging_world(&mut self) {
        if self.is_3d() {
            self.world3d = build_world_3d_from_scene(&self.scene, self.resolution.dx_3d());
            self.timeline3d.reset_with_world(&self.world3d);
            self.pinned_probe_3d = None;
        } else {
            self.world = self.scene.build_world(self.resolution.dx());
            self.timeline.reset_with_world(&self.world);
            self.gauges.clear_waveforms_keep_pins(&self.world);
            self.pinned_probe_2d = None;
        }
        self.cached_traj_rev = 0;
        self.substep_accum = 0.0;
        self.peak_vel_kms = 0.0;
        self.peak_press_gpa = 0.0;
    }

    fn reset_to_staging(&mut self) {
        self.cancel_bake_job();
        self.phase = SimPhase::Staging;
        self.paused = false;
        self.tl_playing = false;
        self.canvas_drag = None;
        self.last_laser_2d = None;
        self.last_laser_3d = None;
        self.last_grav_2d = None;
        self.last_grav_3d = None;
        self.slowmo_timer = 0.0;
        self.prev_detonated_count = 0;
        self.remnant_report = None;
        self.rebuild_staging_world();
    }

    fn clear_scene(&mut self) {
        self.cancel_bake_job();
        let empty = SceneSpec::empty();
        if self.scene != empty {
            let snap = self.snapshot();
            self.push_undo(snap);
        }
        self.preset = ScenarioPreset::EmptySpace;
        self.scene = empty;
        self.selection = None;
        self.gauges.clear();
        self.caliper_line = None;
        self.reset_to_staging();
    }

    fn snapshot(&self) -> SceneSnapshot {
        SceneSnapshot { scene: self.scene.clone(), selection: self.selection }
    }

    fn push_undo(&mut self, snap: SceneSnapshot) {
        if self.undo_stack.last().is_some_and(|s| s.scene == snap.scene) { return; }
        if self.undo_stack.len() >= 64 { self.undo_stack.remove(0); }
        self.undo_stack.push(snap);
        self.redo_stack.clear();
    }

    fn can_undo_active(&self) -> bool {
        if self.tab == WorkspaceTab::Targets && self.target_submode == BuilderSubMode::Cad {
            !self.target_cad.undo.is_empty()
        } else if self.tab == WorkspaceTab::Projectiles && self.proj_submode == BuilderSubMode::Cad {
            !self.proj_cad.undo.is_empty()
        } else {
            self.phase == SimPhase::Staging && !self.undo_stack.is_empty()
        }
    }

    fn can_redo_active(&self) -> bool {
        if self.tab == WorkspaceTab::Targets && self.target_submode == BuilderSubMode::Cad {
            !self.target_cad.redo.is_empty()
        } else if self.tab == WorkspaceTab::Projectiles && self.proj_submode == BuilderSubMode::Cad {
            !self.proj_cad.redo.is_empty()
        } else {
            self.phase == SimPhase::Staging && !self.redo_stack.is_empty()
        }
    }

    fn undo_active(&mut self) {
        if self.tab == WorkspaceTab::Targets && self.target_submode == BuilderSubMode::Cad {
            self.target_cad.undo();
        } else if self.tab == WorkspaceTab::Projectiles && self.proj_submode == BuilderSubMode::Cad {
            self.proj_cad.undo();
        } else if self.phase == SimPhase::Staging {
            if let Some(prev) = self.undo_stack.pop() {
                let cur = self.snapshot();
                self.redo_stack.push(cur);
                self.scene = prev.scene;
                self.selection = prev.selection;
                self.rebuild_staging_world();
            }
        }
    }

    fn redo_active(&mut self) {
        if self.tab == WorkspaceTab::Targets && self.target_submode == BuilderSubMode::Cad {
            self.target_cad.redo();
        } else if self.tab == WorkspaceTab::Projectiles && self.proj_submode == BuilderSubMode::Cad {
            self.proj_cad.redo();
        } else if self.phase == SimPhase::Staging {
            if let Some(next) = self.redo_stack.pop() {
                let cur = self.snapshot();
                self.undo_stack.push(cur);
                self.scene = next.scene;
                self.selection = next.selection;
                self.rebuild_staging_world();
            }
        }
    }

    fn delete_selected(&mut self) {
        if self.phase != SimPhase::Staging { return; }
        match self.selection {
            Some(SceneSelection::Target(i)) => self.delete_target(i),
            Some(SceneSelection::Projectile(i)) => self.delete_proj(i),
            None => {}
        }
    }

    fn fit_camera_to_world(&mut self) {
        if self.phase == SimPhase::Baked {
            self.fit_camera_to_baked();
            return;
        }
        if self.is_3d() {
            self.cam3d.fit_world(&self.world3d);
            return;
        }
        if self.world.len() == 0 {
            self.cam = Camera2D { center: Vec2::ZERO, zoom: 12.5 };
            return;
        }
        let (mut tot_m, mut com) = (0.0f32, Vec2::ZERO);
        for i in 0..self.world.len() {
            if self.world.det_state[i] != 2 && self.world.pos[i].is_finite() {
                tot_m += self.world.mass[i];
                com += self.world.pos[i] * self.world.mass[i];
            }
        }
        if tot_m <= 0.0 {
            self.cam = Camera2D { center: Vec2::ZERO, zoom: 12.5 };
            return;
        }
        com /= tot_m;
        let mut r2 = 0.0f32;
        for i in 0..self.world.len() {
            if self.world.det_state[i] != 2 && self.world.pos[i].is_finite() {
                r2 += self.world.mass[i] * (self.world.pos[i] - com).length_squared();
            }
        }
        let r_rms = (r2 / tot_m).sqrt().max(6.0);
        self.cam.center = com;
        self.cam.zoom = (self.vp_w.min(self.vp_h * 1.35) / (4.6 * r_rms)).clamp(0.35, 80.0);
    }

    fn fit_camera_to_baked(&mut self) {
        let Some(anim) = &self.baked_anim else { return; };
        let (center, r_rms) = anim.bounds_center_radius();
        if anim.is_3d {
            self.cam3d.target = center;
            self.cam3d.distance = (r_rms * 3.8).clamp(24.0, 420.0);
        } else {
            self.cam.center = Vec2::new(center.x, center.y);
            self.cam.zoom = (self.vp_w.min(self.vp_h * 1.35) / (4.6 * r_rms)).clamp(0.35, 80.0);
        }
    }

    fn cancel_bake_job(&mut self) {
        if self.bake_job.take().is_some() {
            self.world.gpu_dirty = true;
            self.world3d.gpu_dirty = true;
        }
    }

    fn start_bake(&mut self, auto_export_mp4: bool) {
        self.cancel_bake_job();
        let is_3d = self.is_3d();
        let (world, dx) = if is_3d {
            let mut w3 = if self.phase == SimPhase::Running && self.world3d.len() > 0 {
                let mut c = ContinuumWorld3D::new(self.world3d.dx);
                c.self_gravity = self.world3d.self_gravity;
                c.grav_g = self.world3d.grav_g;
                c.down_gravity = self.world3d.down_gravity;
                c.restore_snapshot(&self.world3d.capture_snapshot(), false);
                c
            } else {
                build_world_3d_from_scene(&self.scene, self.resolution.dx_3d())
            };
            if w3.len() == 0 {
                self.set_toast("Add targets or projectiles before baking");
                return;
            }
            w3.gpu_dirty = true;
            let dx = w3.dx;
            (BakeWorld::W3D(Box::new(w3)), dx)
        } else {
            let mut w2 = if self.phase == SimPhase::Running && self.world.len() > 0 {
                let mut c = ContinuumWorld::new(self.world.dx);
                c.self_gravity = self.world.self_gravity;
                c.grav_g = self.world.grav_g;
                c.down_gravity = self.world.down_gravity;
                c.restore_snapshot(&self.world.capture_snapshot(), false);
                c
            } else {
                self.scene.build_world(self.resolution.dx())
            };
            if w2.len() == 0 {
                self.set_toast("Add targets or projectiles before baking");
                return;
            }
            w2.gpu_dirty = true;
            let dx = w2.dx;
            (BakeWorld::W2D(Box::new(w2)), dx)
        };
        let mut anim = BakedAnimation::new(self.preset.title(), is_3d, dx, self.bake_fps, self.vis_mode);
        match &world {
            BakeWorld::W2D(w2) => anim.push_from_world_2d(w2),
            BakeWorld::W3D(w3) => anim.push_from_world_3d(w3),
        }
        let total_frames = self.bake_frames.clamp(10, 600);
        let substeps_per_frame = self.bake_substeps.clamp(1, 32);
        if self.phase == SimPhase::Running { self.paused = true; }
        self.bake_job = Some(BakeJob {
            world,
            anim,
            total_frames,
            substeps_per_frame,
            auto_export_mp4,
            started_at: Instant::now(),
        });
        self.set_toast(format!("Baking {total_frames} frames ({substeps_per_frame} substeps/f)..."));
    }

    fn tick_bake_job(&mut self) {
        let Some(mut job) = self.bake_job.take() else { return; };
        let budget = Instant::now();
        while job.anim.frames.len() < job.total_frames {
            let mut rem = job.substeps_per_frame;
            match &mut job.world {
                BakeWorld::W3D(w3) => {
                    let gpu = if self.use_vulkan_gpu {
                        if let Some(vk3) = &mut self.vulkan_engine_3d {
                            while rem > 0 {
                                let c = rem.min(4);
                                let dt = w3.compute_cfl_dt().max(0.00025);
                                vk3.step_batch(w3, c, dt);
                                rem -= c;
                            }
                            true
                        } else { false }
                    } else { false };
                    if !gpu {
                        w3.gpu_dirty = true;
                        while rem > 0 {
                            let c = rem.min(4);
                            let dt = w3.compute_cfl_dt().max(0.00025);
                            for _ in 0..c { w3.step(dt); }
                            rem -= c;
                        }
                    }
                    job.anim.push_from_world_3d(w3);
                }
                BakeWorld::W2D(w2) => {
                    let gpu = if self.use_vulkan_gpu {
                        if let Some(vk) = &mut self.vulkan_engine {
                            while rem > 0 {
                                let c = rem.min(4);
                                let dt = w2.compute_cfl_dt().max(0.00015);
                                vk.step_batch(w2, c, dt);
                                rem -= c;
                            }
                            true
                        } else { false }
                    } else { false };
                    if !gpu {
                        w2.gpu_dirty = true;
                        while rem > 0 {
                            let c = rem.min(4);
                            let dt = w2.compute_cfl_dt().max(0.00015);
                            for _ in 0..c { w2.step(dt); }
                            rem -= c;
                        }
                    }
                    job.anim.push_from_world_2d(w2);
                }
            }
            if budget.elapsed().as_secs_f32() > 0.024 { break; }
        }
        if job.anim.frames.len() >= job.total_frames {
            self.world.gpu_dirty = true;
            self.world3d.gpu_dirty = true;
            let elapsed = job.started_at.elapsed().as_secs_f32();
            let nf = job.anim.frames.len();
            let mb = job.anim.approx_mem_mb();
            let auto_mp4 = job.auto_export_mp4;
            self.set_baked_animation(job.anim, true);
            if auto_mp4 {
                self.export_baked_mp4_now();
            } else {
                self.set_toast(format!("Baked {nf}f ({mb:.1} MB) in {elapsed:.1}s — Zero-lag playback active"));
            }
            self.bump();
        } else {
            self.bake_job = Some(job);
        }
    }

    fn set_baked_animation(&mut self, anim: BakedAnimation, enter_player: bool) {
        self.baked_anim_id = self.baked_anim_id.wrapping_add(1);
        self.baked_anim = Some(anim);
        self.baked_frame_f = 0.0;
        self.baked_playing = true;
        self.last_key_baked = None;
        if enter_player {
            self.phase = SimPhase::Baked;
            self.canvas_drag = None;
            self.tab = WorkspaceTab::Simulation;
        }
    }

    fn exit_baked_playback(&mut self) {
        self.tl_playing = false;
        self.phase = if self.active_time_us() > 0.0 {
            self.paused = true;
            SimPhase::Running
        } else {
            SimPhase::Staging
        };
        self.canvas_drag = None;
        self.invalidate_renders();
    }

    fn build_baked_from_timeline(&self) -> Option<BakedAnimation> {
        if self.is_3d() {
            if self.timeline3d.keyframes.len() < 2 { return None; }
            let mut w = ContinuumWorld3D::new(self.world3d.dx);
            w.self_gravity = self.world3d.self_gravity;
            w.grav_g = self.world3d.grav_g;
            w.down_gravity = self.world3d.down_gravity;
            let mut anim = BakedAnimation::new(self.preset.title(), true, self.world3d.dx, self.bake_fps, self.vis_mode);
            for kf in &self.timeline3d.keyframes {
                w.restore_snapshot(kf, false);
                anim.push_from_world_3d(&w);
            }
            Some(anim)
        } else {
            if self.timeline.keyframes.len() < 2 { return None; }
            let mut w = ContinuumWorld::new(self.world.dx);
            w.self_gravity = self.world.self_gravity;
            w.grav_g = self.world.grav_g;
            w.down_gravity = self.world.down_gravity;
            let mut anim = BakedAnimation::new(self.preset.title(), false, self.world.dx, self.bake_fps, self.vis_mode);
            for kf in &self.timeline.keyframes {
                w.restore_snapshot(kf, false);
                anim.push_from_world_2d(&w);
            }
            Some(anim)
        }
    }

    fn export_png_now(&mut self) {
        let (w, h, px) = match self.phase {
            SimPhase::Baked => (self.baked_canvas.width, self.baked_canvas.height, &self.baked_canvas.pixels),
            _ if self.is_3d() => (self.canvas3d.width, self.canvas3d.height, &self.canvas3d.pixels),
            _ => (self.canvas.width, self.canvas.height, &self.canvas.pixels),
        };
        let name = if self.phase == SimPhase::Baked {
            self.baked_anim.as_ref().map_or(self.preset.title(), |a| a.name.as_str())
        } else {
            self.preset.title()
        };
        match export_viewport_png(name, w, h, px) {
            Ok(p) => self.set_toast(format!("Saved PNG: {}", p.display())),
            Err(e) => self.set_toast(format!("PNG export failed: {e}")),
        }
    }

    fn export_csv_now(&mut self) {
        match export_telemetry_csv(self.preset.title(), &self.world, &self.gauges) {
            Ok(p) => self.set_toast(format!("Saved CSV: {}", p.display())),
            Err(e) => self.set_toast(format!("CSV export failed: {e}")),
        }
    }

    fn toggle_or_save_gif_now(&mut self) {
        if self.gif_recording {
            self.gif_recording = false;
            let frames = std::mem::take(&mut self.gif_frames);
            match export_animated_gif(self.preset.title(), &frames, 5) {
                Ok(p) => self.set_toast(format!("Saved GIF ({}f): {}", frames.len(), p.display())),
                Err(e) => self.set_toast(format!("GIF export failed: {e}")),
            }
        } else {
            self.gif_frames.clear();
            self.last_gif_step = 0;
            self.gif_recording = true;
            self.set_toast("Recording live GIF (up to 120 frames)...");
        }
    }

    fn export_replay_gif_now(&mut self) {
        let (rw, rh) = (480usize, 300usize);
        let frames = if self.is_3d() {
            if self.timeline3d.keyframes.is_empty() {
                self.set_toast("No 3D timeline keyframes recorded");
                return;
            }
            let mut w = ContinuumWorld3D::new(self.world3d.dx);
            let mut c = PixelCanvas3D::new();
            let stride = (self.timeline3d.keyframes.len() / 64).max(1);
            let opts = Render3DOpts {
                vis_mode: self.vis_mode,
                show_starfield: self.show_starfield,
                show_grid: self.show_grid_3d,
                cutaway_enabled: self.cutaway_3d,
                cutaway_z: self.cutaway_z,
            };
            self.timeline3d.keyframes.iter().step_by(stride).take(64).map(|kf| {
                w.restore_snapshot(kf, false);
                c.render(&w, &self.cam3d, rw, rh, opts);
                quantize_rgba_downsampled(&c.pixels, rw, rh, 480)
            }).collect::<Vec<_>>()
        } else {
            if self.timeline.keyframes.is_empty() {
                self.set_toast("No timeline keyframes recorded");
                return;
            }
            let mut w = ContinuumWorld::new(self.world.dx);
            let mut c = PixelCanvas::new();
            let stride = (self.timeline.keyframes.len() / 96).max(1);
            self.timeline.keyframes.iter().step_by(stride).take(96).map(|kf| {
                w.restore_snapshot(kf, false);
                c.render_with_opts(&w, &self.cam, rw, rh, self.vis_mode, false, self.show_starfield);
                quantize_rgba_downsampled(&c.pixels, rw, rh, 480)
            }).collect::<Vec<_>>()
        };
        match export_animated_gif(self.preset.title(), &frames, 6) {
            Ok(p) => self.set_toast(format!("Exported Replay GIF ({}f): {}", frames.len(), p.display())),
            Err(e) => self.set_toast(format!("Replay GIF failed: {e}")),
        }
    }

    fn export_baked_mp4_now(&mut self) {
        let fallback = if self.baked_anim.is_none() { self.build_baked_from_timeline() } else { None };
        let Some(anim) = self.baked_anim.as_ref().or(fallback.as_ref()) else {
            self.set_toast("Bake frames first (or run simulation to record timeline)");
            return;
        };
        let (w, h) = self.mp4_res.dimensions(self.vp_w as usize, self.vp_h as usize);
        let opts3d = Render3DOpts {
            vis_mode: anim.vis_mode,
            show_starfield: self.show_starfield,
            show_grid: self.show_grid_3d,
            cutaway_enabled: self.cutaway_3d,
            cutaway_z: self.cutaway_z,
        };
        match export_baked_mp4(anim, &self.cam, &self.cam3d, opts3d, self.show_starfield, w, h, anim.fps) {
            Ok(p) => self.set_toast(format!("Exported MP4 ({w}x{h}, {}f): {}", anim.frames.len(), p.display())),
            Err(e) => self.set_toast(format!("MP4 export failed: {e}")),
        }
    }

    fn save_baked_rplay_now(&mut self) {
        let fallback = if self.baked_anim.is_none() { self.build_baked_from_timeline() } else { None };
        let Some(anim) = self.baked_anim.as_ref().or(fallback.as_ref()) else {
            self.set_toast("Bake frames first (or run simulation to record timeline)");
            return;
        };
        let res = save_baked_rplay(anim);
        self.saved_rplays = list_saved_rplays();
        match res {
            Ok(p) => self.set_toast(format!("Saved replay: {}", p.display())),
            Err(e) => self.set_toast(format!("Save .rplay failed: {e}")),
        }
    }

    fn export_movable_html_now(&mut self) {
        let fallback = if self.baked_anim.is_none() { self.build_baked_from_timeline() } else { None };
        let Some(anim) = self.baked_anim.as_ref().or(fallback.as_ref()) else {
            self.set_toast("Bake frames first (or run simulation to record timeline)");
            return;
        };
        match export_movable_html(anim) {
            Ok(p) => self.set_toast(format!("Saved Movable HTML: {}", p.display())),
            Err(e) => self.set_toast(format!("HTML export failed: {e}")),
        }
    }
}

fn velocity_handle_world(pos: Vec2, vel: Vec2) -> Vec2 {
    let speed_kms = vel.length() * 10.0;
    let dir = if vel.length_squared() > 1e-10 { vel.normalize() } else { Vec2::X };
    let len = (4.5 + speed_kms.max(0.0).powf(0.65) * 2.2).clamp(5.0, 50.0);
    pos + dir * len
}

fn cam3_bits(c: &Camera3D) -> [u32; 6] {
    [
        c.target.x.to_bits(),
        c.target.y.to_bits(),
        c.target.z.to_bits(),
        c.yaw.to_bits(),
        c.pitch.to_bits(),
        c.distance.to_bits(),
    ]
}

fn target_to_dto(t: &TargetSpec) -> TargetDto {
    let kind = match &t.kind {
        TargetKind::SolidBox { width, height, mat } => TargetKindDto::Box { width: *width, height: *height, mat: *mat as u8 },
        TargetKind::Ellipse { rx, ry, mat } => TargetKindDto::Ellipse { rx: *rx, ry: *ry, mat: *mat as u8 },
        TargetKind::HollowRing { outer_r, wall_thick, mat } => TargetKindDto::Ring { outer_r: *outer_r, wall_thick: *wall_thick, mat: *mat as u8 },
        TargetKind::TriangleWedge { width, height, mat } => TargetKindDto::Wedge { width: *width, height: *height, mat: *mat as u8 },
        TargetKind::CompositePlate { height, layers } => TargetKindDto::Composite {
            height: *height,
            layers: layers.iter().map(|l| ArmorLayerDto { thickness: l.thickness, mat: l.mat as u8 }).collect(),
        },
        TargetKind::LayeredPlanet { shells } => TargetKindDto::Planet {
            shells: shells.iter().map(|s| PlanetShellDto { thickness: s.thickness, mat: s.mat as u8, temp_k: s.temp_k }).collect(),
        },
        TargetKind::Blueprint { bp } => TargetKindDto::Blueprint {
            bp_name: bp.name.clone(),
            width: bp.width,
            height: bp.height,
            filled: bp.filled_count(),
        },
    };
    TargetDto {
        name: t.name.clone(),
        x: t.pos.x,
        y: t.pos.y,
        angle_deg: t.angle_deg,
        speed_kms: t.speed_kms(),
        vel_angle_deg: t.vel_angle_deg(),
        temp_k: t.temp_k,
        mass: t.estimate_mass(),
        kind,
    }
}

fn apply_target_dto(t: &mut TargetSpec, d: &TargetDto) {
    t.name = d.name.clone();
    t.pos = Vec2::new(d.x, d.y);
    t.angle_deg = d.angle_deg.clamp(-180.0, 180.0);
    t.set_speed_and_angle(d.speed_kms.clamp(0.0, 100.0), d.vel_angle_deg.clamp(-180.0, 180.0));
    t.temp_k = d.temp_k.clamp(40.0, 6000.0);
    match &d.kind {
        TargetKindDto::Box { width, height, mat } => {
            t.kind = TargetKind::SolidBox {
                width: width.clamp(0.8, 120.0),
                height: height.clamp(0.8, 180.0),
                mat: MaterialId::from_index(*mat as usize),
            };
        }
        TargetKindDto::Ellipse { rx, ry, mat } => {
            t.kind = TargetKind::Ellipse {
                rx: rx.clamp(0.8, 100.0),
                ry: ry.clamp(0.8, 100.0),
                mat: MaterialId::from_index(*mat as usize),
            };
        }
        TargetKindDto::Ring { outer_r, wall_thick, mat } => {
            let or = outer_r.clamp(1.5, 100.0);
            t.kind = TargetKind::HollowRing {
                outer_r: or,
                wall_thick: wall_thick.clamp(0.6, or * 0.9),
                mat: MaterialId::from_index(*mat as usize),
            };
        }
        TargetKindDto::Wedge { width, height, mat } => {
            t.kind = TargetKind::TriangleWedge {
                width: width.clamp(1.2, 120.0),
                height: height.clamp(1.2, 140.0),
                mat: MaterialId::from_index(*mat as usize),
            };
        }
        TargetKindDto::Composite { height, layers } => {
            let ls = if layers.is_empty() {
                vec![ArmorLayer { thickness: 4.0, mat: MaterialId::RhaSteel }]
            } else {
                layers.iter().map(|l| ArmorLayer {
                    thickness: l.thickness.clamp(0.6, 60.0),
                    mat: MaterialId::from_index(l.mat as usize),
                }).collect()
            };
            t.kind = TargetKind::CompositePlate { height: height.clamp(2.0, 180.0), layers: ls };
        }
        TargetKindDto::Planet { shells } => {
            let sh = if shells.is_empty() {
                vec![PlanetShell { thickness: 10.0, mat: MaterialId::BasaltRock, temp_k: 293.0 }]
            } else {
                shells.iter().map(|s| PlanetShell {
                    thickness: s.thickness.clamp(1.0, 60.0),
                    mat: MaterialId::from_index(s.mat as usize),
                    temp_k: s.temp_k.clamp(40.0, 6000.0),
                }).collect()
            };
            t.kind = TargetKind::LayeredPlanet { shells: sh };
        }
        TargetKindDto::Blueprint { .. } => {}
    }
}

fn proj_to_dto(p: &ProjectileSpec) -> ProjectileDto {
    ProjectileDto {
        name: p.name.clone(),
        shape: p.shape.code().to_string(),
        x: p.pos.x,
        y: p.pos.y,
        speed_kms: p.speed_kms,
        angle_deg: p.angle_deg,
        mat: p.mat as u8,
        core_mat: p.core_mat as u8,
        length_cm: p.length_cm,
        radius_cm: p.radius_cm,
        core_frac: p.core_frac,
        temp_k: p.temp_k,
        mass: p.estimate_mass(),
        bp_name: p.blueprint.as_ref().map(|b| b.name.clone()),
    }
}

fn apply_proj_dto(p: &mut ProjectileSpec, d: &ProjectileDto) {
    p.name = d.name.clone();
    if let Some(sh) = ProjectileShape::from_code(&d.shape) {
        p.shape = sh;
    }
    p.pos = Vec2::new(d.x, d.y);
    p.speed_kms = d.speed_kms.clamp(0.0, 100.0);
    p.angle_deg = d.angle_deg.clamp(-180.0, 180.0);
    p.mat = MaterialId::from_index(d.mat as usize);
    p.core_mat = MaterialId::from_index(d.core_mat as usize);
    p.length_cm = d.length_cm.clamp(1.0, 90.0);
    p.radius_cm = d.radius_cm.clamp(0.5, 45.0);
    p.core_frac = d.core_frac.clamp(0.1, 0.9);
    p.temp_k = d.temp_k.clamp(40.0, 6000.0);
}

fn colorbar_for(mode: VisMode) -> Option<ColorbarDto> {
    let (title, min, mid, max, stops) = match mode {
        VisMode::MaterialThermal | VisMode::DamageAndPhase | VisMode::PenetrationXray => return None,
        VisMode::ShockPressure => (
            "SHOCK / SPALL P", "-3.2 GPa", "0 GPa", "+38+ GPa",
            [[255, 36, 148], [33, 41, 59], [20, 148, 235], [107, 250, 245], [255, 250, 194]],
        ),
        VisMode::PlasticStrain => (
            "PLASTIC STRAIN εp", "0.00", "0.16", "0.65+",
            [[20, 15, 56], [122, 28, 110], [230, 92, 41], [252, 204, 56], [255, 252, 224]],
        ),
        VisMode::VelocityField => (
            "SPEED |v|", "0.0 km/s", "1.4 km/s", "5.5+ km/s",
            [[36, 46, 122], [26, 173, 224], [82, 235, 107], [252, 184, 38], [255, 56, 46]],
        ),
        VisMode::TemperatureFlir => (
            "FLIR TEMP (K)", "290 K", "1100 K", "3600+ K",
            [[20, 15, 56], [122, 28, 110], [230, 92, 41], [252, 204, 56], [255, 252, 224]],
        ),
        VisMode::BondNetworkXray => (
            "VON MISES σ_eq", "0.0 GPa", "0.65 GPa", "2.6+ GPa",
            [[36, 46, 122], [26, 173, 224], [82, 235, 107], [252, 184, 38], [255, 56, 46]],
        ),
    };
    Some(ColorbarDto { title, min, mid, max, stops })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_frame_packet_header_and_cad_grid_encoding() {
        let px = [Color32::from_rgb(10, 20, 30), Color32::from_rgba_unmultiplied(40, 50, 60, 200)];
        let meta = br#"{"ok":true}"#;
        let pkt = encode_frame_packet(2, 1, meta, Some(&px));
        assert_eq!(u32::from_le_bytes(pkt[0..4].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(pkt[4..8].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(pkt[8..12].try_into().unwrap()), meta.len() as u32);
        assert_eq!(&pkt[12..12 + meta.len()], meta);
        assert_eq!(&pkt[12 + meta.len()..], &[10, 20, 30, 255, 40, 50, 60, 200]);

        let mut bp = PixelBlueprint::new_empty("Unit", 8, 8);
        bp.set_raw(2, 1, Some(MaterialId::Copper));
        let grid = encode_cad_grid(&bp);
        assert_eq!(u32::from_le_bytes(grid[0..4].try_into().unwrap()), 8);
        assert_eq!(u32::from_le_bytes(grid[4..8].try_into().unwrap()), 8);
        assert_eq!(grid[8], 255);
        assert_eq!(grid[8 + 8 + 2], MaterialId::Copper as u8);
    }

    #[test]
    fn test_timeline_replay_controls() {
        let mut s = AppState::new();
        s.phase = SimPhase::Running;
        s.paused = false;
        s.timeline.keyframes.clear();
        for k in 0..5 {
            s.world.time_us = k as f32;
            s.timeline.keyframes.push(s.world.capture_snapshot());
        }

        // Starting replay from latest live frame pauses live sim and rewinds to KF 0
        s.transport("tl_play_toggle");
        assert!(s.paused);
        assert!(s.tl_playing);
        assert_eq!(s.timeline.active_index, Some(0));

        // Speed updates clamp and control replay step progression
        s.update_settings(SettingsPatch { tl_speed: Some(2.0), ..Default::default() });
        assert!((s.tl_speed - 2.0).abs() < 1e-6);

        s.advance_timeline_replay(0.05); // 0.05 * 12.0 * 2.0 = 1.2 -> KF 1
        assert!(s.tl_playing);
        assert_eq!(s.timeline.active_index, Some(1));
        assert!((s.world.time_us - 1.0).abs() < 1e-6);

        // Advances cleanly to final keyframe and auto-pauses replay (keeps live sim paused)
        for _ in 0..4 {
            s.advance_timeline_replay(0.05);
        }
        assert!(!s.tl_playing);
        assert!(s.paused);
        assert_eq!(s.timeline.active_index, Some(4));

        // Pressing replay again at end rewinds to 0; manual scrub stops replay
        s.transport("tl_play_toggle");
        assert!(s.tl_playing);
        assert_eq!(s.timeline.active_index, Some(0));
        s.scrub_timeline(2);
        assert!(!s.tl_playing);
        assert_eq!(s.timeline.active_index, Some(2));
    }
}
