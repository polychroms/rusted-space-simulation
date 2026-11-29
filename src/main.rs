#![cfg_attr(all(not(debug_assertions), not(test)), windows_subsystem = "windows")]

mod analysis;
mod bake;
mod blueprint;
mod editor_ui;
mod materials;
mod par;
mod physics;
mod physics3d;
mod platform;
mod render;
mod render3d;
mod scene;
mod scenarios;
mod ui_theme;
#[cfg(not(target_arch = "wasm32"))]
mod vulkan_gpu;
#[cfg(not(target_arch = "wasm32"))]
mod vulkan_gpu3d;
#[cfg(target_arch = "wasm32")]
mod webgpu_gpu;
#[cfg(target_arch = "wasm32")]
mod webgpu_gpu3d;

use crate::platform::Instant;

use eframe::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, FontId, Frame, Key, Margin, PointerButton,
    Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2 as EguiVec2,
};
use glam::{Vec2, Vec3};

use crate::analysis::{
    analyze_caliper_ray, analyze_remnant_clusters, draw_caliper_overlay, draw_quantitative_colorbar,
    draw_velocity_vectors, export_animated_gif, export_telemetry_csv, export_viewport_png,
    quantize_rgba_downsampled, GaugeBank, GaugeChannel, GifFrame, RemnantAnalysis,
    TimelineRecorder,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::bake::load_baked_rplay;
use crate::bake::{
    export_baked_mp4, export_movable_html, list_saved_rplays, save_baked_rplay, BakedAnimation,
    BakedCanvas, Mp4Resolution,
};
use crate::blueprint::{BuiltinProjectileBp, BuiltinTargetBp};
use crate::editor_ui::{BlueprintEditor, BlueprintEditorAction};
use crate::materials::{MaterialCategory, MaterialId};
use crate::physics::{ContinuumWorld, TelemetrySample};
use crate::physics3d::{
    build_world_3d_from_scene, spawn_projectile_3d, ContinuumWorld3D, TimelineRecorder3D,
};
use crate::render::{Camera2D, PixelCanvas, VisMode};
use crate::render3d::{
    draw_axis_triad_3d, pick_particle_3d, Camera3D, PixelCanvas3D, Render3DOpts, ViewPreset3D,
};
use crate::scene::{
    list_saved_scenes, save_scene_to_disk, ArmorLayer, PlanetShell, ProjectileSpec, SceneSelection,
    SceneSpec, TargetKind, TargetSpec,
};
use crate::scenarios::{preset_to_scene, ProjectileShape, ScenarioCategory, ScenarioPreset};
use crate::ui_theme::{
    bg_glass, configure_modern_theme, draw_glass_panel, keycap_badge, pill_badge, studio_card,
    ACCENT_AMBER, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_ROSE, ACCENT_SKY_DIM, ACCENT_VIOLET,
    BG_CANVAS, BG_CARD, BG_PANEL, BORDER_GLASS, BORDER_HAIRLINE, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::vulkan_gpu::VulkanPhysicsEngine;
#[cfg(not(target_arch = "wasm32"))]
use crate::vulkan_gpu3d::VulkanPhysicsEngine3D;
#[cfg(target_arch = "wasm32")]
use crate::webgpu_gpu::WebGpuPhysicsEngine;
#[cfg(target_arch = "wasm32")]
use crate::webgpu_gpu3d::WebGpuPhysicsEngine3D;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SimDimension {
    Mode2D,
    Mode3D,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkspaceTab {
    Targets,
    Projectiles,
    Simulation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BuilderSubMode {
    BlueprintCad,
    ParametricRange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SimPhase {
    Staging,
    Running,
    BakedPlayback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActiveTool {
    Interact,
    BrushMatter,
    EraseMatter,
    ThermalLaser,
    GravityVortex,
    ShockBlast,
}

impl ActiveTool {
    const ALL: [ActiveTool; 6] = [
        ActiveTool::Interact,
        ActiveTool::BrushMatter,
        ActiveTool::EraseMatter,
        ActiveTool::ThermalLaser,
        ActiveTool::GravityVortex,
        ActiveTool::ShockBlast,
    ];

    fn short_label(self) -> &'static str {
        match self {
            Self::Interact => "⌖ Interact (Q)",
            Self::BrushMatter => "✏ Brush (B)",
            Self::EraseMatter => "✖ Erase (E)",
            Self::ThermalLaser => "🔥 Laser (L)",
            Self::GravityVortex => "🌀 Gravity (G)",
            Self::ShockBlast => "💥 Blast (X)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CameraTrackMode {
    Free,
    FollowFastest,
    FollowCom,
}

impl CameraTrackMode {
    const ALL: [CameraTrackMode; 3] = [
        CameraTrackMode::Free,
        CameraTrackMode::FollowFastest,
        CameraTrackMode::FollowCom,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::FollowFastest => "Fastest Core",
            Self::FollowCom => "System CoM",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetBuildShape {
    Line,
    Rectangle,
    Ellipse,
    Circle,
    HollowRing,
    TriangleWedge,
    CompositePlate,
    LayeredPlanet,
}

impl TargetBuildShape {
    const ALL: [TargetBuildShape; 8] = [
        TargetBuildShape::Line,
        TargetBuildShape::Rectangle,
        TargetBuildShape::Ellipse,
        TargetBuildShape::Circle,
        TargetBuildShape::HollowRing,
        TargetBuildShape::TriangleWedge,
        TargetBuildShape::CompositePlate,
        TargetBuildShape::LayeredPlanet,
    ];

    fn short_label(self) -> &'static str {
        match self {
            TargetBuildShape::Line => "📏 Line",
            TargetBuildShape::Rectangle => "■ Rect",
            TargetBuildShape::Ellipse => "▫ Ellipse",
            TargetBuildShape::Circle => "⚪ Circle",
            TargetBuildShape::HollowRing => "⭕ Ring",
            TargetBuildShape::TriangleWedge => "▶ Wedge",
            TargetBuildShape::CompositePlate => "☰ Layers",
            TargetBuildShape::LayeredPlanet => "🌍 Planet",
        }
    }

    fn description(self) -> &'static str {
        match self {
            TargetBuildShape::Line => "Line / Wall (drag endpoint A to B on canvas)",
            TargetBuildShape::Rectangle => "Rectangle / Block (drag corner A to corner B)",
            TargetBuildShape::Ellipse => "Ellipse / Oval (drag bounding box corner to corner)",
            TargetBuildShape::Circle => "Solid Circle / Disk (click or drag center to radius)",
            TargetBuildShape::HollowRing => "Hollow Ring / Tube (click or drag center to radius)",
            TargetBuildShape::TriangleWedge => "Triangle / Wedge (drag box corner to corner)",
            TargetBuildShape::CompositePlate => "Multi-Layer Composite Armor (drag A to B)",
            TargetBuildShape::LayeredPlanet => "Differentiated Planet / Moon (click or drag radius)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SimResolution {
    Fast,
    Balanced,
    HighDetail,
    ExtremeGpu,
}

impl SimResolution {
    fn dx(self) -> f32 {
        match self {
            SimResolution::Fast => 0.46,
            SimResolution::Balanced => 0.35,
            SimResolution::HighDetail => 0.27,
            SimResolution::ExtremeGpu => 0.21,
        }
    }

    fn dx_3d(self) -> f32 {
        match self {
            SimResolution::Fast => 1.30,
            SimResolution::Balanced => 1.00,
            SimResolution::HighDetail => 0.80,
            SimResolution::ExtremeGpu => 0.65,
        }
    }

    fn label(self) -> &'static str {
        match self {
            SimResolution::Fast => "Fast",
            SimResolution::Balanced => "Balanced",
            SimResolution::HighDetail => "Ultra",
            SimResolution::ExtremeGpu => "Extreme",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum CanvasDrag {
    MoveObject {
        sel: SceneSelection,
        grab_offset: Vec2,
    },
    AimVelocity {
        sel: SceneSelection,
    },
    CreateTargetShape {
        shape: TargetBuildShape,
        start: Vec2,
    },
    CreateProjectile {
        start: Vec2,
    },
    CreateProjectile3D {
        start: Vec3,
    },
    MeasureCaliper {
        start: Vec2,
    },
    PanCamera,
    Orbit3D,
    Pan3D,
    UseToolBrush {
        body_id: u16,
    },
    UseToolErase,
    UseToolLaser,
    UseToolGravity {
        repel: bool,
    },
}

#[derive(Clone, Debug)]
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
    center_x_bits: u32,
    center_y_bits: u32,
    zoom_bits: u32,
    vis_mode: VisMode,
    trails_active: bool,
    show_starfield: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ViewportRenderKey3D {
    world_id: u64,
    state_epoch: u64,
    world_len: usize,
    width: usize,
    height: usize,
    tx_bits: u32,
    ty_bits: u32,
    tz_bits: u32,
    yaw_bits: u32,
    pitch_bits: u32,
    dist_bits: u32,
    vis_mode: VisMode,
    show_starfield: bool,
    show_grid: bool,
    cutaway_enabled: bool,
    cutaway_z_bits: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ViewportRenderKeyBaked {
    anim_id: u64,
    frame_idx: usize,
    is_3d: bool,
    width: usize,
    height: usize,
    cam_bits: [u32; 6],
    show_starfield: bool,
    show_grid: bool,
    cutaway_enabled: bool,
    cutaway_z_bits: u32,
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

struct RustedSpaceSimApp {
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
    ui_edit_baseline: Option<SceneSnapshot>,
    world: ContinuumWorld,
    world3d: ContinuumWorld3D,
    cam: Camera2D,
    cam3d: Camera3D,
    canvas: PixelCanvas,
    canvas3d: PixelCanvas3D,
    texture: Option<TextureHandle>,
    last_render_key: Option<ViewportRenderKey>,
    last_render_key_3d: Option<ViewportRenderKey3D>,
    cutaway_3d: bool,
    cutaway_z: f32,
    show_grid_3d: bool,
    hover_world_pos_3d: Option<Vec3>,
    pinned_probe_3d_idx: Option<usize>,
    last_laser_beam_3d: Option<(Vec3, Vec3)>,
    last_gravity_well_3d: Option<(Vec3, bool)>,
    timeline3d: TimelineRecorder3D,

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

    // Laboratory Instrumentation, Time-Scrubbing & Scene Persistence
    timeline: TimelineRecorder,
    gauges: GaugeBank,
    pinned_probe_idx: Option<usize>,
    caliper_mode: bool,
    caliper_line: Option<(Vec2, Vec2)>,
    scene_save_name: String,
    saved_scenes: Vec<(String, SceneSpec)>,
    status_toast: Option<(String, Instant)>,

    // Pixel Blueprint CAD Editors + Parametric Builders
    target_submode: BuilderSubMode,
    proj_submode: BuilderSubMode,
    target_bp_editor: BlueprintEditor,
    proj_bp_editor: BlueprintEditor,
    target_shape: TargetBuildShape,
    target_box_template: TargetSpec,
    target_ellipse_template: TargetSpec,
    target_ring_template: TargetSpec,
    target_wedge_template: TargetSpec,
    target_comp_template: TargetSpec,
    target_planet_template: TargetSpec,
    proj_template: ProjectileSpec,
    live_fire_speed_mult: f32,

    // Active canvas drag & live interactive physics tools
    canvas_drag: Option<CanvasDrag>,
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
    last_laser_beam: Option<(Vec2, Vec2)>,
    last_gravity_well: Option<(Vec2, bool)>,

    // Cinematic Camera & Bullet-Time
    camera_track: CameraTrackMode,
    auto_slowmo: bool,
    slowmo_timer: f32,
    prev_detonated_count: usize,

    // Studio HUD Modals & Status Telemetry
    show_scenario_browser: bool,
    scenario_filter: ScenarioCategory,
    show_help_modal: bool,
    hover_world_pos: Option<Vec2>,
    gif_recording: bool,
    gif_frames: Vec<GifFrame>,
    last_gif_capture_step: u64,
    remnant_report: Option<RemnantAnalysis>,
    peak_vel_kms_session: f32,
    peak_press_gpa_session: f32,

    // GPU Compute Accelerator (Vulkan on native, WebGPU on browser when active)
    #[cfg(not(target_arch = "wasm32"))]
    vulkan_engine: Option<VulkanPhysicsEngine>,
    #[cfg(not(target_arch = "wasm32"))]
    vulkan_engine_3d: Option<VulkanPhysicsEngine3D>,
    #[cfg(not(target_arch = "wasm32"))]
    vulkan_init_err: Option<String>,
    #[cfg(target_arch = "wasm32")]
    webgpu_engine: Option<WebGpuPhysicsEngine>,
    #[cfg(target_arch = "wasm32")]
    webgpu_engine_3d: Option<WebGpuPhysicsEngine3D>,
    #[cfg(target_arch = "wasm32")]
    web_gfx_backend: &'static str,
    use_vulkan_gpu: bool,

    // Performance tracking
    last_frame_instant: Instant,
    fps_smooth: f32,
    physics_ms: f32,
    render_ms: f32,

    // Offline Pre-Render Baker, Zero-Lag Movable Area Playback & MP4/HTML Export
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
    last_render_key_baked: Option<ViewportRenderKeyBaked>,
    saved_rplays: Vec<(String, std::path::PathBuf)>,
}

impl RustedSpaceSimApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_dark_theme(&cc.egui_ctx);
        let preset = ScenarioPreset::EmptySpace;
        let resolution = SimResolution::Balanced;
        let scene = preset_to_scene(preset);
        let world = scene.build_world(resolution.dx());
        let cam = Camera2D {
            center: Vec2::ZERO,
            zoom: 12.5,
        };

        #[cfg(not(target_arch = "wasm32"))]
        let (vulkan_engine, vulkan_engine_3d, vulkan_init_err, use_vulkan_gpu) =
            match VulkanPhysicsEngine::new() {
                Ok(vk) => {
                    let vk3 = VulkanPhysicsEngine3D::new().ok();
                    (Some(vk), vk3, None, true)
                }
                Err(e) => (None, None, Some(e), false),
            };
        #[cfg(target_arch = "wasm32")]
        let (webgpu_engine, webgpu_engine_3d, web_gfx_backend, use_vulkan_gpu) = {
            if let Some(rs) = &cc.wgpu_render_state {
                let b = rs.adapter.get_info().backend;
                let wgpu_eng = WebGpuPhysicsEngine::from_render_state(rs);
                let wgpu_eng3 = WebGpuPhysicsEngine3D::from_render_state(rs);
                let lbl = if b == eframe::wgpu::Backend::BrowserWebGpu {
                    "WebGPU"
                } else {
                    "WebGL2"
                };
                let ok = wgpu_eng.is_some();
                (wgpu_eng, wgpu_eng3, lbl, ok)
            } else {
                (None, None, "WebGL2", false)
            }
        };

        Self {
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
            ui_edit_baseline: None,
            world,
            world3d: ContinuumWorld3D::new(resolution.dx_3d()),
            cam,
            cam3d: Camera3D::default(),
            canvas: PixelCanvas::new(),
            canvas3d: PixelCanvas3D::new(),
            texture: None,
            last_render_key: None,
            last_render_key_3d: None,
            cutaway_3d: false,
            cutaway_z: 0.0,
            show_grid_3d: true,
            hover_world_pos_3d: None,
            pinned_probe_3d_idx: None,
            last_laser_beam_3d: None,
            last_gravity_well_3d: None,
            timeline3d: TimelineRecorder3D::new(),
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
            timeline: TimelineRecorder::new(),
            gauges: GaugeBank::new(),
            pinned_probe_idx: None,
            caliper_mode: false,
            caliper_line: None,
            scene_save_name: "Custom_Armor_Range".to_string(),
            saved_scenes: list_saved_scenes(),
            status_toast: None,
            target_submode: BuilderSubMode::BlueprintCad,
            proj_submode: BuilderSubMode::BlueprintCad,
            target_bp_editor: BlueprintEditor::new_target_editor(),
            proj_bp_editor: BlueprintEditor::new_projectile_editor(),
            target_shape: TargetBuildShape::Rectangle,
            target_box_template: TargetSpec::default_box(Vec2::new(10.0, 0.0), MaterialId::RhaSteel),
            target_ellipse_template: TargetSpec::default_ellipse(
                Vec2::new(10.0, 0.0),
                MaterialId::RhaSteel,
            ),
            target_ring_template: TargetSpec::default_ring(
                Vec2::new(10.0, 0.0),
                MaterialId::Aluminum,
            ),
            target_wedge_template: TargetSpec::default_wedge(
                Vec2::new(10.0, 0.0),
                MaterialId::RhaSteel,
            ),
            target_comp_template: TargetSpec::default_composite(Vec2::new(10.0, 0.0)),
            target_planet_template: TargetSpec::default_planet(
                Vec2::new(10.0, 0.0),
                MaterialId::BasaltRock,
            ),
            proj_template: ProjectileSpec::from_blueprint(
                Vec2::new(-16.0, 0.0),
                BuiltinProjectileBp::HeatWarhead.default_speed_kms(),
                0.0,
                BuiltinProjectileBp::HeatWarhead.build(),
            ),
            live_fire_speed_mult: 1.0,
            canvas_drag: None,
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
            last_laser_beam: None,
            last_gravity_well: None,
            camera_track: CameraTrackMode::Free,
            auto_slowmo: false,
            slowmo_timer: 0.0,
            prev_detonated_count: 0,
            show_scenario_browser: false,
            scenario_filter: ScenarioCategory::All,
            show_help_modal: false,
            hover_world_pos: None,
            gif_recording: false,
            gif_frames: Vec::new(),
            last_gif_capture_step: 0,
            remnant_report: None,
            peak_vel_kms_session: 0.0,
            peak_press_gpa_session: 0.0,
            #[cfg(not(target_arch = "wasm32"))]
            vulkan_engine,
            #[cfg(not(target_arch = "wasm32"))]
            vulkan_engine_3d,
            #[cfg(not(target_arch = "wasm32"))]
            vulkan_init_err,
            #[cfg(target_arch = "wasm32")]
            webgpu_engine,
            #[cfg(target_arch = "wasm32")]
            webgpu_engine_3d,
            #[cfg(target_arch = "wasm32")]
            web_gfx_backend,
            use_vulkan_gpu,
            last_frame_instant: Instant::now(),
            fps_smooth: 60.0,
            physics_ms: 0.0,
            render_ms: 0.0,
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
            last_render_key_baked: None,
            saved_rplays: list_saved_rplays(),
        }
    }

    #[inline]
    fn is_3d(&self) -> bool {
        self.sim_dim == SimDimension::Mode3D
    }

    #[inline]
    fn active_world_len(&self) -> usize {
        if self.is_3d() {
            self.world3d.len()
        } else {
            self.world.len()
        }
    }

    #[inline]
    fn active_time_us(&self) -> f32 {
        if self.is_3d() {
            self.world3d.time_us
        } else {
            self.world.time_us
        }
    }

    #[inline]
    fn active_last_dt(&self) -> f32 {
        if self.is_3d() {
            self.world3d.last_dt
        } else {
            self.world.last_dt
        }
    }

    #[inline]
    fn active_cfl_dt(&self) -> f32 {
        if self.is_3d() {
            self.world3d.compute_cfl_dt()
        } else {
            self.world.compute_cfl_dt()
        }
    }

    fn set_sim_dimension(&mut self, dim: SimDimension) {
        if self.sim_dim == dim && self.phase != SimPhase::BakedPlayback {
            return;
        }
        self.cancel_bake_job();
        self.sim_dim = dim;
        self.phase = SimPhase::Staging;
        self.paused = false;
        self.canvas_drag = None;
        self.last_render_key = None;
        self.last_render_key_3d = None;
        self.last_render_key_baked = None;
        self.pinned_probe_idx = None;
        self.pinned_probe_3d_idx = None;
        self.last_laser_beam = None;
        self.last_laser_beam_3d = None;
        self.last_gravity_well = None;
        self.last_gravity_well_3d = None;
        self.rebuild_staging_world();
        if self.is_3d() {
            self.cam3d.apply_preset(ViewPreset3D::Iso34);
            self.cam3d.fit_world(&self.world3d);
            self.set_toast(format!(
                "Switched to 3D Volumetric Mode ({} particles, dx={:.2} cm)",
                self.world3d.len(),
                self.world3d.dx
            ));
        } else {
            self.set_toast(format!(
                "Switched to 2D Continuum Mode ({} particles)",
                self.world.len()
            ));
        }
    }

    fn update_camera_tracking(&mut self, wall_dt: f32) {
        if self.phase != SimPhase::Running
            || self.paused
            || matches!(
                self.canvas_drag,
                Some(CanvasDrag::PanCamera | CanvasDrag::Orbit3D | CanvasDrag::Pan3D)
            )
            || self.camera_track == CameraTrackMode::Free
            || self.active_world_len() == 0
        {
            return;
        }
        if self.is_3d() {
            let target = match self.camera_track {
                CameraTrackMode::Free => return,
                CameraTrackMode::FollowCom => {
                    let mut tot_m = 0.0f32;
                    let mut com = Vec3::ZERO;
                    for i in 0..self.world3d.len() {
                        if self.world3d.det_state[i] == 2 {
                            continue;
                        }
                        let p = self.world3d.pos[i];
                        if p.is_finite() {
                            let m = self.world3d.mass[i];
                            tot_m += m;
                            com += p * m;
                        }
                    }
                    if tot_m > 0.0 { Some(com / tot_m) } else { None }
                }
                CameraTrackMode::FollowFastest => {
                    let mut max_v2 = 0.0f32;
                    for i in 0..self.world3d.len() {
                        if self.world3d.det_state[i] != 2 && self.world3d.pos[i].is_finite() {
                            max_v2 = max_v2.max(self.world3d.vel[i].length_squared());
                        }
                    }
                    let thresh2 = 0.25 * max_v2;
                    if max_v2 > 1e-6 {
                        let mut tot_m = 0.0f32;
                        let mut com = Vec3::ZERO;
                        for i in 0..self.world3d.len() {
                            if self.world3d.det_state[i] != 2
                                && self.world3d.pos[i].is_finite()
                                && self.world3d.vel[i].length_squared() >= thresh2
                            {
                                let m = self.world3d.mass[i];
                                tot_m += m;
                                com += self.world3d.pos[i] * m;
                            }
                        }
                        if tot_m > 0.0 { Some(com / tot_m) } else { None }
                    } else {
                        None
                    }
                }
            };
            if let Some(tgt) = target {
                let alpha = (wall_dt * 7.5).clamp(0.02, 0.55);
                self.cam3d.target = self.cam3d.target.lerp(tgt, alpha);
            }
            return;
        }
        let target = match self.camera_track {
            CameraTrackMode::Free => return,
            CameraTrackMode::FollowCom => {
                let mut tot_m = 0.0f32;
                let mut com = Vec2::ZERO;
                for i in 0..self.world.len() {
                    if self.world.det_state[i] == 2 {
                        continue;
                    }
                    let p = self.world.pos[i];
                    if p.is_finite() {
                        let m = self.world.mass[i];
                        tot_m += m;
                        com += p * m;
                    }
                }
                if tot_m > 0.0 { Some(com / tot_m) } else { None }
            }
            CameraTrackMode::FollowFastest => {
                let mut max_v2 = 0.0f32;
                for i in 0..self.world.len() {
                    if self.world.det_state[i] != 2 && self.world.pos[i].is_finite() {
                        max_v2 = max_v2.max(self.world.vel[i].length_squared());
                    }
                }
                let thresh2 = 0.25 * max_v2;
                if max_v2 > 1e-6 {
                    let mut tot_m = 0.0f32;
                    let mut com = Vec2::ZERO;
                    for i in 0..self.world.len() {
                        if self.world.det_state[i] != 2
                            && self.world.pos[i].is_finite()
                            && self.world.vel[i].length_squared() >= thresh2
                        {
                            let m = self.world.mass[i];
                            tot_m += m;
                            com += self.world.pos[i] * m;
                        }
                    }
                    if tot_m > 0.0 { Some(com / tot_m) } else { None }
                } else {
                    None
                }
            }
        };
        if let Some(tgt) = target {
            let alpha = (wall_dt * 7.5).clamp(0.02, 0.55);
            self.cam.center = self.cam.center.lerp(tgt, alpha);
        }
    }

    fn apply_live_tool_continuous(&mut self, world_p: Vec2) {
        let dt_eff = (self.wall_dt_last.clamp(0.002, 0.033) * 1.8).min(0.055);
        match self.canvas_drag {
            Some(CanvasDrag::UseToolBrush { body_id }) => {
                self.timeline.commit_branch(&mut self.world);
                self.world.paint_matter_disc(
                    world_p,
                    self.tool_radius,
                    self.brush_mat,
                    Vec2::ZERO,
                    Some(self.brush_temp_k),
                    body_id,
                );
            }
            Some(CanvasDrag::UseToolErase) => {
                self.timeline.commit_branch(&mut self.world);
                let (removed, remap) = self.world.erase_matter_disc(world_p, self.tool_radius);
                if removed > 0 {
                    self.gauges.remap_indices(&remap);
                }
            }
            Some(CanvasDrag::UseToolLaser) => {
                self.timeline.commit_branch(&mut self.world);
                let dir = Vec2::from_angle(self.laser_angle_deg.to_radians());
                let origin = world_p - dir * 160.0;
                let beam_r = (0.45 * self.tool_radius).max(0.55);
                let hit = self
                    .world
                    .apply_thermal_laser(origin, dir, beam_r, self.laser_power, dt_eff);
                let end = hit.unwrap_or_else(|| world_p + dir * 180.0);
                self.last_laser_beam = Some((origin, end));
            }
            Some(CanvasDrag::UseToolGravity { repel }) => {
                self.timeline.commit_branch(&mut self.world);
                let strength = if repel {
                    -self.gravity_strength
                } else {
                    self.gravity_strength
                };
                self.world
                    .apply_gravity_well(world_p, strength, self.gravity_swirl, dt_eff);
                self.last_gravity_well = Some((world_p, repel));
            }
            _ => {}
        }
    }

    fn apply_live_tool_continuous_3d(&mut self, world_p: Vec3, ray_origin: Vec3, ray_dir: Vec3) {
        let dt_eff = (self.wall_dt_last.clamp(0.002, 0.033) * 1.8).min(0.055);
        match self.canvas_drag {
            Some(CanvasDrag::UseToolBrush { body_id }) => {
                self.timeline3d.commit_branch(&mut self.world3d);
                self.world3d.paint_matter_sphere(
                    world_p,
                    self.tool_radius,
                    self.brush_mat,
                    Vec3::ZERO,
                    Some(self.brush_temp_k),
                    body_id,
                );
            }
            Some(CanvasDrag::UseToolErase) => {
                self.timeline3d.commit_branch(&mut self.world3d);
                self.world3d.erase_matter_sphere(world_p, self.tool_radius);
            }
            Some(CanvasDrag::UseToolLaser) => {
                self.timeline3d.commit_branch(&mut self.world3d);
                let beam_r = (0.45 * self.tool_radius).max(0.9);
                let hit = self.world3d.apply_thermal_laser(
                    ray_origin,
                    ray_dir,
                    beam_r,
                    self.laser_power,
                    dt_eff,
                );
                let end = hit.unwrap_or_else(|| world_p + ray_dir * 40.0);
                self.last_laser_beam_3d = Some((ray_origin + ray_dir * 2.0, end));
            }
            Some(CanvasDrag::UseToolGravity { repel }) => {
                self.timeline3d.commit_branch(&mut self.world3d);
                let strength = if repel {
                    -self.gravity_strength
                } else {
                    self.gravity_strength
                };
                let (_, _, _, forward) = self.cam3d.basis();
                self.world3d.apply_gravity_well(
                    world_p,
                    strength,
                    self.gravity_swirl,
                    forward,
                    dt_eff,
                );
                self.last_gravity_well_3d = Some((world_p, repel));
            }
            _ => {}
        }
    }

    fn advance_physics_steps(&mut self, steps: usize, dt: f32) {
        if self.is_3d() {
            if steps == 0 || self.world3d.len() == 0 {
                return;
            }
            self.timeline3d.commit_branch(&mut self.world3d);
            #[cfg(not(target_arch = "wasm32"))]
            if self.use_vulkan_gpu {
                if let Some(vk3) = &mut self.vulkan_engine_3d {
                    vk3.step_batch(&mut self.world3d, steps, dt);
                    self.timeline3d.maybe_record(&self.world3d);
                    self.check_cinematic_triggers();
                    return;
                }
            }
            self.world3d.gpu_dirty = true;
            for _ in 0..steps {
                self.world3d.step(dt);
            }
            self.timeline3d.maybe_record(&self.world3d);
            self.check_cinematic_triggers();
            return;
        }
        if steps == 0 || self.world.len() == 0 {
            return;
        }
        self.timeline.commit_branch(&mut self.world);
        #[cfg(not(target_arch = "wasm32"))]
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
        for _ in 0..steps {
            self.world.step(dt);
        }
        self.gauges.record_now(&self.world);
        self.timeline.maybe_record(&self.world);
        self.check_cinematic_triggers();
    }

    /// Adaptive Courant-safe chunked sub-stepping: refreshes `compute_cfl_dt()` every 4 substeps
    /// so sudden impacts, detonations, or rapid speed-slider changes never overrun CFL mid-batch.
    fn advance_physics_steps_chunked(&mut self, total_steps: usize, dt_mult: f32) {
        if self.is_3d() {
            if total_steps == 0 || self.world3d.len() == 0 {
                return;
            }
            self.timeline3d.commit_branch(&mut self.world3d);
            let mut rem = total_steps;
            let mult = dt_mult.clamp(0.25, 1.0);
            #[cfg(not(target_arch = "wasm32"))]
            if self.use_vulkan_gpu && self.vulkan_engine_3d.is_some() {
                if let Some(vk3) = &mut self.vulkan_engine_3d {
                    while rem > 0 {
                        let chunk = rem.min(4);
                        let dt = (self.world3d.compute_cfl_dt() * mult).max(0.00025);
                        vk3.step_batch(&mut self.world3d, chunk, dt);
                        rem -= chunk;
                    }
                }
                self.timeline3d.maybe_record(&self.world3d);
                self.check_cinematic_triggers();
                return;
            }
            let step_budget = Instant::now();
            self.world3d.gpu_dirty = true;
            while rem > 0 {
                let chunk = rem.min(2);
                let dt = (self.world3d.compute_cfl_dt() * mult).max(0.00025);
                for _ in 0..chunk {
                    self.world3d.step(dt);
                }
                rem -= chunk;
                if step_budget.elapsed().as_secs_f32() > 0.024 {
                    break;
                }
            }
            self.timeline3d.maybe_record(&self.world3d);
            self.check_cinematic_triggers();
            return;
        }
        if total_steps == 0 || self.world.len() == 0 {
            return;
        }
        self.timeline.commit_branch(&mut self.world);
        let mut rem = total_steps;
        let mult = dt_mult.clamp(0.25, 1.0);
        #[cfg(not(target_arch = "wasm32"))]
        if self.use_vulkan_gpu && self.vulkan_engine.is_some() {
            if let Some(vk) = &mut self.vulkan_engine {
                while rem > 0 {
                    let chunk = rem.min(4);
                    let dt = (self.world.compute_cfl_dt() * mult).max(0.00015);
                    vk.step_batch(&mut self.world, chunk, dt);
                    rem -= chunk;
                }
            }
            self.gauges.record_now(&self.world);
            self.timeline.maybe_record(&self.world);
            self.check_cinematic_triggers();
            return;
        }
        let step_budget = Instant::now();
        self.world.gpu_dirty = true;
        while rem > 0 {
            let chunk = rem.min(4);
            let dt = (self.world.compute_cfl_dt() * mult).max(0.00015);
            for _ in 0..chunk {
                self.world.step(dt);
            }
            rem -= chunk;
            if cfg!(target_arch = "wasm32") && step_budget.elapsed().as_secs_f32() > 0.022 {
                break;
            }
        }
        self.gauges.record_now(&self.world);
        self.timeline.maybe_record(&self.world);
        self.check_cinematic_triggers();
    }

    fn has_unreacted_energetics(&self) -> bool {
        if self.is_3d() {
            for i in 0..self.world3d.len() {
                let mat = self.world3d.mat[i];
                if (mat.props().is_energetic && mat != MaterialId::ImpactFuze
                    || mat == MaterialId::ThermitePyro)
                    && self.world3d.det_state[i] == 0
                {
                    return true;
                }
            }
            return false;
        }
        for i in 0..self.world.len() {
            let mat = self.world.mat[i];
            if (mat.props().is_energetic && mat != MaterialId::ImpactFuze || mat == MaterialId::ThermitePyro)
                && self.world.det_state[i] == 0
            {
                return true;
            }
        }
        false
    }

    fn command_detonate_now(&mut self, cursor_radius_only: bool) {
        if self.active_world_len() == 0 {
            return;
        }
        if self.phase == SimPhase::Staging {
            self.start_simulation();
        }
        let n = if self.is_3d() {
            self.timeline3d.commit_branch(&mut self.world3d);
            let filter = if cursor_radius_only {
                self.hover_world_pos_3d
                    .map(|p| (p, (self.tool_radius * 3.0).max(8.0)))
            } else {
                None
            };
            self.world3d.detonate_explosives(filter)
        } else {
            self.timeline.commit_branch(&mut self.world);
            let filter = if cursor_radius_only {
                self.hover_world_pos.map(|p| (p, (self.tool_radius * 3.0).max(6.0)))
            } else {
                None
            };
            self.world.detonate_explosives(filter)
        };
        if n > 0 {
            self.paused = false;
            self.set_toast(format!("Detonated {n} energetic charge cell(s)!"));
        } else {
            self.set_toast("No unreacted high explosives found");
        }
    }

    fn check_cinematic_triggers(&mut self) {
        let (det_now, last_hist) = if self.is_3d() {
            (self.world3d.detonated_count, self.world3d.history.last().copied())
        } else {
            (self.world.detonated_count, self.world.history.last().copied())
        };
        let new_det = det_now > self.prev_detonated_count + 3;
        self.prev_detonated_count = det_now;
        if let Some(s) = last_hist {
            self.peak_press_gpa_session = self.peak_press_gpa_session.max(s.peak_pressure_gpa);
            self.peak_vel_kms_session = self.peak_vel_kms_session.max(s.max_speed_kms);
        }
        let peak_p = last_hist.map(|s| s.peak_pressure_gpa).unwrap_or(0.0);
        if (new_det || peak_p > 18.0) && self.auto_slowmo && self.slowmo_timer <= 0.05 {
            self.slowmo_timer = 0.45;
        }
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.status_toast = Some((msg.into(), Instant::now()));
    }

    fn export_png_now(&mut self) {
        let (w, h, px) = if self.phase == SimPhase::BakedPlayback {
            (
                self.baked_canvas.width,
                self.baked_canvas.height,
                &self.baked_canvas.pixels,
            )
        } else if self.is_3d() {
            (self.canvas3d.width, self.canvas3d.height, &self.canvas3d.pixels)
        } else {
            (self.canvas.width, self.canvas.height, &self.canvas.pixels)
        };
        let prefix = if self.phase == SimPhase::BakedPlayback {
            self.baked_anim
                .as_ref()
                .map_or(self.preset.title(), |a| a.name.as_str())
        } else {
            self.preset.title()
        };
        match export_viewport_png(prefix, w, h, px) {
            Ok(path) => self.set_toast(format!("Saved PNG capture: {}", path.display())),
            Err(e) => self.set_toast(format!("PNG export failed: {e}")),
        }
    }

    fn export_csv_now(&mut self) {
        match export_telemetry_csv(self.preset.title(), &self.world, &self.gauges) {
            Ok(path) => self.set_toast(format!("Exported CSV waveforms: {}", path.display())),
            Err(e) => self.set_toast(format!("CSV export failed: {e}")),
        }
    }

    fn toggle_or_save_gif_now(&mut self) {
        if self.gif_recording {
            self.gif_recording = false;
            let frames = std::mem::take(&mut self.gif_frames);
            match export_animated_gif(self.preset.title(), &frames, 5) {
                Ok(path) => self.set_toast(format!("Saved GIF ({} frames): {}", frames.len(), path.display())),
                Err(e) => self.set_toast(format!("GIF export failed: {e}")),
            }
        } else {
            self.gif_frames.clear();
            self.last_gif_capture_step = 0;
            self.gif_recording = true;
            self.set_toast("Recording live viewport GIF (up to 120 frames)...");
        }
    }

    fn export_replay_gif_now(&mut self) {
        if self.is_3d() {
            if self.timeline3d.keyframes.is_empty() {
                self.set_toast("No 3D timeline keyframes recorded yet");
                return;
            }
            let mut replay_w = ContinuumWorld3D::new(self.world3d.dx);
            let mut scratch = PixelCanvas3D::new();
            let rw = 480usize;
            let rh = 300usize;
            let max_frames = self.timeline3d.keyframes.len().min(64);
            let stride = (self.timeline3d.keyframes.len() / max_frames).max(1);
            let opts = Render3DOpts {
                vis_mode: self.vis_mode,
                show_starfield: self.show_starfield,
                show_grid: self.show_grid_3d,
                cutaway_enabled: self.cutaway_3d,
                cutaway_z: self.cutaway_z,
            };
            let mut frames = Vec::with_capacity(max_frames);
            for kf in self.timeline3d.keyframes.iter().step_by(stride).take(max_frames) {
                replay_w.restore_snapshot(kf, false);
                scratch.render(&replay_w, &self.cam3d, rw, rh, opts);
                frames.push(quantize_rgba_downsampled(&scratch.pixels, rw, rh, 480));
            }
            match export_animated_gif(self.preset.title(), &frames, 6) {
                Ok(path) => self.set_toast(format!(
                    "Exported 3D Replay GIF ({} frames): {}",
                    frames.len(),
                    path.display()
                )),
                Err(e) => self.set_toast(format!("Replay GIF export failed: {e}")),
            }
            return;
        }
        if self.timeline.keyframes.is_empty() {
            self.set_toast("No timeline keyframes recorded yet");
            return;
        }
        let mut replay_world = ContinuumWorld::new(self.world.dx);
        replay_world.self_gravity = self.world.self_gravity;
        replay_world.grav_g = self.world.grav_g;
        replay_world.down_gravity = self.world.down_gravity;
        let mut scratch_canvas = PixelCanvas::new();
        let rw = 480usize;
        let rh = 300usize;
        let max_frames = self.timeline.keyframes.len().min(96);
        let stride = (self.timeline.keyframes.len() / max_frames).max(1);
        let mut frames = Vec::with_capacity(max_frames);
        for kf in self.timeline.keyframes.iter().step_by(stride).take(max_frames) {
            replay_world.restore_snapshot(kf, false);
            scratch_canvas.render_with_opts(
                &replay_world,
                &self.cam,
                rw,
                rh,
                self.vis_mode,
                false,
                self.show_starfield,
            );
            frames.push(quantize_rgba_downsampled(&scratch_canvas.pixels, rw, rh, 480));
        }
        match export_animated_gif(self.preset.title(), &frames, 6) {
            Ok(path) => self.set_toast(format!("Exported Replay GIF ({} frames): {}", frames.len(), path.display())),
            Err(e) => self.set_toast(format!("Replay GIF export failed: {e}")),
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
                let mut cloned = ContinuumWorld3D::new(self.world3d.dx);
                cloned.self_gravity = self.world3d.self_gravity;
                cloned.grav_g = self.world3d.grav_g;
                cloned.down_gravity = self.world3d.down_gravity;
                let snap = self.world3d.capture_snapshot();
                cloned.restore_snapshot(&snap, false);
                cloned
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
                let mut cloned = ContinuumWorld::new(self.world.dx);
                cloned.self_gravity = self.world.self_gravity;
                cloned.grav_g = self.world.grav_g;
                cloned.down_gravity = self.world.down_gravity;
                let snap = self.world.capture_snapshot();
                cloned.restore_snapshot(&snap, false);
                cloned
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

        let mut anim = BakedAnimation::new(
            self.preset.title(),
            is_3d,
            dx,
            self.bake_fps,
            self.vis_mode,
        );
        match &world {
            BakeWorld::W2D(w2) => anim.push_from_world_2d(w2),
            BakeWorld::W3D(w3) => anim.push_from_world_3d(w3),
        }

        let total_frames = self.bake_frames.clamp(2, 600);
        let substeps_per_frame = self.bake_substeps.clamp(1, 32);
        if self.phase == SimPhase::Running {
            self.paused = true;
        }
        self.bake_job = Some(BakeJob {
            world,
            anim,
            total_frames,
            substeps_per_frame,
            auto_export_mp4,
            started_at: Instant::now(),
        });
        self.set_toast(format!(
            "Baking {} frames ({} substeps/f){}...",
            total_frames,
            substeps_per_frame,
            if auto_export_mp4 { " -> MP4" } else { "" }
        ));
    }

    fn tick_bake_job(&mut self) {
        let Some(mut job) = self.bake_job.take() else {
            return;
        };
        let budget = Instant::now();
        while job.anim.frames.len() < job.total_frames {
            let mut rem = job.substeps_per_frame;
            match &mut job.world {
                BakeWorld::W3D(w3) => {
                    #[cfg(not(target_arch = "wasm32"))]
                    let stepped_gpu = if self.use_vulkan_gpu {
                        if let Some(vk3) = &mut self.vulkan_engine_3d {
                            while rem > 0 {
                                let chunk = rem.min(4);
                                let dt = w3.compute_cfl_dt().max(0.00025);
                                vk3.step_batch(w3, chunk, dt);
                                rem -= chunk;
                            }
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    #[cfg(target_arch = "wasm32")]
                    let stepped_gpu = false;
                    if !stepped_gpu {
                        w3.gpu_dirty = true;
                        while rem > 0 {
                            let chunk = rem.min(4);
                            let dt = w3.compute_cfl_dt().max(0.00025);
                            for _ in 0..chunk {
                                w3.step(dt);
                            }
                            rem -= chunk;
                        }
                    }
                    job.anim.push_from_world_3d(w3);
                }
                BakeWorld::W2D(w2) => {
                    #[cfg(not(target_arch = "wasm32"))]
                    let stepped_gpu = if self.use_vulkan_gpu {
                        if let Some(vk) = &mut self.vulkan_engine {
                            while rem > 0 {
                                let chunk = rem.min(4);
                                let dt = w2.compute_cfl_dt().max(0.00015);
                                vk.step_batch(w2, chunk, dt);
                                rem -= chunk;
                            }
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    #[cfg(target_arch = "wasm32")]
                    let stepped_gpu = false;
                    if !stepped_gpu {
                        w2.gpu_dirty = true;
                        while rem > 0 {
                            let chunk = rem.min(4);
                            let dt = w2.compute_cfl_dt().max(0.00015);
                            for _ in 0..chunk {
                                w2.step(dt);
                            }
                            rem -= chunk;
                        }
                    }
                    job.anim.push_from_world_2d(w2);
                }
            }
            if budget.elapsed().as_secs_f32() > 0.024 {
                break;
            }
        }

        if job.anim.frames.len() >= job.total_frames {
            self.world.gpu_dirty = true;
            self.world3d.gpu_dirty = true;
            let elapsed = job.started_at.elapsed().as_secs_f32();
            let n_frames = job.anim.frames.len();
            let mem_mb = job.anim.approx_mem_mb();
            let auto_mp4 = job.auto_export_mp4;
            self.set_baked_animation(job.anim, true);
            if auto_mp4 {
                self.export_baked_mp4_now();
            } else {
                self.set_toast(format!(
                    "Baked {n_frames} frames ({mem_mb:.1} MB) in {elapsed:.1}s — Zero-lag movable playback active"
                ));
            }
        } else {
            self.bake_job = Some(job);
        }
    }

    fn set_baked_animation(&mut self, anim: BakedAnimation, enter_player: bool) {
        self.baked_anim_id = self.baked_anim_id.wrapping_add(1);
        self.baked_anim = Some(anim);
        self.baked_frame_f = 0.0;
        self.baked_playing = true;
        self.last_render_key_baked = None;
        if enter_player {
            self.phase = SimPhase::BakedPlayback;
            self.canvas_drag = None;
            self.tab = WorkspaceTab::Simulation;
        }
    }

    fn fit_camera_to_baked(&mut self) {
        let Some(anim) = &self.baked_anim else {
            return;
        };
        let (center, r_rms) = anim.bounds_center_radius();
        if anim.is_3d {
            self.cam3d.target = center;
            self.cam3d.distance = (r_rms * 3.8).clamp(24.0, 420.0);
        } else {
            let vw = self.baked_canvas.width.max(self.canvas.width).max(800) as f32;
            let vh = self.baked_canvas.height.max(self.canvas.height).max(600) as f32;
            self.cam.center = Vec2::new(center.x, center.y);
            self.cam.zoom = (vw.min(vh * 1.35) / (4.6 * r_rms)).clamp(0.35, 80.0);
        }
    }

    fn enter_baked_playback(&mut self) {
        if self.baked_anim.is_some() {
            self.phase = SimPhase::BakedPlayback;
            self.canvas_drag = None;
            self.last_render_key_baked = None;
            self.tab = WorkspaceTab::Simulation;
        }
    }

    fn exit_baked_playback(&mut self) {
        self.phase = if self.active_time_us() > 0.0 {
            SimPhase::Running
        } else {
            SimPhase::Staging
        };
        if self.phase == SimPhase::Running {
            self.paused = true;
        }
        self.canvas_drag = None;
        self.last_render_key = None;
        self.last_render_key_3d = None;
    }

    fn build_baked_from_timeline(&self) -> Option<BakedAnimation> {
        if self.is_3d() {
            if self.timeline3d.keyframes.len() < 2 {
                return None;
            }
            let mut replay_w = ContinuumWorld3D::new(self.world3d.dx);
            replay_w.self_gravity = self.world3d.self_gravity;
            replay_w.grav_g = self.world3d.grav_g;
            replay_w.down_gravity = self.world3d.down_gravity;
            let mut anim = BakedAnimation::new(
                self.preset.title(),
                true,
                self.world3d.dx,
                self.bake_fps,
                self.vis_mode,
            );
            for kf in &self.timeline3d.keyframes {
                replay_w.restore_snapshot(kf, false);
                anim.push_from_world_3d(&replay_w);
            }
            Some(anim)
        } else {
            if self.timeline.keyframes.len() < 2 {
                return None;
            }
            let mut replay_w = ContinuumWorld::new(self.world.dx);
            replay_w.self_gravity = self.world.self_gravity;
            replay_w.grav_g = self.world.grav_g;
            replay_w.down_gravity = self.world.down_gravity;
            let mut anim = BakedAnimation::new(
                self.preset.title(),
                false,
                self.world.dx,
                self.bake_fps,
                self.vis_mode,
            );
            for kf in &self.timeline.keyframes {
                replay_w.restore_snapshot(kf, false);
                anim.push_from_world_2d(&replay_w);
            }
            Some(anim)
        }
    }

    fn export_baked_mp4_now(&mut self) {
        let fallback = if self.baked_anim.is_none() {
            self.build_baked_from_timeline()
        } else {
            None
        };
        let Some(anim) = self.baked_anim.as_ref().or(fallback.as_ref()) else {
            self.set_toast("Bake frames first (or run simulation to record timeline)");
            return;
        };
        let (vp_w, vp_h) = if self.phase == SimPhase::BakedPlayback && self.baked_canvas.width > 0 {
            (self.baked_canvas.width, self.baked_canvas.height)
        } else if anim.is_3d && self.canvas3d.width > 0 {
            (self.canvas3d.width, self.canvas3d.height)
        } else if self.canvas.width > 0 {
            (self.canvas.width, self.canvas.height)
        } else {
            (1280, 720)
        };
        let (w, h) = self.mp4_res.dimensions(vp_w, vp_h);
        let opts3d = Render3DOpts {
            vis_mode: anim.vis_mode,
            show_starfield: self.show_starfield,
            show_grid: self.show_grid_3d,
            cutaway_enabled: self.cutaway_3d,
            cutaway_z: self.cutaway_z,
        };
        let n_frames = anim.frames.len();
        let fps = anim.fps;
        match export_baked_mp4(anim, &self.cam, &self.cam3d, opts3d, self.show_starfield, w, h, fps)
        {
            Ok(path) => self.set_toast(format!(
                "Exported MP4 ({w}x{h}, {n_frames}f @ {fps}fps): {}",
                path.display()
            )),
            Err(e) => self.set_toast(format!("MP4 export failed: {e}")),
        }
    }

    fn save_baked_rplay_now(&mut self) {
        let fallback = if self.baked_anim.is_none() {
            self.build_baked_from_timeline()
        } else {
            None
        };
        let Some(anim) = self.baked_anim.as_ref().or(fallback.as_ref()) else {
            self.set_toast("Bake frames first (or run simulation to record timeline)");
            return;
        };
        let n_frames = anim.frames.len();
        let res = save_baked_rplay(anim);
        self.saved_rplays = list_saved_rplays();
        match res {
            Ok(path) => self.set_toast(format!(
                "Saved Movable Replay ({n_frames}f): {}",
                path.display()
            )),
            Err(e) => self.set_toast(format!("Replay save failed: {e}")),
        }
    }

    fn export_movable_html_now(&mut self) {
        let fallback = if self.baked_anim.is_none() {
            self.build_baked_from_timeline()
        } else {
            None
        };
        let Some(anim) = self.baked_anim.as_ref().or(fallback.as_ref()) else {
            self.set_toast("Bake frames first (or run simulation to record timeline)");
            return;
        };
        let n_frames = anim.frames.len();
        match export_movable_html(anim) {
            Ok(path) => self.set_toast(format!(
                "Exported Standalone Movable HTML ({n_frames}f): {}",
                path.display()
            )),
            Err(e) => self.set_toast(format!("Movable HTML export failed: {e}")),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load_baked_rplay_now(&mut self, path: &std::path::Path) {
        self.cancel_bake_job();
        match load_baked_rplay(path) {
            Ok(anim) => {
                let n = anim.frames.len();
                let mem = anim.approx_mem_mb();
                let tag = if anim.is_3d { "3D" } else { "2D" };
                let name = anim.name.clone();
                self.set_baked_animation(anim, true);
                self.fit_camera_to_baked();
                self.set_toast(format!(
                    "Loaded {tag} Movable Replay '{name}' ({n}f, {mem:.1} MB) — Zero-lag playback"
                ));
            }
            Err(e) => self.set_toast(format!("Load .rplay failed: {e}")),
        }
    }

    fn fit_camera_to_world(&mut self) {
        if self.phase == SimPhase::BakedPlayback {
            self.fit_camera_to_baked();
            return;
        }
        if self.is_3d() {
            self.cam3d.fit_world(&self.world3d);
            return;
        }
        if self.world.len() == 0 {
            self.cam.center = Vec2::ZERO;
            self.cam.zoom = 12.5;
            return;
        }
        let mut tot_m = 0.0f32;
        let mut com = Vec2::ZERO;
        for i in 0..self.world.len() {
            if self.world.det_state[i] == 2 {
                continue;
            }
            let p = self.world.pos[i];
            if p.is_finite() {
                let m = self.world.mass[i];
                tot_m += m;
                com += p * m;
            }
        }
        if tot_m <= 0.0 {
            self.cam.center = Vec2::ZERO;
            self.cam.zoom = 12.5;
            return;
        }
        com /= tot_m;
        let mut r2_sum = 0.0f32;
        for i in 0..self.world.len() {
            if self.world.det_state[i] == 2 {
                continue;
            }
            let p = self.world.pos[i];
            if p.is_finite() {
                r2_sum += self.world.mass[i] * (p - com).length_squared();
            }
        }
        let r_rms = (r2_sum / tot_m).sqrt().max(6.0);
        let span_cm = 4.6 * r_rms;
        let vw = (self.canvas.width.max(800)) as f32;
        let vh = (self.canvas.height.max(600)) as f32;
        self.cam.center = com;
        self.cam.zoom = (vw.min(vh * 1.35) / span_cm).clamp(0.35, 80.0);
    }

    fn is_in_blueprint_cad(&self) -> bool {
        (self.tab == WorkspaceTab::Targets && self.target_submode == BuilderSubMode::BlueprintCad)
            || (self.tab == WorkspaceTab::Projectiles
                && self.proj_submode == BuilderSubMode::BlueprintCad)
    }

    fn can_undo_active(&self) -> bool {
        if self.tab == WorkspaceTab::Targets && self.target_submode == BuilderSubMode::BlueprintCad
        {
            self.target_bp_editor.can_undo()
        } else if self.tab == WorkspaceTab::Projectiles
            && self.proj_submode == BuilderSubMode::BlueprintCad
        {
            self.proj_bp_editor.can_undo()
        } else {
            self.phase == SimPhase::Staging && !self.undo_stack.is_empty()
        }
    }

    fn can_redo_active(&self) -> bool {
        if self.tab == WorkspaceTab::Targets && self.target_submode == BuilderSubMode::BlueprintCad
        {
            self.target_bp_editor.can_redo()
        } else if self.tab == WorkspaceTab::Projectiles
            && self.proj_submode == BuilderSubMode::BlueprintCad
        {
            self.proj_bp_editor.can_redo()
        } else {
            self.phase == SimPhase::Staging && !self.redo_stack.is_empty()
        }
    }

    fn undo_active(&mut self) {
        if self.tab == WorkspaceTab::Targets && self.target_submode == BuilderSubMode::BlueprintCad
        {
            self.target_bp_editor.undo();
        } else if self.tab == WorkspaceTab::Projectiles
            && self.proj_submode == BuilderSubMode::BlueprintCad
        {
            self.proj_bp_editor.undo();
        } else {
            self.undo();
        }
    }

    fn redo_active(&mut self) {
        if self.tab == WorkspaceTab::Targets && self.target_submode == BuilderSubMode::BlueprintCad
        {
            self.target_bp_editor.redo();
        } else if self.tab == WorkspaceTab::Projectiles
            && self.proj_submode == BuilderSubMode::BlueprintCad
        {
            self.proj_bp_editor.redo();
        } else {
            self.redo();
        }
    }

    fn snapshot(&self) -> SceneSnapshot {
        SceneSnapshot {
            scene: self.scene.clone(),
            selection: self.selection,
        }
    }

    fn push_undo(&mut self, snap: SceneSnapshot) {
        if self.undo_stack.last().is_some_and(|s| s.scene == snap.scene) {
            return;
        }
        if self.undo_stack.len() >= 64 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(snap);
        self.redo_stack.clear();
    }

    fn flush_pending_ui_undo(&mut self) {
        if let Some(base) = self.ui_edit_baseline.take() {
            if base.scene != self.scene {
                self.push_undo(base);
            }
        }
    }

    fn undo(&mut self) {
        if self.phase != SimPhase::Staging {
            return;
        }
        self.flush_pending_ui_undo();
        self.pending_drag_undo = None;
        self.canvas_drag = None;
        let Some(prev) = self.undo_stack.pop() else {
            return;
        };
        let cur = self.snapshot();
        if self.redo_stack.len() >= 64 {
            self.redo_stack.remove(0);
        }
        self.redo_stack.push(cur);
        self.scene = prev.scene;
        self.selection = prev.selection;
        self.rebuild_staging_world();
    }

    fn redo(&mut self) {
        if self.phase != SimPhase::Staging {
            return;
        }
        self.flush_pending_ui_undo();
        self.pending_drag_undo = None;
        self.canvas_drag = None;
        let Some(next) = self.redo_stack.pop() else {
            return;
        };
        let cur = self.snapshot();
        if self.undo_stack.len() >= 64 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(cur);
        self.scene = next.scene;
        self.selection = next.selection;
        self.rebuild_staging_world();
    }

    fn rebuild_staging_world(&mut self) {
        if self.is_3d() {
            self.world3d = build_world_3d_from_scene(&self.scene, self.resolution.dx_3d());
            self.timeline3d.reset_with_world(&self.world3d);
            self.pinned_probe_3d_idx = None;
        } else {
            self.world = self.scene.build_world(self.resolution.dx());
            self.timeline.reset_with_world(&self.world);
            self.gauges.clear_waveforms_keep_pins(&self.world);
            self.pinned_probe_idx = None;
        }
        self.substep_accum = 0.0;
        self.peak_vel_kms_session = 0.0;
        self.peak_press_gpa_session = 0.0;
    }

    fn load_preset(&mut self, preset: ScenarioPreset) {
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
        self.canvas_drag = None;
        self.pending_drag_undo = None;
        self.ui_edit_baseline = None;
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
                self.cam.center = Vec2::new(2.0, 0.0);
                self.cam.zoom = 11.5;
            }
            ScenarioPreset::RocheLimitRingFormation
            | ScenarioPreset::BinaryPlanetInspiral
            | ScenarioPreset::GravitySlingshotOrbits => {
                self.cam.center = Vec2::ZERO;
                self.cam.zoom = 8.5;
            }
            ScenarioPreset::OceanMoonHyperImpact => {
                self.cam.center = Vec2::new(1.0, 0.0);
                self.cam.zoom = 9.5;
            }
            ScenarioPreset::KineticRodBunkerBuster
            | ScenarioPreset::EfpVsSpacedArmor
            | ScenarioPreset::OctolFragDemolition => {
                self.cam.center = Vec2::new(8.0, 0.0);
                self.cam.zoom = 11.5;
            }
            ScenarioPreset::EmptySpace => {
                self.cam.center = Vec2::ZERO;
                self.cam.zoom = 12.5;
            }
            _ => {
                self.cam.center = Vec2::new(2.0, 0.0);
                self.cam.zoom = 12.5;
            }
        }
    }

    fn start_simulation(&mut self) {
        self.cancel_bake_job();
        if self.phase == SimPhase::BakedPlayback {
            self.baked_playing = !self.baked_playing;
            return;
        }
        if self.phase == SimPhase::Staging {
            self.rebuild_staging_world();
            self.phase = SimPhase::Running;
            self.paused = false;
            self.prev_detonated_count = if self.is_3d() {
                self.world3d.detonated_count
            } else {
                self.world.detonated_count
            };
            self.slowmo_timer = 0.0;
            self.substep_accum = 0.0;
            self.tab = WorkspaceTab::Simulation;
        } else {
            self.paused = !self.paused;
        }
    }

    fn reset_to_staging(&mut self) {
        self.cancel_bake_job();
        self.phase = SimPhase::Staging;
        self.paused = false;
        self.canvas_drag = None;
        self.last_laser_beam = None;
        self.last_laser_beam_3d = None;
        self.last_gravity_well = None;
        self.last_gravity_well_3d = None;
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
        self.phase = SimPhase::Staging;
        self.paused = false;
        self.canvas_drag = None;
        self.last_laser_beam = None;
        self.last_gravity_well = None;
        self.slowmo_timer = 0.0;
        self.prev_detonated_count = 0;
        self.remnant_report = None;
        self.pending_drag_undo = None;
        self.ui_edit_baseline = None;
        self.gauges.clear();
        self.caliper_line = None;
        self.rebuild_staging_world();
    }

    fn current_target_template_mut(&mut self) -> &mut TargetSpec {
        match self.target_shape {
            TargetBuildShape::Line | TargetBuildShape::Rectangle => &mut self.target_box_template,
            TargetBuildShape::Ellipse | TargetBuildShape::Circle => &mut self.target_ellipse_template,
            TargetBuildShape::HollowRing => &mut self.target_ring_template,
            TargetBuildShape::TriangleWedge => &mut self.target_wedge_template,
            TargetBuildShape::CompositePlate => &mut self.target_comp_template,
            TargetBuildShape::LayeredPlanet => &mut self.target_planet_template,
        }
    }

    fn build_target_from_drag(&self, shape: TargetBuildShape, start: Vec2, end: Vec2) -> Option<TargetSpec> {
        let seg = end - start;
        let aligned_angle = |v: Vec2| -> f32 {
            let mut a = v.y.atan2(v.x).to_degrees() - 90.0;
            while a > 90.0 {
                a -= 180.0;
            }
            while a < -90.0 {
                a += 180.0;
            }
            a
        };

        match shape {
            TargetBuildShape::Line | TargetBuildShape::CompositePlate => {
                if seg.length() < 1.5 {
                    return None;
                }
                let mut spec = if shape == TargetBuildShape::Line {
                    self.target_box_template.clone()
                } else {
                    self.target_comp_template.clone()
                };
                spec.pos = 0.5 * (start + end);
                spec.angle_deg = aligned_angle(seg);
                match &mut spec.kind {
                    TargetKind::SolidBox { height, .. }
                    | TargetKind::CompositePlate { height, .. } => {
                        *height = seg.length();
                    }
                    _ => {}
                }
                Some(spec)
            }
            TargetBuildShape::Rectangle => {
                if seg.x.abs() < 1.5 || seg.y.abs() < 1.5 {
                    return None;
                }
                let mut spec = self.target_box_template.clone();
                spec.pos = 0.5 * (start + end);
                spec.angle_deg = 0.0;
                if let TargetKind::SolidBox { width, height, .. } = &mut spec.kind {
                    *width = seg.x.abs();
                    *height = seg.y.abs();
                }
                Some(spec)
            }
            TargetBuildShape::Ellipse => {
                if seg.x.abs() < 1.5 || seg.y.abs() < 1.5 {
                    return None;
                }
                let mut spec = self.target_ellipse_template.clone();
                spec.pos = 0.5 * (start + end);
                spec.angle_deg = 0.0;
                if let TargetKind::Ellipse { rx, ry, .. } = &mut spec.kind {
                    *rx = 0.5 * seg.x.abs();
                    *ry = 0.5 * seg.y.abs();
                }
                Some(spec)
            }
            TargetBuildShape::Circle => {
                let mut spec = self.target_ellipse_template.clone();
                spec.pos = start;
                spec.angle_deg = 0.0;
                let drag_r = seg.length();
                if let TargetKind::Ellipse { rx, ry, .. } = &mut spec.kind {
                    let r = if drag_r >= 1.2 { drag_r } else { *rx };
                    *rx = r;
                    *ry = r;
                    spec.name = format!("{} Circle", spec.name.split_whitespace().next().unwrap_or("Solid"));
                }
                Some(spec)
            }
            TargetBuildShape::HollowRing => {
                let mut spec = self.target_ring_template.clone();
                spec.pos = start;
                let drag_r = seg.length();
                if let TargetKind::HollowRing { outer_r, wall_thick, .. } = &mut spec.kind {
                    if drag_r >= 1.6 {
                        *outer_r = drag_r;
                        *wall_thick = (*wall_thick).min(0.8 * drag_r);
                    }
                }
                Some(spec)
            }
            TargetBuildShape::TriangleWedge => {
                if seg.x.abs() < 1.5 || seg.y.abs() < 1.5 {
                    return None;
                }
                let mut spec = self.target_wedge_template.clone();
                spec.pos = 0.5 * (start + end);
                spec.angle_deg = if seg.x >= 0.0 { 0.0 } else { 180.0 };
                if let TargetKind::TriangleWedge { width, height, .. } = &mut spec.kind {
                    *width = seg.x.abs();
                    *height = seg.y.abs();
                }
                Some(spec)
            }
            TargetBuildShape::LayeredPlanet => {
                let mut spec = self.target_planet_template.clone();
                spec.pos = start;
                let drag_r = seg.length();
                if drag_r >= 2.0 {
                    if let TargetKind::LayeredPlanet { shells } = &mut spec.kind {
                        let cur_r: f32 = shells.iter().map(|s| s.thickness).sum();
                        if cur_r > 0.1 {
                            let scale = drag_r / cur_r;
                            for s in shells.iter_mut() {
                                s.thickness *= scale;
                            }
                        }
                    }
                }
                Some(spec)
            }
        }
    }

    fn velocity_handle_world(pos: Vec2, vel: Vec2) -> Vec2 {
        let speed_kms = vel.length() * 10.0;
        let dir = if vel.length_squared() > 1e-10 {
            vel.normalize()
        } else {
            Vec2::X
        };
        let len = (4.5 + speed_kms.max(0.0).powf(0.65) * 2.2).clamp(5.0, 50.0);
        pos + dir * len
    }

    fn handle_hotkeys(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let in_cad = self.is_in_blueprint_cad();
        let mut do_undo = false;
        let mut do_redo = false;
        let mut do_save = false;
        let mut do_single_step: Option<f32> = None;
        let mut do_png = false;
        let mut do_detonate: Option<bool> = None;
        let mut do_pin_probe = false;
        let mut do_toggle_3d = false;
        let mut scrub_delta: i32 = 0;
        ctx.input(|inp| {
            let cmd = inp.modifiers.ctrl || inp.modifiers.command;
            if inp.key_pressed(Key::F1)
                || (inp.key_pressed(Key::Slash) && inp.modifiers.shift)
            {
                self.show_help_modal = !self.show_help_modal;
            }
            if inp.key_pressed(Key::F3) {
                do_toggle_3d = true;
            }
            if inp.key_pressed(Key::Escape) {
                self.show_help_modal = false;
                self.show_scenario_browser = false;
                if self.bake_job.is_some() {
                    self.cancel_bake_job();
                    self.set_toast("Bake cancelled");
                }
            }
            if inp.key_pressed(Key::F12) {
                do_png = true;
            }
            if cmd && inp.key_pressed(Key::Z) {
                if inp.modifiers.shift {
                    do_redo = true;
                } else {
                    do_undo = true;
                }
                return;
            }
            if cmd && inp.key_pressed(Key::Y) {
                do_redo = true;
                return;
            }
            if cmd && inp.key_pressed(Key::S) {
                do_save = true;
                return;
            }
            if inp.key_pressed(Key::Space) {
                if self.phase == SimPhase::BakedPlayback {
                    self.baked_playing = !self.baked_playing;
                } else if self.phase == SimPhase::Staging {
                    if self.active_world_len() > 0 {
                        self.start_simulation();
                    }
                } else {
                    self.paused = !self.paused;
                }
            }
            if inp.key_pressed(Key::R) && !cmd && !in_cad {
                if self.phase == SimPhase::BakedPlayback {
                    self.exit_baked_playback();
                } else {
                    self.reset_to_staging();
                }
            }
            if inp.key_pressed(Key::S) && !cmd && !in_cad && self.phase != SimPhase::BakedPlayback {
                if self.phase == SimPhase::Staging {
                    self.phase = SimPhase::Running;
                }
                let dt = self.active_cfl_dt();
                do_single_step = Some(dt);
                self.paused = true;
            }
            if inp.key_pressed(Key::C) && !cmd && !in_cad {
                self.clear_scene();
            }
            if inp.key_pressed(Key::D) && !cmd && !in_cad && self.phase != SimPhase::BakedPlayback {
                do_detonate = Some(inp.modifiers.shift);
            }
            if inp.key_pressed(Key::I) && !cmd && !in_cad {
                do_pin_probe = true;
            }
            if inp.key_pressed(Key::M) && !cmd && !in_cad {
                self.caliper_mode = !self.caliper_mode;
            }
            if inp.key_pressed(Key::V) && !cmd && !in_cad {
                self.show_vel_vectors = !self.show_vel_vectors;
            }
            if inp.key_pressed(Key::F) && !cmd && !in_cad {
                self.fit_camera_to_world();
            }
            if matches!(self.phase, SimPhase::Running | SimPhase::BakedPlayback) && !in_cad {
                if inp.key_pressed(Key::ArrowLeft) {
                    scrub_delta = -1;
                } else if inp.key_pressed(Key::ArrowRight) {
                    scrub_delta = 1;
                }
            }
            if self.phase == SimPhase::Staging && !in_cad && inp.key_pressed(Key::Delete) {
                self.delete_selected();
            }
            if !in_cad {
                if inp.key_pressed(Key::Q) && !cmd {
                    self.active_tool = ActiveTool::Interact;
                }
                if inp.key_pressed(Key::B) && !cmd {
                    self.active_tool = ActiveTool::BrushMatter;
                }
                if inp.key_pressed(Key::E) && !cmd {
                    self.active_tool = ActiveTool::EraseMatter;
                }
                if inp.key_pressed(Key::L) && !cmd {
                    self.active_tool = ActiveTool::ThermalLaser;
                }
                if inp.key_pressed(Key::G) && !cmd {
                    self.active_tool = ActiveTool::GravityVortex;
                }
                if inp.key_pressed(Key::X) && !cmd {
                    self.active_tool = ActiveTool::ShockBlast;
                }
                if inp.key_pressed(Key::OpenBracket) {
                    self.tool_radius = (self.tool_radius - 0.6).clamp(0.8, 22.0);
                }
                if inp.key_pressed(Key::CloseBracket) {
                    self.tool_radius = (self.tool_radius + 0.6).clamp(0.8, 22.0);
                }
                if inp.key_pressed(Key::Num1) {
                    self.vis_mode = VisMode::MaterialThermal;
                }
                if inp.key_pressed(Key::Num2) {
                    self.vis_mode = VisMode::ShockPressure;
                }
                if inp.key_pressed(Key::Num3) {
                    self.vis_mode = VisMode::PlasticStrain;
                }
                if inp.key_pressed(Key::Num4) {
                    self.vis_mode = VisMode::DamageAndPhase;
                }
                if inp.key_pressed(Key::Num5) {
                    self.vis_mode = VisMode::VelocityField;
                }
                if inp.key_pressed(Key::Num6) {
                    self.vis_mode = VisMode::TemperatureFlir;
                }
                if inp.key_pressed(Key::Num7) {
                    self.vis_mode = VisMode::BondNetworkXray;
                }
                if inp.key_pressed(Key::Num8) {
                    self.vis_mode = VisMode::PenetrationXray;
                }
            }
        });

        if do_save {
            if self.tab == WorkspaceTab::Targets && self.target_submode == BuilderSubMode::BlueprintCad
            {
                self.target_bp_editor.save_now();
            } else if self.tab == WorkspaceTab::Projectiles
                && self.proj_submode == BuilderSubMode::BlueprintCad
            {
                self.proj_bp_editor.save_now();
            } else {
                match save_scene_to_disk(&self.scene_save_name, &self.scene) {
                    Ok(path) => {
                        self.saved_scenes = list_saved_scenes();
                        self.set_toast(format!("Saved scene: {}", path.display()));
                    }
                    Err(e) => self.set_toast(format!("Scene save failed: {e}")),
                }
            }
        }
        if do_toggle_3d {
            let next = if self.is_3d() {
                SimDimension::Mode2D
            } else {
                SimDimension::Mode3D
            };
            self.set_sim_dimension(next);
        }
        if do_png {
            self.export_png_now();
        }
        if let Some(near_cursor) = do_detonate {
            self.command_detonate_now(near_cursor);
        }
        if do_pin_probe {
            if self.is_3d() {
                if self.pinned_probe_3d_idx.take().is_some() {
                    self.set_toast("Unpinned 3D particle inspector");
                } else if let Some(wp) = self.hover_world_pos_3d {
                    let mut best = None;
                    let mut best_d2 = (3.8 * self.world3d.dx).powi(2);
                    for (i, &p) in self.world3d.pos.iter().enumerate() {
                        if self.cutaway_3d
                            && self.world3d.det_state[i] != 2
                            && p.z > self.cutaway_z
                        {
                            continue;
                        }
                        let d2 = (p - wp).length_squared();
                        if d2 < best_d2 {
                            best_d2 = d2;
                            best = Some(i);
                        }
                    }
                    self.pinned_probe_3d_idx = best;
                    if let Some(idx) = best {
                        self.set_toast(format!(
                            "Pinned 3D inspector on #{} ({})",
                            idx,
                            self.world3d.mat[idx].props().short_name
                        ));
                    }
                }
            } else if self.pinned_probe_idx.take().is_some() {
                self.set_toast("Unpinned particle inspector");
            } else if let Some(wp) = self.hover_world_pos {
                let mut best = None;
                let mut best_d2 = (3.5 * self.world.dx).powi(2);
                for (i, &p) in self.world.pos.iter().enumerate() {
                    let d2 = (p - wp).length_squared();
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best = Some(i);
                    }
                }
                self.pinned_probe_idx = best;
                if let Some(idx) = best {
                    self.set_toast(format!(
                        "Pinned inspector on #{} ({})",
                        idx,
                        self.world.mat[idx].props().short_name
                    ));
                }
            }
        }
        if scrub_delta != 0 {
            if self.phase == SimPhase::BakedPlayback {
                if let Some(anim) = &self.baked_anim {
                    if !anim.frames.is_empty() {
                        self.baked_playing = false;
                        let cur = self.baked_frame_f.floor() as isize;
                        let next = (cur + scrub_delta as isize)
                            .clamp(0, anim.frames.len() as isize - 1);
                        self.baked_frame_f = next as f32;
                    }
                }
            } else if self.is_3d() && !self.timeline3d.keyframes.is_empty() {
                self.paused = true;
                let cur = self
                    .timeline3d
                    .active_index
                    .unwrap_or(self.timeline3d.keyframes.len() - 1);
                let next = (cur as isize + scrub_delta as isize)
                    .clamp(0, self.timeline3d.keyframes.len() as isize - 1)
                    as usize;
                self.timeline3d.scrub_to(next, &mut self.world3d);
            } else if !self.is_3d() && !self.timeline.keyframes.is_empty() {
                self.paused = true;
                let cur = self
                    .timeline
                    .active_index
                    .unwrap_or(self.timeline.keyframes.len() - 1);
                let next = (cur as isize + scrub_delta as isize)
                    .clamp(0, self.timeline.keyframes.len() as isize - 1) as usize;
                self.timeline.scrub_to(next, &mut self.world);
            }
        }
        if let Some(dt) = do_single_step {
            self.advance_physics_steps(1, dt);
        }
        if do_undo {
            self.undo_active();
        } else if do_redo {
            self.redo_active();
        }
    }

    fn delete_selected(&mut self) {
        match self.selection {
            Some(SceneSelection::Target(idx)) if idx < self.scene.targets.len() => {
                let snap = self.snapshot();
                self.push_undo(snap);
                self.scene.targets.remove(idx);
                self.selection = if !self.scene.targets.is_empty() {
                    Some(SceneSelection::Target(idx.min(self.scene.targets.len() - 1)))
                } else {
                    None
                };
                self.rebuild_staging_world();
            }
            Some(SceneSelection::Projectile(idx)) if idx < self.scene.projectiles.len() => {
                let snap = self.snapshot();
                self.push_undo(snap);
                self.scene.projectiles.remove(idx);
                self.selection = if !self.scene.projectiles.is_empty() {
                    Some(SceneSelection::Projectile(
                        idx.min(self.scene.projectiles.len() - 1),
                    ))
                } else {
                    None
                };
                self.rebuild_staging_world();
            }
            _ => {}
        }
    }
}

impl eframe::App for RustedSpaceSimApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let wall_dt = now.duration_since(self.last_frame_instant).as_secs_f32();
        self.last_frame_instant = now;
        self.wall_dt_last = wall_dt.clamp(0.001, 0.05);
        if wall_dt > 1e-5 && wall_dt < 0.25 {
            self.fps_smooth = 0.90 * self.fps_smooth + 0.10 * (1.0 / wall_dt).min(240.0);
        }

        self.last_laser_beam = None;
        self.last_laser_beam_3d = None;
        if !matches!(self.canvas_drag, Some(CanvasDrag::UseToolGravity { .. })) {
            self.last_gravity_well = None;
            self.last_gravity_well_3d = None;
        }
        if !self.paused && self.slowmo_timer > 0.0 {
            self.slowmo_timer = (self.slowmo_timer - wall_dt).max(0.0);
        }

        self.handle_hotkeys(ctx);

        // Progressive offline pre-render baker (~24 ms budget per frame so UI never freezes)
        if self.bake_job.is_some() {
            self.tick_bake_job();
        }

        // Zero-lag pre-rendered playback clock (zero particle physics processed!)
        if self.phase == SimPhase::BakedPlayback {
            self.physics_ms = 0.0;
            if self.baked_playing {
                if let Some(anim) = &self.baked_anim {
                    let n = anim.frames.len();
                    if n > 1 {
                        self.baked_frame_f +=
                            self.wall_dt_last * anim.fps as f32 * self.baked_speed;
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
        }

        #[cfg(target_arch = "wasm32")]
        if self.is_3d() {
            if let Some(wgpu3) = &mut self.webgpu_engine_3d {
                if let Some(gpu_ms) = wgpu3.poll_completed(&mut self.world3d) {
                    self.physics_ms = 0.85 * self.physics_ms + 0.15 * gpu_ms;
                    self.timeline3d.maybe_record(&self.world3d);
                    self.check_cinematic_triggers();
                    ctx.request_repaint();
                }
            }
        } else if let Some(wgpu) = &mut self.webgpu_engine {
            if let Some(gpu_ms) = wgpu.poll_completed(&mut self.world) {
                self.physics_ms = 0.85 * self.physics_ms + 0.15 * gpu_ms;
                self.gauges.record_now(&self.world);
                self.timeline.maybe_record(&self.world);
                self.check_cinematic_triggers();
                ctx.request_repaint();
            }
        }

        // Advance continuum physics in Courant-safe 4-substep chunks with fractional accumulation
        if self.phase == SimPhase::Running && !self.paused && self.active_world_len() > 0 {
            let t0 = Instant::now();
            let slowmo_mult = if self.auto_slowmo && self.slowmo_timer > 0.0 {
                0.22
            } else {
                1.0
            };
            let eff_scale = (self.time_scale * slowmo_mult).clamp(0.02, 4.0);
            let desired = self.substeps_per_frame as f32 * eff_scale;
            let dt_mult = if desired < 0.35 {
                (desired / 0.35).clamp(0.25, 1.0)
            } else {
                1.0
            };
            self.substep_accum += desired / dt_mult;
            let total_steps = (self.substep_accum.floor() as usize).min(40);
            self.substep_accum = (self.substep_accum - total_steps as f32).clamp(0.0, 1.0);

            #[cfg(target_arch = "wasm32")]
            if self.is_3d() && self.use_vulkan_gpu && self.webgpu_engine_3d.is_some() {
                if let Some(wgpu3) = &mut self.webgpu_engine_3d {
                    if !wgpu3.is_in_flight() && total_steps > 0 {
                        self.timeline3d.commit_branch(&mut self.world3d);
                        let dt = (self.world3d.compute_cfl_dt() * dt_mult).max(0.00025);
                        wgpu3.submit_batch(&mut self.world3d, total_steps.min(6), dt, ctx);
                    }
                }
            } else if !self.is_3d() && self.use_vulkan_gpu && self.webgpu_engine.is_some() {
                if let Some(wgpu) = &mut self.webgpu_engine {
                    if !wgpu.is_in_flight() && total_steps > 0 {
                        self.timeline.commit_branch(&mut self.world);
                        let dt = (self.world.compute_cfl_dt() * dt_mult).max(0.00015);
                        wgpu.submit_batch(&mut self.world, total_steps.min(8), dt, ctx);
                    }
                }
            } else {
                self.advance_physics_steps_chunked(total_steps, dt_mult);
                self.physics_ms =
                    0.85 * self.physics_ms + 0.15 * (t0.elapsed().as_secs_f32() * 1000.0);
            }

            #[cfg(not(target_arch = "wasm32"))]
            {
                self.advance_physics_steps_chunked(total_steps, dt_mult);
                self.physics_ms =
                    0.85 * self.physics_ms + 0.15 * (t0.elapsed().as_secs_f32() * 1000.0);
            }
        } else {
            self.physics_ms *= 0.9;
        }
        self.update_camera_tracking(wall_dt.min(0.1));

        // --- TOP STUDIO COMMAND BAR ---
        egui::TopBottomPanel::top("top_bar")
            .frame(
                Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                    .inner_margin(Margin::symmetric(12, 6)),
            )
            .exact_height(48.0)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    // Brand badge
                    ui.label(
                        egui::RichText::new("RSSIM")
                            .strong()
                            .size(15.0)
                            .color(ACCENT_CYAN),
                    );
                    pill_badge(
                        ui,
                        concat!("v", env!("CARGO_PKG_VERSION")),
                        ACCENT_CYAN,
                        Color32::from_rgb(16, 36, 54),
                    );
                    ui.add_space(4.0);

                    // 2D | 3D Mode Switcher
                    Frame::new()
                        .fill(Color32::from_rgb(9, 13, 20))
                        .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(3, 2))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for (dim, lbl, acc) in [
                                (SimDimension::Mode2D, "2D", ACCENT_CYAN),
                                (SimDimension::Mode3D, "3D", ACCENT_VIOLET),
                            ] {
                                let active = self.sim_dim == dim;
                                let btn = egui::Button::new(
                                    egui::RichText::new(lbl).strong().size(11.5).color(if active {
                                        Color32::WHITE
                                    } else {
                                        TEXT_SECONDARY
                                    }),
                                )
                                .fill(if active {
                                    Color32::from_rgb(28, 34, 62)
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .stroke(if active {
                                    Stroke::new(1.0_f32, acc)
                                } else {
                                    Stroke::NONE
                                })
                                .corner_radius(CornerRadius::same(6));
                                if ui
                                    .add(btn)
                                    .on_hover_text("Switch between 2D and 3D Volumetric Continuum Physics (Key: F3)")
                                    .clicked()
                                {
                                    self.set_sim_dimension(dim);
                                }
                            }
                        });
                    ui.add_space(4.0);

                    // Segmented 3-Mode Workspace Rail
                    Frame::new()
                        .fill(Color32::from_rgb(9, 13, 20))
                        .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(4, 2))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            for (tab, lbl, acc) in [
                                (WorkspaceTab::Targets, "🎯 Targets", ACCENT_CYAN),
                                (WorkspaceTab::Projectiles, "🚀 Projectiles", ACCENT_AMBER),
                                (WorkspaceTab::Simulation, "⚡ Simulation", ACCENT_EMERALD),
                            ] {
                                let active = self.tab == tab;
                                let btn = egui::Button::new(
                                    egui::RichText::new(lbl).strong().size(11.5).color(if active {
                                        Color32::WHITE
                                    } else {
                                        TEXT_SECONDARY
                                    }),
                                )
                                .fill(if active {
                                    Color32::from_rgb(24, 42, 66)
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .stroke(if active {
                                    Stroke::new(1.0_f32, acc)
                                } else {
                                    Stroke::NONE
                                })
                                .corner_radius(CornerRadius::same(6));
                                if ui.add(btn).clicked() {
                                    self.tab = tab;
                                }
                            }
                        });

                    ui.separator();

                    // Primary Simulation Transport Controls
                    match self.phase {
                        SimPhase::Staging => {
                            let start_btn = egui::Button::new(
                                egui::RichText::new("▶ Launch")
                                    .strong()
                                    .size(12.0)
                                    .color(Color32::from_rgb(10, 22, 16)),
                            )
                            .fill(ACCENT_EMERALD)
                            .corner_radius(CornerRadius::same(7));
                            if ui
                                .add_enabled(self.active_world_len() > 0, start_btn)
                                .on_hover_text("Start continuum physics simulation (Space)")
                                .clicked()
                            {
                                self.start_simulation();
                            }
                        }
                        SimPhase::Running => {
                            let (play_label, play_bg, play_fg) = if self.paused {
                                ("▶ Resume", ACCENT_EMERALD, Color32::from_rgb(10, 22, 16))
                            } else {
                                ("⏸ Pause", ACCENT_AMBER, Color32::from_rgb(22, 16, 8))
                            };
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(play_label)
                                            .strong()
                                            .size(12.0)
                                            .color(play_fg),
                                    )
                                    .fill(play_bg)
                                    .corner_radius(CornerRadius::same(7)),
                                )
                                .on_hover_text("Pause / Resume simulation (Space)")
                                .clicked()
                            {
                                self.paused = !self.paused;
                            }
                            if ui
                                .button("⏭ Step")
                                .on_hover_text("Advance 1 CFL shock substep (Key: S)")
                                .clicked()
                            {
                                let dt = self.active_cfl_dt();
                                self.advance_physics_steps(1, dt);
                                self.paused = true;
                            }
                            if ui
                                .button("↺ Edit")
                                .on_hover_text("Reset back to editable staging scene (Key: R)")
                                .clicked()
                            {
                                self.reset_to_staging();
                            }
                        }
                        SimPhase::BakedPlayback => {
                            let (play_label, play_bg, play_fg) = if self.baked_playing {
                                ("⏸ Pause", ACCENT_AMBER, Color32::from_rgb(22, 16, 8))
                            } else {
                                ("▶ Play", ACCENT_EMERALD, Color32::from_rgb(10, 22, 16))
                            };
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(play_label)
                                            .strong()
                                            .size(12.0)
                                            .color(play_fg),
                                    )
                                    .fill(play_bg)
                                    .corner_radius(CornerRadius::same(7)),
                                )
                                .on_hover_text("Play / Pause zero-lag baked animation (Space)")
                                .clicked()
                            {
                                self.baked_playing = !self.baked_playing;
                            }
                            if ui
                                .button("↩ Live Sim")
                                .on_hover_text("Exit baked playback and return to live simulation (Key: R)")
                                .clicked()
                            {
                                self.exit_baked_playback();
                            }
                        }
                    }

                    if self.phase == SimPhase::Staging || self.is_in_blueprint_cad() {
                        if ui
                            .add_enabled(self.can_undo_active(), egui::Button::new("↩"))
                            .on_hover_text("Undo last edit (Ctrl+Z)")
                            .clicked()
                        {
                            self.undo_active();
                        }
                        if ui
                            .add_enabled(self.can_redo_active(), egui::Button::new("↪"))
                            .on_hover_text("Redo edit (Ctrl+Y / Ctrl+Shift+Z)")
                            .clicked()
                        {
                            self.redo_active();
                        }
                    }

                    if ui
                        .button("🗑 Clear")
                        .on_hover_text("Clear scene to empty space (Key: C)")
                        .clicked()
                    {
                        self.clear_scene();
                    }
                    if ui
                        .button("⌖ Fit")
                        .on_hover_text("Auto-frame camera on active bodies (Key: F)")
                        .clicked()
                    {
                        self.fit_camera_to_world();
                    }
                    if ui
                        .selectable_label(self.caliper_mode, "📏 RHAe")
                        .on_hover_text("Ballistic Caliper & Line-of-Sight RHAe Armor Analyzer (Key: M)")
                        .clicked()
                    {
                        self.caliper_mode = !self.caliper_mode;
                    }
                    if ui
                        .button("📷 PNG")
                        .on_hover_text("Export lossless viewport PNG screenshot (Key: F12)")
                        .clicked()
                    {
                        self.export_png_now();
                    }

                    ui.separator();
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("📂 Scenarios").strong().color(ACCENT_CYAN),
                            )
                            .fill(Color32::from_rgb(18, 32, 48))
                            .stroke(Stroke::new(1.0_f32, BORDER_GLASS)),
                        )
                        .on_hover_text("Open Categorized Scenario & Astrophysics Library")
                        .clicked()
                    {
                        self.show_scenario_browser = !self.show_scenario_browser;
                    }
                    let mut chosen_preset = self.preset;
                    egui::ComboBox::from_id_salt("scenario_combo")
                        .width(165.0)
                        .truncate()
                        .selected_text(chosen_preset.title())
                        .show_ui(ui, |ui| {
                            for p in ScenarioPreset::ALL {
                                ui.selectable_value(&mut chosen_preset, p, p.title());
                            }
                        });
                    if chosen_preset != self.preset {
                        self.load_preset(chosen_preset);
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button("?")
                            .on_hover_text("Controls & Continuum Solver Reference (F1)")
                            .clicked()
                        {
                            self.show_help_modal = !self.show_help_modal;
                        }
                        #[cfg(target_arch = "wasm32")]
                        {
                            let next_backend = if self.web_gfx_backend == "WebGPU" {
                                ("?backend=webgl", "Switch to WebGL2 fallback")
                            } else {
                                ("?backend=webgpu", "Switch to WebGPU")
                            };
                            if ui
                                .button(
                                    egui::RichText::new(if self.web_gfx_backend == "WebGPU" {
                                        "⚡ WebGPU"
                                    } else {
                                        "🌐 WebGL2"
                                    })
                                    .size(10.5)
                                    .strong()
                                    .color(if self.web_gfx_backend == "WebGPU" {
                                        ACCENT_EMERALD
                                    } else {
                                        ACCENT_CYAN
                                    }),
                                )
                                .on_hover_text(next_backend.1)
                                .clicked()
                            {
                                if let Some(w) = web_sys::window() {
                                    let _ = w.location().set_search(next_backend.0);
                                }
                            }
                        }
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            if self.use_vulkan_gpu && self.vulkan_engine.is_some() {
                                pill_badge(
                                    ui,
                                    "⚡ VK-GPU",
                                    ACCENT_EMERALD,
                                    Color32::from_rgb(14, 38, 30),
                                );
                            } else {
                                pill_badge(
                                    ui,
                                    "CPU",
                                    ACCENT_AMBER,
                                    Color32::from_rgb(42, 32, 14),
                                );
                            }
                        }
                        Frame::new()
                            .fill(Color32::from_rgb(9, 13, 20))
                            .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(4, 2))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                for res in [
                                    SimResolution::Fast,
                                    SimResolution::Balanced,
                                    SimResolution::HighDetail,
                                    SimResolution::ExtremeGpu,
                                ] {
                                    if ui
                                        .selectable_label(self.resolution == res, res.label())
                                        .clicked()
                                        && self.resolution != res
                                    {
                                        self.resolution = res;
                                        if self.phase == SimPhase::Staging {
                                            self.rebuild_staging_world();
                                        } else {
                                            self.reset_to_staging();
                                        }
                                    }
                                }
                            });
                    });
                });
            });

        // --- LEFT TABBED WORKBENCH PANEL ---
        let pre_ui_snap = (self.phase == SimPhase::Staging).then(|| self.snapshot());
        egui::SidePanel::left("left_controls")
            .frame(
                Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                    .inner_margin(Margin::symmetric(10, 8)),
            )
            .resizable(true)
            .default_width(358.0)
            .min_width(316.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add_space(2.0);
                    match self.tab {
                        WorkspaceTab::Targets => self.draw_targets_tab(ui),
                        WorkspaceTab::Projectiles => self.draw_projectiles_tab(ui),
                        WorkspaceTab::Simulation => self.draw_simulation_tab(ui),
                    }
                });
            });

        if let Some(pre) = pre_ui_snap {
            if self.phase == SimPhase::Staging && pre.scene != self.scene {
                if self.ui_edit_baseline.is_none() {
                    self.ui_edit_baseline = Some(pre);
                }
                self.redo_stack.clear();
            }
        }
        let ui_busy = ctx.input(|i| i.pointer.primary_down()) || ctx.wants_keyboard_input();
        if !ui_busy && self.canvas_drag.is_none() {
            self.flush_pending_ui_undo();
        }

        // --- RICH STUDIO BOTTOM STATUS STRIP ---
        egui::TopBottomPanel::bottom("studio_status_strip")
            .frame(
                Frame::new()
                    .fill(Color32::from_rgb(10, 14, 22))
                    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                    .inner_margin(Margin::symmetric(12, 3)),
            )
            .exact_height(26.0)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let (phase_txt, phase_fg, phase_bg) = if self.bake_job.is_some() {
                        ("⚙ BAKING", ACCENT_VIOLET, Color32::from_rgb(32, 20, 52))
                    } else if self.phase == SimPhase::BakedPlayback {
                        ("🎞 BAKED · ZERO-LAG", ACCENT_VIOLET, Color32::from_rgb(30, 20, 50))
                    } else if self.phase == SimPhase::Staging {
                        ("• STAGING", ACCENT_EMERALD, Color32::from_rgb(14, 36, 28))
                    } else if self.paused {
                        ("⏸ PAUSED", ACCENT_AMBER, Color32::from_rgb(40, 30, 14))
                    } else {
                        ("▶ RUNNING", ACCENT_CYAN, Color32::from_rgb(14, 34, 52))
                    };
                    pill_badge(ui, phase_txt, phase_fg, phase_bg);
                    if self.phase != SimPhase::BakedPlayback {
                        pill_badge(
                            ui,
                            self.active_tool.short_label(),
                            TEXT_PRIMARY,
                            BG_CARD,
                        );
                    }
                    if self.gif_recording {
                        pill_badge(
                            ui,
                            &format!("• REC GIF {}f", self.gif_frames.len()),
                            ACCENT_ROSE,
                            Color32::from_rgb(46, 16, 20),
                        );
                    }
                    let cursor_txt = if self.phase == SimPhase::BakedPlayback {
                        if self.baked_anim.as_ref().is_some_and(|a| a.is_3d) {
                            "3D Movable Replay · Drag:Orbit · Shift/Right/Mid:Pan · Scroll:Zoom (0 physics)"
                                .to_string()
                        } else {
                            "2D Movable Replay · Drag:Pan · Scroll:Zoom (0 physics)".to_string()
                        }
                    } else if self.is_3d() {
                        if let Some(wp) = self.hover_world_pos_3d {
                            format!("3D ({:+.1}, {:+.1}, {:+.1}) cm", wp.x, wp.y, wp.z)
                        } else {
                            "3D Orbit · Left-Drag:Rotate · Mid/Shift:Pan · Right-Drag:Fire"
                                .to_string()
                        }
                    } else if let Some(wp) = self.hover_world_pos {
                        format!("Cursor ({:+.1}, {:+.1}) cm", wp.x, wp.y)
                    } else {
                        "Cursor (--, --) cm".to_string()
                    };
                    ui.label(
                        egui::RichText::new(cursor_txt)
                            .monospace()
                            .size(10.5)
                            .color(TEXT_SECONDARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.phase == SimPhase::BakedPlayback {
                            if let Some(anim) = &self.baked_anim {
                                let fi = (self.baked_frame_f.floor() as usize)
                                    .min(anim.frames.len().saturating_sub(1));
                                let (pts, t_us) = anim
                                    .frames
                                    .get(fi)
                                    .map_or((0, 0.0), |f| (f.particles.len(), f.time_us));
                                let dim_lbl = if anim.is_3d { "3D Baked" } else { "2D Baked" };
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} (No Physics)  |  {} pts  |  F {}/{}  |  t {:.1} µs  |  {:.0} FPS  |  phys 0.0 ms  |  ren {:.1} ms",
                                        dim_lbl,
                                        pts,
                                        fi + 1,
                                        anim.frames.len(),
                                        t_us,
                                        self.fps_smooth,
                                        self.render_ms,
                                    ))
                                    .monospace()
                                    .size(10.5)
                                    .color(ACCENT_VIOLET),
                                );
                            }
                        } else {
                            #[cfg(not(target_arch = "wasm32"))]
                            let backend_tag = if self.is_3d() {
                                if self.use_vulkan_gpu && self.vulkan_engine_3d.is_some() {
                                    "3D · Vulkan GPU"
                                } else {
                                    "3D · Rayon CPU"
                                }
                            } else if self.use_vulkan_gpu && self.vulkan_engine.is_some() {
                                "2D · Vulkan GPU"
                            } else {
                                "2D · Rayon CPU"
                            };
                            #[cfg(target_arch = "wasm32")]
                            let backend_tag = if self.is_3d() {
                                if self.use_vulkan_gpu && self.webgpu_engine_3d.is_some() {
                                    "3D · WebGPU Compute"
                                } else {
                                    "3D · WASM CPU"
                                }
                            } else if self.use_vulkan_gpu && self.webgpu_engine.is_some() {
                                "2D · WebGPU Compute"
                            } else if self.web_gfx_backend == "WebGPU" {
                                "2D · WebGPU / WASM CPU"
                            } else {
                                "2D · WebGL2 / WASM CPU"
                            };
                            let dt_ns = self.active_last_dt() * 1000.0;
                            ui.label(
                                egui::RichText::new(format!(
                                    "{}  |  {} pts  |  t {:.1} µs  |  dt {:.0} ns  |  {:.0} FPS  |  phys {:.1} ms  |  ren {:.1} ms",
                                    backend_tag,
                                    self.active_world_len(),
                                    self.active_time_us(),
                                    dt_ns,
                                    self.fps_smooth,
                                    self.physics_ms,
                                    self.render_ms,
                                ))
                                .monospace()
                                .size(10.5)
                                .color(TEXT_SECONDARY),
                            );
                        }
                    });
                });
            });

        // --- BOTTOM PROGRESS / ZERO-LAG BAKED PLAYER / TIMELINE SCRUBBER BAR ---
        let kf_len = if self.is_3d() {
            self.timeline3d.keyframes.len()
        } else {
            self.timeline.keyframes.len()
        };
        if let Some((done_f, total_f, elapsed_s, auto_mp4)) = self.bake_job.as_ref().map(|j| {
            (
                j.anim.frames.len(),
                j.total_frames,
                j.started_at.elapsed().as_secs_f32(),
                j.auto_export_mp4,
            )
        }) {
            egui::TopBottomPanel::bottom("bake_progress_bar")
                .frame(
                    Frame::new()
                        .fill(Color32::from_rgb(16, 16, 30))
                        .stroke(Stroke::new(1.0_f32, ACCENT_VIOLET))
                        .inner_margin(Margin::symmetric(12, 5)),
                )
                .exact_height(36.0)
                .show(ctx, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.label(
                            egui::RichText::new(if auto_mp4 {
                                "⚙ BAKING FOR MP4 EXPORT"
                            } else {
                                "⚙ BAKING PRE-RENDERED MOVABLE AREA"
                            })
                            .strong()
                            .size(11.0)
                            .color(ACCENT_VIOLET),
                        );
                        let frac = (done_f as f32 / total_f.max(1) as f32).clamp(0.0, 1.0);
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .desired_width(260.0)
                                .text(format!("{done_f}/{total_f} frames ({:.0}%)", frac * 100.0)),
                        );
                        ui.label(
                            egui::RichText::new(format!("{elapsed_s:.1}s"))
                                .monospace()
                                .size(11.0)
                                .color(TEXT_SECONDARY),
                        );
                        if ui.button("✖ Cancel (Esc)").clicked() {
                            self.cancel_bake_job();
                            self.set_toast("Bake cancelled");
                        }
                    });
                });
        } else if self.phase == SimPhase::BakedPlayback {
            let mut want_export_mp4 = false;
            let mut want_save_rplay = false;
            let mut want_export_html = false;
            let mut want_exit = false;
            if let Some((n_frames, is_3d, cur_t_us, mem_mb)) = self.baked_anim.as_ref().map(|a| {
                let n = a.frames.len();
                let fi = (self.baked_frame_f.floor() as usize).min(n.saturating_sub(1));
                let t = a.frames.get(fi).map_or(0.0, |f| f.time_us);
                (n, a.is_3d, t, a.approx_mem_mb())
            }) {
                let max_idx = n_frames.saturating_sub(1);
                let mut cur_idx = (self.baked_frame_f.floor() as usize).min(max_idx);
                egui::TopBottomPanel::bottom("baked_player_bar")
                    .frame(
                        Frame::new()
                            .fill(Color32::from_rgb(14, 16, 30))
                            .stroke(Stroke::new(1.0_f32, ACCENT_VIOLET))
                            .inner_margin(Margin::symmetric(12, 5)),
                    )
                    .exact_height(38.0)
                    .show(ctx, |ui| {
                        ui.horizontal_centered(|ui| {
                            ui.label(
                                egui::RichText::new(if is_3d {
                                    "🎞 3D MOVABLE PLAYER"
                                } else {
                                    "🎞 2D MOVABLE PLAYER"
                                })
                                .strong()
                                .size(11.0)
                                .color(ACCENT_VIOLET),
                            );
                            if ui.small_button("⏮").on_hover_text("First frame").clicked() {
                                self.baked_frame_f = 0.0;
                                self.baked_playing = false;
                            }
                            if ui.small_button("◀").on_hover_text("Previous frame (Left)").clicked()
                                && cur_idx > 0
                            {
                                self.baked_frame_f = (cur_idx - 1) as f32;
                                self.baked_playing = false;
                            }
                            if ui
                                .small_button(if self.baked_playing { "⏸" } else { "▶" })
                                .on_hover_text("Play / Pause (Space)")
                                .clicked()
                            {
                                self.baked_playing = !self.baked_playing;
                            }
                            if ui.small_button("▶|").on_hover_text("Next frame (Right)").clicked()
                                && cur_idx < max_idx
                            {
                                self.baked_frame_f = (cur_idx + 1) as f32;
                                self.baked_playing = false;
                            }
                            if ui.small_button("⏭").on_hover_text("Last frame").clicked() {
                                self.baked_frame_f = max_idx as f32;
                                self.baked_playing = false;
                            }
                            ui.toggle_value(&mut self.baked_loop, "🔁");

                            let slider_resp = ui.add(
                                egui::Slider::new(&mut cur_idx, 0..=max_idx)
                                    .show_value(false)
                                    .trailing_fill(true),
                            );
                            if slider_resp.changed() {
                                self.baked_frame_f = cur_idx as f32;
                                self.baked_playing = false;
                            }

                            ui.label(
                                egui::RichText::new(format!(
                                    "F {}/{} · t {:5.1} µs ({mem_mb:.1} MB)",
                                    cur_idx + 1,
                                    n_frames,
                                    cur_t_us
                                ))
                                .monospace()
                                .size(10.5)
                                .color(TEXT_PRIMARY),
                            );
                            for spd in [0.25_f32, 0.5, 1.0, 2.0] {
                                let lbl = if (spd - 1.0).abs() < 0.01 {
                                    "1×"
                                } else if (spd - 2.0).abs() < 0.01 {
                                    "2×"
                                } else if (spd - 0.5).abs() < 0.01 {
                                    "0.5×"
                                } else {
                                    "0.25×"
                                };
                                if ui
                                    .selectable_label((self.baked_speed - spd).abs() < 0.01, lbl)
                                    .clicked()
                                {
                                    self.baked_speed = spd;
                                }
                            }
                            ui.separator();
                            if ui
                                .small_button("🎬 MP4")
                                .on_hover_text("Encode MP4 video from current movable camera view")
                                .clicked()
                            {
                                want_export_mp4 = true;
                            }
                            if ui
                                .small_button("💾 .rplay")
                                .on_hover_text("Save compact zero-lag movable replay file")
                                .clicked()
                            {
                                want_save_rplay = true;
                            }
                            if ui
                                .small_button("🌐 HTML")
                                .on_hover_text("Export standalone offline movable HTML5 viewer")
                                .clicked()
                            {
                                want_export_html = true;
                            }
                            if ui
                                .small_button("↩ Live")
                                .on_hover_text("Return to live physics (Key: R)")
                                .clicked()
                            {
                                want_exit = true;
                            }
                        });
                    });
            }
            if want_export_mp4 {
                self.export_baked_mp4_now();
            }
            if want_save_rplay {
                self.save_baked_rplay_now();
            }
            if want_export_html {
                self.export_movable_html_now();
            }
            if want_exit {
                self.exit_baked_playback();
            }
        } else if self.phase == SimPhase::Running && kf_len > 1 {
            egui::TopBottomPanel::bottom("timeline_scrubber")
                .frame(
                    Frame::new()
                        .fill(Color32::from_rgb(13, 18, 28))
                        .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                        .inner_margin(Margin::symmetric(12, 5)),
                )
                .exact_height(36.0)
                .show(ctx, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.label(
                            egui::RichText::new(if self.is_3d() {
                                "⏱ 3D REPLAY SCRUBBER"
                            } else {
                                "⏱ REPLAY SCRUBBER"
                            })
                            .strong()
                            .size(11.0)
                            .color(Color32::from_rgb(130, 205, 250)),
                        );
                        let max_idx = kf_len - 1;
                        let active_opt = if self.is_3d() {
                            self.timeline3d.active_index
                        } else {
                            self.timeline.active_index
                        };
                        let mut cur_idx = active_opt.unwrap_or(max_idx);
                        let mut scrub_to_idx: Option<usize> = None;

                        if ui.small_button("⏮").on_hover_text("Jump to t = 0.0 µs").clicked() {
                            scrub_to_idx = Some(0);
                        }
                        if ui
                            .small_button("◀")
                            .on_hover_text("Previous keyframe (Left Arrow)")
                            .clicked()
                            && cur_idx > 0
                        {
                            scrub_to_idx = Some(cur_idx - 1);
                        }

                        let slider_resp = ui.add(
                            egui::Slider::new(&mut cur_idx, 0..=max_idx)
                                .show_value(false)
                                .trailing_fill(true),
                        );
                        if slider_resp.changed() {
                            scrub_to_idx = Some(cur_idx);
                        }

                        if ui
                            .small_button("▶")
                            .on_hover_text("Next keyframe (Right Arrow)")
                            .clicked()
                            && cur_idx < max_idx
                        {
                            scrub_to_idx = Some(cur_idx + 1);
                        }
                        if ui
                            .small_button("⏭")
                            .on_hover_text("Jump to latest recorded frame")
                            .clicked()
                        {
                            scrub_to_idx = Some(max_idx);
                        }

                        if let Some(target_idx) = scrub_to_idx {
                            self.paused = true;
                            cur_idx = target_idx;
                            if self.is_3d() {
                                self.timeline3d.scrub_to(target_idx, &mut self.world3d);
                            } else {
                                self.timeline.scrub_to(target_idx, &mut self.world);
                            }
                        }

                        ui.label(
                            egui::RichText::new(format!(
                                "t = {:5.1} µs  (KF {}/{})",
                                self.active_time_us(),
                                cur_idx + 1,
                                max_idx + 1
                            ))
                            .monospace()
                            .size(11.0)
                            .color(Color32::from_rgb(205, 225, 245)),
                        );

                        if active_opt.is_some() && ui.button("▶ Resume From Here").clicked() {
                            if self.is_3d() {
                                self.timeline3d.commit_branch(&mut self.world3d);
                            } else {
                                self.timeline.commit_branch(&mut self.world);
                            }
                            self.paused = false;
                        }
                        if ui
                            .small_button("🎞 Replay GIF")
                            .on_hover_text("Export animated GIF89a from recorded timeline keyframes")
                            .clicked()
                        {
                            self.export_replay_gif_now();
                        }
                        if ui
                            .small_button("🎬 Export MP4")
                            .on_hover_text("Encode H.264 MP4 video from recorded timeline keyframes")
                            .clicked()
                        {
                            self.export_baked_mp4_now();
                        }
                    });
                });
        }

        // --- CENTRAL CONTINUUM OR BLUEPRINT CAD VIEWPORT ---
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG_CANVAS))
            .show(ctx, |ui| {
                let sim_dx = self.resolution.dx();
                if self.tab == WorkspaceTab::Targets
                    && self.target_submode == BuilderSubMode::BlueprintCad
                {
                    self.target_bp_editor.draw_canvas(ctx, ui, sim_dx);
                } else if self.tab == WorkspaceTab::Projectiles
                    && self.proj_submode == BuilderSubMode::BlueprintCad
                {
                    self.proj_bp_editor.draw_canvas(ctx, ui, sim_dx);
                } else if self.phase == SimPhase::BakedPlayback {
                    self.draw_viewport_baked(ctx, ui);
                } else if self.is_3d() {
                    self.draw_viewport_3d(ctx, ui);
                } else {
                    self.draw_viewport(ctx, ui);
                }
            });

        self.draw_scenario_browser_modal(ctx);
        self.draw_help_modal(ctx);

        if (self.phase == SimPhase::Running && !self.paused && self.active_world_len() > 0)
            || (self.phase == SimPhase::BakedPlayback && self.baked_playing)
            || self.bake_job.is_some()
            || self.canvas_drag.is_some()
        {
            ctx.request_repaint();
        }
    }
}

impl RustedSpaceSimApp {
    fn draw_targets_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(
            egui::RichText::new("TARGETS & ARMOR BUILDER")
                .strong()
                .size(13.0)
                .color(Color32::from_rgb(110, 210, 255)),
        );
        ui.horizontal(|ui| {
            if ui
                .selectable_label(
                    self.target_submode == BuilderSubMode::BlueprintCad,
                    egui::RichText::new("🎨 Pixel Blueprint CAD").strong(),
                )
                .clicked()
            {
                self.target_submode = BuilderSubMode::BlueprintCad;
            }
            if ui
                .selectable_label(
                    self.target_submode == BuilderSubMode::ParametricRange,
                    egui::RichText::new("📐 Range Shapes & Scene").strong(),
                )
                .clicked()
            {
                self.target_submode = BuilderSubMode::ParametricRange;
            }
        });
        ui.add_space(4.0);

        if self.target_submode == BuilderSubMode::BlueprintCad {
            let sim_dx = self.resolution.dx();
            let action = self.target_bp_editor.draw_sidebar(ui, sim_dx);
            match action {
                BlueprintEditorAction::None => {}
                BlueprintEditorAction::SendToSceneAndViewRange(bp) => {
                    if self.phase == SimPhase::Running {
                        self.reset_to_staging();
                    }
                    let snap = self.snapshot();
                    let mut spec = TargetSpec::from_blueprint(self.target_bp_editor.spawn_pos, bp);
                    spec.angle_deg = self.target_bp_editor.spawn_angle_deg;
                    let idx = self.scene.targets.len();
                    self.scene.targets.push(spec);
                    self.selection = Some(SceneSelection::Target(idx));
                    self.push_undo(snap);
                    self.rebuild_staging_world();
                    self.tab = WorkspaceTab::Simulation;
                }
                BlueprintEditorAction::StampToSceneKeepEditing(bp) => {
                    if self.phase == SimPhase::Running {
                        self.reset_to_staging();
                    }
                    let snap = self.snapshot();
                    let mut spec = TargetSpec::from_blueprint(self.target_bp_editor.spawn_pos, bp);
                    spec.angle_deg = self.target_bp_editor.spawn_angle_deg;
                    let idx = self.scene.targets.len();
                    self.scene.targets.push(spec);
                    self.selection = Some(SceneSelection::Target(idx));
                    self.target_bp_editor.spawn_pos.x += 12.0;
                    self.push_undo(snap);
                    self.rebuild_staging_world();
                }
                BlueprintEditorAction::UpdateExistingSceneObject(idx, bp) => {
                    if self.phase == SimPhase::Running {
                        self.reset_to_staging();
                    }
                    if idx < self.scene.targets.len() {
                        let snap = self.snapshot();
                        self.scene.targets[idx].name = bp.name.clone();
                        self.scene.targets[idx].kind = TargetKind::Blueprint { bp };
                        self.selection = Some(SceneSelection::Target(idx));
                        self.push_undo(snap);
                        self.rebuild_staging_world();
                    }
                    self.target_bp_editor.editing_scene_index = None;
                    self.tab = WorkspaceTab::Simulation;
                }
            }
            return;
        }

        if self.phase == SimPhase::Running {
            ui.colored_label(
                Color32::from_rgb(255, 195, 95),
                "Simulation is currently running.",
            );
            if ui.button("↺ Stop & Return to Scene Setup (to edit)").clicked() {
                self.reset_to_staging();
            }
            ui.separator();
        }

        // --- Parametric Target Designer ---
        studio_card(ui, "PARAMETRIC TARGET DESIGNER", ACCENT_CYAN, |ui| {
            ui.label(
                egui::RichText::new("Select shape (Left-Drag canvas or click Add):")
                    .size(11.0)
                    .color(TEXT_SECONDARY),
            );
            egui::Grid::new("target_shape_grid")
                .num_columns(4)
                .spacing([4.0, 4.0])
                .show(ui, |ui| {
                    for (idx, shape) in TargetBuildShape::ALL.iter().enumerate() {
                        if ui
                            .selectable_label(self.target_shape == *shape, shape.short_label())
                            .clicked()
                        {
                            self.target_shape = *shape;
                            if *shape == TargetBuildShape::Circle {
                                if let TargetKind::Ellipse { rx, ry, .. } =
                                    &mut self.target_ellipse_template.kind
                                {
                                    *ry = *rx;
                                }
                            }
                        }
                        if idx % 4 == 3 {
                            ui.end_row();
                        }
                    }
                });
            ui.label(
                egui::RichText::new(self.target_shape.description())
                    .size(11.0)
                    .color(Color32::from_rgb(155, 200, 225)),
            );

            let mut dummy_changed = false;
            match self.target_shape {
                TargetBuildShape::Line | TargetBuildShape::Rectangle => {
                    edit_target_spec(ui, "tmpl_box", &mut self.target_box_template, &mut dummy_changed);
                }
                TargetBuildShape::Ellipse | TargetBuildShape::Circle => {
                    edit_target_spec(
                        ui,
                        "tmpl_ellipse",
                        &mut self.target_ellipse_template,
                        &mut dummy_changed,
                    );
                }
                TargetBuildShape::HollowRing => {
                    edit_target_spec(ui, "tmpl_ring", &mut self.target_ring_template, &mut dummy_changed);
                }
                TargetBuildShape::TriangleWedge => {
                    edit_target_spec(
                        ui,
                        "tmpl_wedge",
                        &mut self.target_wedge_template,
                        &mut dummy_changed,
                    );
                }
                TargetBuildShape::CompositePlate => {
                    edit_target_spec(ui, "tmpl_comp", &mut self.target_comp_template, &mut dummy_changed);
                }
                TargetBuildShape::LayeredPlanet => {
                    edit_target_spec(
                        ui,
                        "tmpl_planet",
                        &mut self.target_planet_template,
                        &mut dummy_changed,
                    );
                }
            }

            ui.add_space(4.0);
            if ui
                .button(egui::RichText::new("+ Add Target to Scene").strong())
                .clicked()
            {
                let mut spec = self.current_target_template_mut().clone();
                if self.target_shape == TargetBuildShape::Circle {
                    if let TargetKind::Ellipse { rx, ry, .. } = &mut spec.kind {
                        *ry = *rx;
                    }
                }
                if self.phase == SimPhase::Running {
                    self.timeline.commit_branch(&mut self.world);
                    spec.spawn_into(&mut self.world);
                } else {
                    let idx = self.scene.targets.len();
                    self.scene.targets.push(spec);
                    self.selection = Some(SceneSelection::Target(idx));
                    self.rebuild_staging_world();
                }
            }
        });

        ui.add_space(6.0);

        // --- Scene Targets List & Selected Target Editor ---
        if self.phase == SimPhase::Staging {
            studio_card(
                ui,
                &format!("TARGETS IN SCENE ({})", self.scene.targets.len()),
                ACCENT_CYAN,
                |ui| {
                    if self.scene.targets.is_empty() {
                        ui.label(
                            egui::RichText::new(
                                "No targets yet. Paint in Pixel Blueprint CAD or Left-Drag on canvas.",
                            )
                            .size(11.0)
                            .color(TEXT_MUTED),
                        );
                    } else {
                        for idx in 0..self.scene.targets.len() {
                            let is_sel = self.selection == Some(SceneSelection::Target(idx));
                            let label = format!(
                                "{}. {}  @ ({:.1}, {:.1})",
                                idx + 1,
                                self.scene.targets[idx].name,
                                self.scene.targets[idx].pos.x,
                                self.scene.targets[idx].pos.y
                            );
                            if ui.selectable_label(is_sel, label).clicked() {
                                self.selection = Some(SceneSelection::Target(idx));
                            }
                        }
                    }
                },
            );

            if let Some(SceneSelection::Target(idx)) = self.selection {
                if idx < self.scene.targets.len() {
                    let mut changed = false;
                    let mut dup = false;
                    let mut del = false;
                    let mut edit_in_cad = None;
                    studio_card(
                        ui,
                        &format!("SELECTED TARGET #{}", idx + 1),
                        ACCENT_CYAN,
                        |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if ui.small_button("Duplicate").clicked() {
                                    dup = true;
                                }
                                if ui.small_button("Delete").clicked() {
                                    del = true;
                                }
                                if ui.small_button("Y=0").on_hover_text("Center vertically on Y=0").clicked() {
                                    self.scene.targets[idx].pos.y = 0.0;
                                    changed = true;
                                }
                                if ui.small_button("↔ Flip").on_hover_text("Flip orientation & drift horizontally").clicked() {
                                    let t = &mut self.scene.targets[idx];
                                    t.angle_deg = (180.0 - t.angle_deg).rem_euclid(360.0);
                                    if t.angle_deg > 180.0 {
                                        t.angle_deg -= 360.0;
                                    }
                                    t.vel.x = -t.vel.x;
                                    if let TargetKind::Blueprint { bp } = &mut t.kind {
                                        bp.flip_horizontal();
                                    }
                                    changed = true;
                                }
                                if ui.small_button("Vel=0").on_hover_text("Stop initial target drift").clicked() {
                                    self.scene.targets[idx].vel = Vec2::ZERO;
                                    changed = true;
                                }
                            });
                            if let TargetKind::Blueprint { bp } = &self.scene.targets[idx].kind {
                                if ui.button("✏ Edit Pixels in Blueprint CAD").clicked() {
                                    edit_in_cad = Some(bp.clone());
                                }
                            }
                            edit_target_spec(ui, ("sel_target", idx), &mut self.scene.targets[idx], &mut changed);
                        },
                    );
                    if let Some(bp) = edit_in_cad {
                        self.target_bp_editor.spawn_pos = self.scene.targets[idx].pos;
                        self.target_bp_editor.spawn_angle_deg = self.scene.targets[idx].angle_deg;
                        self.target_bp_editor.load_blueprint(bp, Some(idx));
                        self.target_submode = BuilderSubMode::BlueprintCad;
                    }
                    if dup {
                        let mut copy = self.scene.targets[idx].clone();
                        copy.pos += Vec2::new(6.0, -6.0);
                        let new_i = self.scene.targets.len();
                        self.scene.targets.push(copy);
                        self.selection = Some(SceneSelection::Target(new_i));
                        changed = true;
                    }
                    if del {
                        self.delete_selected();
                        changed = false;
                    }
                    if changed {
                        self.rebuild_staging_world();
                    }
                }
            }
        }
    }

    fn draw_projectiles_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(
            egui::RichText::new("PROJECTILES & WARHEADS BUILDER")
                .strong()
                .size(13.0)
                .color(Color32::from_rgb(255, 185, 95)),
        );
        ui.horizontal(|ui| {
            if ui
                .selectable_label(
                    self.proj_submode == BuilderSubMode::BlueprintCad,
                    egui::RichText::new("🎨 Warhead Blueprint CAD").strong(),
                )
                .clicked()
            {
                self.proj_submode = BuilderSubMode::BlueprintCad;
            }
            if ui
                .selectable_label(
                    self.proj_submode == BuilderSubMode::ParametricRange,
                    egui::RichText::new("📐 Range Shapes & Scene").strong(),
                )
                .clicked()
            {
                self.proj_submode = BuilderSubMode::ParametricRange;
            }
        });
        ui.add_space(4.0);

        if self.proj_submode == BuilderSubMode::BlueprintCad {
            let sim_dx = self.resolution.dx();
            let action = self.proj_bp_editor.draw_sidebar(ui, sim_dx);
            match action {
                BlueprintEditorAction::None => {}
                BlueprintEditorAction::SendToSceneAndViewRange(bp) => {
                    let spec = ProjectileSpec::from_blueprint(
                        self.proj_bp_editor.spawn_pos,
                        self.proj_bp_editor.launch_speed_kms,
                        self.proj_bp_editor.spawn_angle_deg,
                        bp,
                    );
                    self.proj_template = spec.clone();
                    if self.phase == SimPhase::Running {
                        self.timeline.commit_branch(&mut self.world);
                        spec.spawn_into(&mut self.world);
                    } else {
                        let snap = self.snapshot();
                        let idx = self.scene.projectiles.len();
                        self.scene.projectiles.push(spec);
                        self.selection = Some(SceneSelection::Projectile(idx));
                        self.push_undo(snap);
                        self.rebuild_staging_world();
                    }
                    self.tab = WorkspaceTab::Simulation;
                }
                BlueprintEditorAction::StampToSceneKeepEditing(bp) => {
                    if self.phase == SimPhase::Running {
                        self.reset_to_staging();
                    }
                    let snap = self.snapshot();
                    let spec = ProjectileSpec::from_blueprint(
                        self.proj_bp_editor.spawn_pos,
                        self.proj_bp_editor.launch_speed_kms,
                        self.proj_bp_editor.spawn_angle_deg,
                        bp,
                    );
                    self.proj_template = spec.clone();
                    let idx = self.scene.projectiles.len();
                    self.scene.projectiles.push(spec);
                    self.selection = Some(SceneSelection::Projectile(idx));
                    self.proj_bp_editor.spawn_pos.y += 6.0;
                    self.push_undo(snap);
                    self.rebuild_staging_world();
                }
                BlueprintEditorAction::UpdateExistingSceneObject(idx, bp) => {
                    if self.phase == SimPhase::Running {
                        self.reset_to_staging();
                    }
                    if idx < self.scene.projectiles.len() {
                        let snap = self.snapshot();
                        let he = bp.world_half_extents(self.resolution.dx());
                        let p = &mut self.scene.projectiles[idx];
                        p.name = bp.name.clone();
                        p.shape = ProjectileShape::CustomBlueprint;
                        p.length_cm = (2.0 * he.x).max(2.0);
                        p.radius_cm = he.y.max(1.0);
                        p.speed_kms = self.proj_bp_editor.launch_speed_kms;
                        p.angle_deg = self.proj_bp_editor.spawn_angle_deg;
                        p.blueprint = Some(bp);
                        self.proj_template = p.clone();
                        self.selection = Some(SceneSelection::Projectile(idx));
                        self.push_undo(snap);
                        self.rebuild_staging_world();
                    }
                    self.proj_bp_editor.editing_scene_index = None;
                    self.tab = WorkspaceTab::Simulation;
                }
            }
            return;
        }

        if self.phase == SimPhase::Running {
            ui.colored_label(
                Color32::from_rgb(255, 195, 95),
                "Simulation is running — adding launches live, or click 'Edit Scene' to stage.",
            );
            ui.separator();
        }

        // --- Parametric Projectile Designer ---
        studio_card(ui, "NEW PROJECTILE & WARHEAD DESIGNER", ACCENT_AMBER, |ui| {
            let mut dummy_changed = false;
            edit_projectile_spec(
                ui,
                "tmpl_proj",
                &mut self.proj_template,
                &self.scene.targets,
                &mut dummy_changed,
            );
            ui.add_space(4.0);
            let add_label = if self.phase == SimPhase::Running {
                "🚀 Fire Projectile Now!"
            } else {
                "+ Add Projectile to Scene"
            };
            if ui.button(egui::RichText::new(add_label).strong()).clicked() {
                let spec = self.proj_template.clone();
                if self.phase == SimPhase::Running {
                    self.timeline.commit_branch(&mut self.world);
                    spec.spawn_into(&mut self.world);
                } else {
                    let idx = self.scene.projectiles.len();
                    self.scene.projectiles.push(spec);
                    self.selection = Some(SceneSelection::Projectile(idx));
                    self.rebuild_staging_world();
                }
            }
        });

        ui.add_space(6.0);

        if self.phase == SimPhase::Staging {
            studio_card(
                ui,
                &format!("PROJECTILES IN SCENE ({})", self.scene.projectiles.len()),
                ACCENT_AMBER,
                |ui| {
                    if self.scene.projectiles.is_empty() {
                        ui.label(
                            egui::RichText::new(
                                "No projectiles yet. Design a warhead in Blueprint CAD or Right-Drag on canvas.",
                            )
                            .size(11.0)
                            .color(TEXT_MUTED),
                        );
                    } else {
                        for idx in 0..self.scene.projectiles.len() {
                            let is_sel = self.selection == Some(SceneSelection::Projectile(idx));
                            let p = &self.scene.projectiles[idx];
                            let label = format!(
                                "{}. {}  ({:.2} km/s @ {:.0}°)",
                                idx + 1,
                                p.name,
                                p.speed_kms,
                                p.angle_deg
                            );
                            if ui.selectable_label(is_sel, label).clicked() {
                                self.selection = Some(SceneSelection::Projectile(idx));
                            }
                        }
                    }
                },
            );

            if let Some(SceneSelection::Projectile(idx)) = self.selection {
                if idx < self.scene.projectiles.len() {
                    let mut changed = false;
                    let mut dup = false;
                    let mut del = false;
                    let mut edit_in_cad = None;
                    studio_card(
                        ui,
                        &format!("SELECTED PROJECTILE #{}", idx + 1),
                        ACCENT_AMBER,
                        |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if ui.small_button("Duplicate").clicked() {
                                    dup = true;
                                }
                                if ui.small_button("Delete").clicked() {
                                    del = true;
                                }
                                if ui.small_button("Y=0").on_hover_text("Align projectile center vertically to Y=0").clicked() {
                                    self.scene.projectiles[idx].pos.y = 0.0;
                                    changed = true;
                                }
                                if ui.small_button("↔ Flip").on_hover_text("Mirror launch direction horizontally").clicked() {
                                    let p = &mut self.scene.projectiles[idx];
                                    p.angle_deg = (180.0 - p.angle_deg).rem_euclid(360.0);
                                    if p.angle_deg > 180.0 {
                                        p.angle_deg -= 360.0;
                                    }
                                    if let Some(bp) = &mut p.blueprint {
                                        bp.flip_horizontal();
                                    }
                                    changed = true;
                                }
                            });
                            if let Some(bp) = &self.scene.projectiles[idx].blueprint {
                                if ui.button("✏ Edit Warhead Pixels in Blueprint CAD").clicked() {
                                    edit_in_cad = Some(bp.clone());
                                }
                            }
                            edit_projectile_spec(
                                ui,
                                ("sel_proj", idx),
                                &mut self.scene.projectiles[idx],
                                &self.scene.targets,
                                &mut changed,
                            );
                            if self.scene.effective_self_gravity().0 && !self.scene.targets.is_empty() {
                                ui.horizontal(|ui| {
                                    if ui.small_button("🌐 Orbit +").clicked() {
                                        if let Some((os, oa)) =
                                            self.scene.compute_orbit_velocity(idx, false, 1.0)
                                        {
                                            self.scene.projectiles[idx].speed_kms = os;
                                            self.scene.projectiles[idx].angle_deg = oa;
                                            changed = true;
                                        }
                                    }
                                    if ui.small_button("Orbit −").clicked() {
                                        if let Some((os, oa)) =
                                            self.scene.compute_orbit_velocity(idx, true, 1.0)
                                        {
                                            self.scene.projectiles[idx].speed_kms = os;
                                            self.scene.projectiles[idx].angle_deg = oa;
                                            changed = true;
                                        }
                                    }
                                    if ui.small_button("Flyby").clicked() {
                                        if let Some((os, oa)) =
                                            self.scene.compute_orbit_velocity(idx, false, 0.84)
                                        {
                                            self.scene.projectiles[idx].speed_kms = os;
                                            self.scene.projectiles[idx].angle_deg = oa;
                                            changed = true;
                                        }
                                    }
                                });
                            }
                        },
                    );
                    if let Some(bp) = edit_in_cad {
                        self.proj_bp_editor.spawn_pos = self.scene.projectiles[idx].pos;
                        self.proj_bp_editor.spawn_angle_deg = self.scene.projectiles[idx].angle_deg;
                        self.proj_bp_editor.launch_speed_kms =
                            self.scene.projectiles[idx].speed_kms;
                        self.proj_bp_editor.load_blueprint(bp, Some(idx));
                        self.proj_submode = BuilderSubMode::BlueprintCad;
                    }
                    if dup {
                        let mut copy = self.scene.projectiles[idx].clone();
                        copy.pos += Vec2::new(-5.0, 5.0);
                        let new_i = self.scene.projectiles.len();
                        self.scene.projectiles.push(copy);
                        self.selection = Some(SceneSelection::Projectile(new_i));
                        changed = true;
                    }
                    if del {
                        self.delete_selected();
                        changed = false;
                    }
                    if changed {
                        self.rebuild_staging_world();
                    }
                }
            }
        }
    }

    fn draw_simulation_tab(&mut self, ui: &mut egui::Ui) {
        // --- Pre-Start Scene Staging Overview & Quick Editor ---
        if self.phase == SimPhase::Staging {
            studio_card(ui, "SCENE STAGING & PERSISTENCE", ACCENT_EMERALD, |ui| {
                let mut changed = false;
                let mut open_target_editor = None;
                let mut open_proj_editor = None;

                if self.scene.targets.is_empty() && self.scene.projectiles.is_empty() {
                    ui.label(
                        egui::RichText::new(
                            "Space is empty. Browse Scenarios above, open Targets/Projectiles CAD, or select Brush (B).",
                        )
                        .size(11.0)
                        .color(TEXT_SECONDARY),
                    );
                } else {
                    for i in 0..self.scene.targets.len() {
                        let t = &mut self.scene.targets[i];
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_label(
                                    self.selection == Some(SceneSelection::Target(i)),
                                    format!("🎯 {}", t.name),
                                )
                                .clicked()
                            {
                                self.selection = Some(SceneSelection::Target(i));
                            }
                            if ui.small_button("✏ Edit").clicked() {
                                open_target_editor = Some(i);
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("X:");
                            changed |= ui
                                .add(egui::DragValue::new(&mut t.pos.x).speed(0.3).suffix(" cm"))
                                .changed();
                            ui.label("Y:");
                            changed |= ui
                                .add(egui::DragValue::new(&mut t.pos.y).speed(0.3).suffix(" cm"))
                                .changed();
                            ui.label("Deg:");
                            changed |= ui
                                .add(egui::DragValue::new(&mut t.angle_deg).speed(1.0).suffix("°"))
                                .changed();
                        });
                    }

                    for i in 0..self.scene.projectiles.len() {
                        let (mut spd, mut ang, mut pos_v, p_name) = {
                            let p = &self.scene.projectiles[i];
                            (p.speed_kms, p.angle_deg, p.pos, p.name.clone())
                        };
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_label(
                                    self.selection == Some(SceneSelection::Projectile(i)),
                                    format!("🚀 {}", p_name),
                                )
                                .clicked()
                            {
                                self.selection = Some(SceneSelection::Projectile(i));
                            }
                            if ui.small_button("✏ Edit").clicked() {
                                open_proj_editor = Some(i);
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("X:");
                            changed |= ui
                                .add(egui::DragValue::new(&mut pos_v.x).speed(0.3).suffix(" cm"))
                                .changed();
                            ui.label("Y:");
                            changed |= ui
                                .add(egui::DragValue::new(&mut pos_v.y).speed(0.3).suffix(" cm"))
                                .changed();
                        });
                        ui.horizontal(|ui| {
                            ui.label("Speed:");
                            changed |= ui
                                .add(
                                    egui::DragValue::new(&mut spd)
                                        .range(0.0..=100.0)
                                        .speed(0.05)
                                        .suffix(" km/s"),
                                )
                                .changed();
                            ui.label("Angle:");
                            changed |= ui
                                .add(
                                    egui::DragValue::new(&mut ang)
                                        .range(-180.0..=180.0)
                                        .speed(1.0)
                                        .suffix("°"),
                                )
                                .changed();
                        });
                        self.scene.projectiles[i].pos = pos_v;
                        self.scene.projectiles[i].speed_kms = spd;
                        self.scene.projectiles[i].angle_deg = ang;
                        if self.scene.effective_self_gravity().0 && !self.scene.targets.is_empty() {
                            ui.horizontal(|ui| {
                                if ui.small_button("🌐 Orbit +").clicked() {
                                    if let Some((os, oa)) =
                                        self.scene.compute_orbit_velocity(i, false, 1.0)
                                    {
                                        self.scene.projectiles[i].speed_kms = os;
                                        self.scene.projectiles[i].angle_deg = oa;
                                        changed = true;
                                    }
                                }
                                if ui.small_button("Orbit −").clicked() {
                                    if let Some((os, oa)) =
                                        self.scene.compute_orbit_velocity(i, true, 1.0)
                                    {
                                        self.scene.projectiles[i].speed_kms = os;
                                        self.scene.projectiles[i].angle_deg = oa;
                                        changed = true;
                                    }
                                }
                                if ui.small_button("Flyby").clicked() {
                                    if let Some((os, oa)) =
                                        self.scene.compute_orbit_velocity(i, false, 0.84)
                                    {
                                        self.scene.projectiles[i].speed_kms = os;
                                        self.scene.projectiles[i].angle_deg = oa;
                                        changed = true;
                                    }
                                }
                            });
                        }
                    }
                }

                if changed {
                    self.rebuild_staging_world();
                }

                if let Some(ti) = open_target_editor {
                    self.selection = Some(SceneSelection::Target(ti));
                    if let TargetKind::Blueprint { bp } = &self.scene.targets[ti].kind {
                        self.target_bp_editor.spawn_pos = self.scene.targets[ti].pos;
                        self.target_bp_editor.spawn_angle_deg = self.scene.targets[ti].angle_deg;
                        self.target_bp_editor.load_blueprint(bp.clone(), Some(ti));
                        self.target_submode = BuilderSubMode::BlueprintCad;
                    } else {
                        self.target_submode = BuilderSubMode::ParametricRange;
                    }
                    self.tab = WorkspaceTab::Targets;
                }
                if let Some(pi) = open_proj_editor {
                    self.selection = Some(SceneSelection::Projectile(pi));
                    if let Some(bp) = &self.scene.projectiles[pi].blueprint {
                        self.proj_bp_editor.spawn_pos = self.scene.projectiles[pi].pos;
                        self.proj_bp_editor.spawn_angle_deg = self.scene.projectiles[pi].angle_deg;
                        self.proj_bp_editor.launch_speed_kms =
                            self.scene.projectiles[pi].speed_kms;
                        self.proj_bp_editor.load_blueprint(bp.clone(), Some(pi));
                        self.proj_submode = BuilderSubMode::BlueprintCad;
                    } else {
                        self.proj_submode = BuilderSubMode::ParametricRange;
                    }
                    self.tab = WorkspaceTab::Projectiles;
                }

                ui.add_space(4.0);
                let start_btn = egui::Button::new(
                    egui::RichText::new("▶ Start Simulation")
                        .strong()
                        .size(13.5)
                        .color(Color32::from_rgb(10, 22, 16)),
                )
                .fill(ACCENT_EMERALD)
                .corner_radius(CornerRadius::same(7))
                .min_size(EguiVec2::new(ui.available_width(), 32.0));
                if ui
                    .add_enabled(self.active_world_len() > 0, start_btn)
                    .clicked()
                {
                    self.start_simulation();
                }

                ui.add_space(4.0);
                ui.separator();
                ui.label(
                    egui::RichText::new("Scene Persistence (.rscene)")
                        .strong()
                        .size(11.0)
                        .color(TEXT_SECONDARY),
                );
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.scene_save_name)
                            .desired_width(145.0)
                            .hint_text("Scene name..."),
                    );
                    if ui.button("💾 Save").clicked() {
                        match save_scene_to_disk(&self.scene_save_name, &self.scene) {
                            Ok(path) => {
                                self.saved_scenes = list_saved_scenes();
                                self.set_toast(format!("Saved scene: {}", path.display()));
                            }
                            Err(e) => self.set_toast(format!("Scene save error: {e}")),
                        }
                    }
                });
                if !self.saved_scenes.is_empty() {
                    let mut load_idx: Option<usize> = None;
                    egui::ComboBox::from_id_salt("load_rscene_combo")
                        .width(220.0)
                        .selected_text("📂 Load Saved .rscene...")
                        .show_ui(ui, |ui| {
                            for (idx, (nm, _)) in self.saved_scenes.iter().enumerate() {
                                if ui.selectable_label(false, nm).clicked() {
                                    load_idx = Some(idx);
                                }
                            }
                        });
                    if let Some(idx) = load_idx {
                        let (nm, sc) = self.saved_scenes[idx].clone();
                        let snap = self.snapshot();
                        self.push_undo(snap);
                        self.scene_save_name = nm.clone();
                        self.scene = sc;
                        self.selection = None;
                        self.gauges.clear();
                        self.rebuild_staging_world();
                        self.set_toast(format!("Loaded scene '{nm}'"));
                    }
                }
            });
        }

        // --- Interactive Live Physics Tools (Q/B/E/L/G/X) ---
        studio_card(ui, "LIVE INTERACTIVE TOOLS (Q/B/E/L/G/X)", ACCENT_AMBER, |ui| {
            ui.horizontal_wrapped(|ui| {
                for tool in ActiveTool::ALL {
                    ui.selectable_value(&mut self.active_tool, tool, tool.short_label());
                }
            });
            match self.active_tool {
                ActiveTool::Interact => {
                    ui.label(
                        egui::RichText::new("Move/aim staging bodies or pan canvas; Right-drag slings projectile.")
                            .size(10.5)
                            .color(TEXT_MUTED),
                    );
                }
                ActiveTool::BrushMatter => {
                    ui.add(egui::Slider::new(&mut self.tool_radius, 0.8..=20.0).text("Brush R (cm) [ / ]"));
                    material_combo(ui, "live_brush_mat", "Matter:", &mut self.brush_mat);
                    ui.add(
                        egui::Slider::new(&mut self.brush_temp_k, 100.0..=3500.0)
                            .logarithmic(true)
                            .text("Init Temp (K)"),
                    );
                }
                ActiveTool::EraseMatter => {
                    ui.add(egui::Slider::new(&mut self.tool_radius, 0.8..=22.0).text("Eraser R (cm) [ / ]"));
                }
                ActiveTool::ThermalLaser => {
                    ui.add(egui::Slider::new(&mut self.tool_radius, 0.8..=14.0).text("Beam Waist (cm)"));
                    ui.add(egui::Slider::new(&mut self.laser_power, 0.4..=8.0).text("Power ×"));
                    ui.add(egui::Slider::new(&mut self.laser_angle_deg, -180.0..=180.0).text("Incidence °"));
                }
                ActiveTool::GravityVortex => {
                    ui.add(egui::Slider::new(&mut self.gravity_strength, 0.04..=1.2).text("Pull G-Force"));
                    ui.add(egui::Slider::new(&mut self.gravity_swirl, -0.6..=0.6).text("Vortex Swirl"));
                    ui.label(
                        egui::RichText::new("Hold Shift + LMB to Repel (White Hole).")
                            .size(10.5)
                            .color(ACCENT_CYAN),
                    );
                }
                ActiveTool::ShockBlast => {
                    ui.add(egui::Slider::new(&mut self.blast_radius, 1.5..=24.0).text("Blast R (cm)"));
                    ui.add(egui::Slider::new(&mut self.blast_vel, 0.08..=1.2).text("Impulse cm/µs"));
                }
            }
            if self.has_unreacted_energetics() {
                ui.add_space(4.0);
                let det_btn = egui::Button::new(
                    egui::RichText::new("💥 Command-Detonate All HE (D)")
                        .strong()
                        .size(11.5)
                        .color(Color32::from_rgb(25, 14, 10)),
                )
                .fill(ACCENT_AMBER)
                .min_size(EguiVec2::new(ui.available_width(), 24.0));
                if ui
                    .add(det_btn)
                    .on_hover_text("Trigger all unreacted Comp-B, Octol, C4, TNT & Thermite charges (Key: D, Shift+D at cursor)")
                    .clicked()
                {
                    self.command_detonate_now(false);
                }
            }
        });

        // --- 3D Volumetric Camera & Z-Cutaway Section ---
        if self.is_3d() {
            studio_card(ui, "3D CAMERA & CROSS-SECTION CUTAWAY", ACCENT_VIOLET, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    for vp in ViewPreset3D::ALL {
                        if ui.small_button(vp.label()).clicked() {
                            self.cam3d.apply_preset(vp);
                            if vp == ViewPreset3D::Cutaway34 {
                                self.cutaway_3d = true;
                                self.cutaway_z = 0.0;
                            }
                        }
                    }
                });
                ui.checkbox(&mut self.cutaway_3d, "✂ Z-Cutaway Cross-Section Plane");
                if self.cutaway_3d {
                    ui.add(
                        egui::Slider::new(&mut self.cutaway_z, -24.0..=24.0)
                            .text("Slice Z (cm)"),
                    );
                }
                ui.checkbox(&mut self.show_grid_3d, "3D Metric Reference Grid");
                ui.label(
                    egui::RichText::new(format!(
                        "3D Spacing dx={:.2} cm | Yaw {:.0}° Pitch {:.0}° Dist {:.0} cm",
                        self.world3d.dx,
                        self.cam3d.yaw.to_degrees(),
                        self.cam3d.pitch.to_degrees(),
                        self.cam3d.distance
                    ))
                    .monospace()
                    .size(10.0)
                    .color(TEXT_SECONDARY),
                );
            });
        }

        // --- Visualization Modes ---
        studio_card(ui, "VISUALIZATION CHANNELS (KEYS 1–8)", ACCENT_CYAN, |ui| {
            egui::Grid::new("vis_mode_grid")
                .num_columns(2)
                .spacing([5.0, 5.0])
                .show(ui, |ui| {
                    for (idx, mode) in VisMode::ALL.iter().enumerate() {
                        if ui
                            .selectable_label(self.vis_mode == *mode, mode.label())
                            .clicked()
                        {
                            self.vis_mode = *mode;
                        }
                        if idx % 2 == 1 {
                            ui.end_row();
                        }
                    }
                });
            ui.add_space(2.0);
            draw_mode_legend(ui, self.vis_mode);
        });

        // --- GPU Compute & Continuum Solver ---
        let solver_title = if cfg!(target_arch = "wasm32") {
            "WEBGPU / WEBGL2 & SOLVER"
        } else {
            "VULKAN GPU & CONTINUUM SOLVER"
        };
        studio_card(ui, solver_title, ACCENT_VIOLET, |ui| {
            #[cfg(not(target_arch = "wasm32"))]
            {
                if let Some(vk) = &self.vulkan_engine {
                    ui.checkbox(
                        &mut self.use_vulkan_gpu,
                        egui::RichText::new("⚡ Vulkan GPU Compute Acceleration")
                            .strong()
                            .color(ACCENT_EMERALD),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "{} ({} | {:.2} ms/frame)",
                            vk.device_name,
                            if vk.is_unified_mem { "UMA Zero-Copy" } else { "VRAM" },
                            self.physics_ms
                        ))
                        .monospace()
                        .size(10.0)
                        .color(TEXT_SECONDARY),
                    );
                } else {
                    ui.colored_label(
                        ACCENT_AMBER,
                        format!(
                            "Vulkan unavailable ({}) — Rayon CPU fallback",
                            self.vulkan_init_err.as_deref().unwrap_or("no device")
                        ),
                    );
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                let wgpu_dev_name = if self.is_3d() {
                    self.webgpu_engine_3d.as_ref().map(|e| e.device_name.as_str())
                } else {
                    self.webgpu_engine.as_ref().map(|e| e.device_name.as_str())
                };
                if let Some(dev_name) = wgpu_dev_name {
                    ui.checkbox(
                        &mut self.use_vulkan_gpu,
                        egui::RichText::new("⚡ WebGPU Compute Shaders")
                            .strong()
                            .color(ACCENT_EMERALD),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "WebGPU ({}) | {:.2} ms/batch",
                            dev_name, self.physics_ms
                        ))
                        .monospace()
                        .size(10.0)
                        .color(TEXT_SECONDARY),
                    );
                } else {
                    ui.colored_label(
                        ACCENT_CYAN,
                        format!("Renderer: {} — WASM CPU Physics", self.web_gfx_backend),
                    );
                }
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Web API:").size(10.5).color(TEXT_MUTED));
                    if ui
                        .selectable_label(self.web_gfx_backend == "WebGPU", "WebGPU")
                        .clicked()
                    {
                        if let Some(w) = web_sys::window() {
                            let _ = w.location().set_search("?backend=webgpu");
                        }
                    }
                    if ui
                        .selectable_label(self.web_gfx_backend == "WebGL2", "WebGL2")
                        .clicked()
                    {
                        if let Some(w) = web_sys::window() {
                            let _ = w.location().set_search("?backend=webgl");
                        }
                    }
                });
            }
            ui.add(
                egui::Slider::new(&mut self.time_scale, 0.05..=4.0)
                    .logarithmic(true)
                    .text("Slow-Mo / Speed"),
            );
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for &(mult, lbl) in &[
                    (0.10f32, "0.1×"),
                    (0.25, "0.25×"),
                    (0.50, "0.5×"),
                    (1.00, "1×"),
                    (2.00, "2×"),
                    (4.00, "4×"),
                ] {
                    let active = (self.time_scale - mult).abs() < 0.015;
                    if ui.selectable_label(active, lbl).clicked() {
                        self.time_scale = mult;
                    }
                }
            });
            ui.add(egui::Slider::new(&mut self.substeps_per_frame, 1..=32).text("Substeps / Frame"));
            ui.label(
                egui::RichText::new(format!(
                    "CFL dt = {:.4} µs | 4-step Courant batching | CFL OK",
                    self.active_last_dt()
                ))
                .monospace()
                .size(10.0)
                .color(ACCENT_EMERALD),
            );

            let mut grav_changed = false;
            let (eff_grav, _) = self.scene.effective_self_gravity();
            if self.phase == SimPhase::Staging {
                grav_changed |= ui
                    .checkbox(&mut self.scene.self_gravity, "Planetary Self-Gravity")
                    .changed();
                if eff_grav {
                    if self.scene.grav_g <= 0.0 {
                        self.scene.grav_g = 7.5e-5;
                    }
                    if !self.scene.self_gravity {
                        ui.label(
                            egui::RichText::new("Auto-active (Attractor / Repulsor material)")
                                .size(10.0)
                                .color(Color32::from_rgb(95, 215, 255)),
                        );
                    }
                    grav_changed |= ui
                        .add(
                            egui::Slider::new(&mut self.scene.grav_g, 5.0e-6..=4.0e-4)
                                .logarithmic(true)
                                .text("Gravity G"),
                        )
                        .changed();
                }
                if grav_changed {
                    self.rebuild_staging_world();
                }
            } else if self.is_3d() {
                ui.checkbox(&mut self.world3d.self_gravity, "Planetary Self-Gravity (3D)");
                if self.world3d.self_gravity {
                    if self.world3d.grav_g <= 0.0 {
                        self.world3d.grav_g = 6.0e-6;
                    }
                    ui.add(
                        egui::Slider::new(&mut self.world3d.grav_g, 5.0e-7..=8.0e-5)
                            .logarithmic(true)
                            .text("3D Gravity G"),
                    );
                }
            } else {
                ui.checkbox(&mut self.world.self_gravity, "Planetary Self-Gravity");
                if self.world.self_gravity {
                    if self.world.grav_g <= 0.0 {
                        self.world.grav_g = 7.0e-5;
                    }
                    ui.add(
                        egui::Slider::new(&mut self.world.grav_g, 5.0e-6..=4.0e-4)
                            .logarithmic(true)
                            .text("Gravity G"),
                    );
                }
            }

            ui.add(
                egui::Slider::new(&mut self.live_fire_speed_mult, 0.2..=10.0)
                    .text("Right-Drag Fire Speed ×"),
            );
            egui::Grid::new("sim_view_toggles")
                .num_columns(2)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    ui.checkbox(&mut self.motion_trails, "Motion Trails");
                    ui.checkbox(&mut self.show_starfield, "Parallax Stars");
                    ui.end_row();
                    ui.checkbox(&mut self.show_vel_vectors, "Vectors (V)");
                    ui.checkbox(&mut self.show_hud_graphs, "HUD Graphs");
                    ui.end_row();
                    ui.checkbox(&mut self.auto_slowmo, "Bullet-Time");
                    ui.end_row();
                });

            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Cam Track:").size(11.0).color(TEXT_SECONDARY));
                for mode in CameraTrackMode::ALL {
                    ui.selectable_value(&mut self.camera_track, mode, mode.label());
                }
            });
        });

        // --- Offline Pre-Render Baker, Zero-Lag Movable Area & MP4 Video Export ---
        studio_card(ui, "RENDER, BAKE & EXPORT (MP4 / MOVABLE)", ACCENT_VIOLET, |ui| {
            ui.label(
                egui::RichText::new(
                    "Pre-bake particle physics once, then pan/orbit/zoom at 60 FPS with zero physics lag or export MP4 / Movable HTML.",
                )
                .size(10.5)
                .color(TEXT_MUTED),
            );
            ui.add_space(3.0);

            egui::Grid::new("bake_export_cfg")
                .num_columns(2)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("Frames:").size(11.0).color(TEXT_SECONDARY));
                    ui.add(egui::Slider::new(&mut self.bake_frames, 30..=360).suffix(" f"));
                    ui.end_row();

                    ui.label(egui::RichText::new("Substeps / Frame:").size(11.0).color(TEXT_SECONDARY));
                    ui.add(egui::Slider::new(&mut self.bake_substeps, 1..=24));
                    ui.end_row();

                    ui.label(egui::RichText::new("Playback FPS:").size(11.0).color(TEXT_SECONDARY));
                    ui.horizontal(|ui| {
                        for fps in [24u16, 30, 60] {
                            ui.selectable_value(&mut self.bake_fps, fps, format!("{fps}"));
                        }
                    });
                    ui.end_row();

                    ui.label(egui::RichText::new("MP4 Quality:").size(11.0).color(TEXT_SECONDARY));
                    ui.horizontal(|ui| {
                        for res in Mp4Resolution::ALL {
                            ui.selectable_value(&mut self.mp4_res, res, res.label());
                        }
                    });
                    ui.end_row();
                });

            ui.add_space(4.0);
            let baking = self.bake_job.is_some();
            ui.horizontal_wrapped(|ui| {
                let bake_btn = egui::Button::new(
                    egui::RichText::new("🎞 Bake Movable Area")
                        .strong()
                        .size(11.5)
                        .color(Color32::WHITE),
                )
                .fill(Color32::from_rgb(56, 36, 94))
                .stroke(Stroke::new(1.0_f32, ACCENT_VIOLET));
                if ui
                    .add_enabled(!baking && self.active_world_len() > 0, bake_btn)
                    .on_hover_text("Pre-compute frames into a zero-lag movable 2D/3D playback area")
                    .clicked()
                {
                    self.start_bake(false);
                }

                let mp4_bake_btn = egui::Button::new(
                    egui::RichText::new("🎬 Bake & Export MP4")
                        .strong()
                        .size(11.5)
                        .color(Color32::from_rgb(12, 20, 28)),
                )
                .fill(ACCENT_CYAN);
                if ui
                    .add_enabled(!baking && self.active_world_len() > 0, mp4_bake_btn)
                    .on_hover_text("Pre-bake frames and immediately encode H.264 MP4 from current camera")
                    .clicked()
                {
                    self.start_bake(true);
                }

                if baking && ui.button("✖ Cancel Bake").clicked() {
                    self.cancel_bake_job();
                    self.set_toast("Bake cancelled");
                }
            });

            let has_timeline = if self.is_3d() {
                self.timeline3d.keyframes.len() >= 2
            } else {
                self.timeline.keyframes.len() >= 2
            };
            let has_source = self.baked_anim.is_some() || has_timeline;

            if let Some(anim) = &self.baked_anim {
                ui.add_space(3.0);
                ui.label(
                    egui::RichText::new(format!(
                        "Cached: '{}' ({} · {}f @ {} FPS · {:.1} MB)",
                        anim.name,
                        if anim.is_3d { "3D" } else { "2D" },
                        anim.frames.len(),
                        anim.fps,
                        anim.approx_mem_mb()
                    ))
                    .monospace()
                    .size(10.0)
                    .color(ACCENT_VIOLET),
                );
            }

            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                if self.baked_anim.is_some() {
                    if self.phase == SimPhase::BakedPlayback {
                        if ui.button("↩ Back to Live").clicked() {
                            self.exit_baked_playback();
                        }
                    } else if ui.button("▶ Open Movable Player").clicked() {
                        self.enter_baked_playback();
                    }
                }
                if ui
                    .add_enabled(has_source && !baking, egui::Button::new("🎬 Export MP4"))
                    .on_hover_text("Encode MP4 from baked cache (or recorded timeline) using current camera")
                    .clicked()
                {
                    self.export_baked_mp4_now();
                }
                if ui
                    .add_enabled(has_source && !baking, egui::Button::new("💾 Save .rplay"))
                    .on_hover_text("Save compact zero-lag movable replay to replays/ for instant reload")
                    .clicked()
                {
                    self.save_baked_rplay_now();
                }
                if ui
                    .add_enabled(has_source && !baking, egui::Button::new("🌐 Movable .html"))
                    .on_hover_text("Export single-file offline HTML5 interactive pan/orbit/zoom player (zero physics)")
                    .clicked()
                {
                    self.export_movable_html_now();
                }
            });

            if !self.saved_rplays.is_empty() {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    ui.add_space(3.0);
                    let mut pick_path: Option<std::path::PathBuf> = None;
                    egui::ComboBox::from_id_salt("load_saved_rplay_combo")
                        .width(280.0)
                        .selected_text(format!(
                            "📂 Load Saved .rplay ({})...",
                            self.saved_rplays.len()
                        ))
                        .show_ui(ui, |ui| {
                            for (stem, path) in &self.saved_rplays {
                                if ui.selectable_label(false, stem).clicked() {
                                    pick_path = Some(path.clone());
                                }
                            }
                        });
                    if let Some(p) = pick_path {
                        self.load_baked_rplay_now(&p);
                    }
                }
            }
        });

        // --- Laboratory Instrumentation, Gauges & Data Export ---
        studio_card(ui, "LAB INSTRUMENTATION & CAPTURES", ACCENT_EMERALD, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.caliper_mode, "📏 Caliper & RHAe (M)");
                if self.caliper_line.is_some() && ui.small_button("Clear Ray").clicked() {
                    self.caliper_line = None;
                }
            });
            ui.label(
                egui::RichText::new("Alt+Click particles to pin up to 8 Lagrangian Witness Gauges.")
                    .size(10.5)
                    .color(TEXT_MUTED),
            );
            if !self.gauges.gauges.is_empty() {
                ui.horizontal(|ui| {
                    for ch in GaugeChannel::ALL {
                        ui.selectable_value(&mut self.gauges.channel, ch, ch.short_label());
                    }
                });
                if ui
                    .small_button(format!(
                        "✖ Clear {} Witness Gauge(s)",
                        self.gauges.gauges.len()
                    ))
                    .clicked()
                {
                    self.gauges.clear();
                }
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button("📊 CSV").clicked() {
                    self.export_csv_now();
                }
                if ui.button("📷 PNG (F12)").clicked() {
                    self.export_png_now();
                }
                let gif_label = if self.gif_recording {
                    format!("⏹ Save GIF ({}f)", self.gif_frames.len())
                } else {
                    "🔴 Record GIF".to_string()
                };
                if ui.button(gif_label).clicked() {
                    self.toggle_or_save_gif_now();
                }
                if ui.button("🎞 Replay GIF").clicked() {
                    self.export_replay_gif_now();
                }
                if ui.button("🌐 Remnants").clicked() {
                    self.remnant_report = Some(analyze_remnant_clusters(&self.world));
                }
            });
            if let Some(rep) = &self.remnant_report {
                Frame::new()
                    .fill(Color32::from_rgb(12, 18, 28))
                    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        egui::Grid::new("remnant_metrics_grid")
                            .num_columns(2)
                            .spacing([12.0, 2.0])
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new("Clusters").size(10.5).color(TEXT_MUTED));
                                ui.label(egui::RichText::new(format!("{}", rep.cluster_count)).monospace().strong().size(10.5).color(ACCENT_CYAN));
                                ui.end_row();
                                ui.label(egui::RichText::new("Largest / 2nd").size(10.5).color(TEXT_MUTED));
                                ui.label(egui::RichText::new(format!("{:.1}% / {:.1}%", rep.largest_mass_frac * 100.0, rep.second_mass_frac * 100.0)).monospace().size(10.5).color(ACCENT_EMERALD));
                                ui.end_row();
                                ui.label(egui::RichText::new("Bound / Escaped").size(10.5).color(TEXT_MUTED));
                                ui.label(egui::RichText::new(format!("{:.1}% / {:.1}%", rep.bound_mass_frac * 100.0, rep.escaped_mass_frac * 100.0)).monospace().size(10.5).color(TEXT_PRIMARY));
                                ui.end_row();
                                ui.label(egui::RichText::new("Peak Ejecta").size(10.5).color(TEXT_MUTED));
                                ui.label(egui::RichText::new(format!("{:.2} km/s", rep.peak_ejecta_kms)).monospace().size(10.5).color(ACCENT_AMBER));
                                ui.end_row();
                            });
                    });
            }
            let (latest_opt, det_cnt, frac_cnt, melt_cnt) = if self.is_3d() {
                (
                    self.world3d.history.last().copied(),
                    self.world3d.detonated_count,
                    self.world3d.fractured_count,
                    self.world3d.melted_count,
                )
            } else {
                (
                    self.world.history.last().copied(),
                    self.world.detonated_count,
                    self.world.fractured_count,
                    self.world.melted_count,
                )
            };
            if let Some(latest) = latest_opt {
                let ke = latest.kinetic_energy.max(0.0);
                let ie = latest.internal_energy.max(0.0);
                let ee = latest.elastic_energy.max(0.0);
                let tot_e = (ke + ie + ee).max(1e-6);
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(format!(
                        "Session Peak: {:.1} GPa | {:.2} km/s  (Det {} · Spall {} · Melt {})",
                        self.peak_press_gpa_session.max(latest.peak_pressure_gpa),
                        self.peak_vel_kms_session.max(latest.max_speed_kms),
                        det_cnt,
                        frac_cnt,
                        melt_cnt,
                    ))
                    .monospace()
                    .size(10.0)
                    .color(TEXT_SECONDARY),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "Energy Split: KE {:4.1}% | Thermal {:4.1}% | Elastic {:4.1}%",
                        100.0 * ke / tot_e,
                        100.0 * ie / tot_e,
                        100.0 * ee / tot_e,
                    ))
                    .monospace()
                    .size(10.0)
                    .color(ACCENT_CYAN),
                );
            }
        });

        // --- Scenario Brief ---
        studio_card(ui, "SCENARIO BRIEF & REFERENCE", TEXT_SECONDARY, |ui| {
            ui.label(
                egui::RichText::new(self.preset.description())
                    .size(11.0)
                    .color(TEXT_SECONDARY),
            );
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Press")
                        .size(10.5)
                        .color(TEXT_MUTED),
                );
                keycap_badge(ui, "F1");
                ui.label(
                    egui::RichText::new("for Hotkeys & Solver Reference")
                        .size(10.5)
                        .color(TEXT_MUTED),
                );
            });
        });
    }

    fn draw_viewport(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let avail = ui.available_size();
        let (rect, response) = ui.allocate_exact_size(avail, Sense::click_and_drag());

        let vp_w = rect.width().max(64.0);
        let vp_h = rect.height().max(64.0);

        // Camera zoom centered on cursor (scroll wheel + touchpad pinch)
        if response.hovered() {
            let (scroll, pinch) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let zoom_factor = (scroll * 0.0022).exp() * pinch;
            if (zoom_factor - 1.0).abs() > 1e-4 {
                if let Some(hover_pos) = response.hover_pos() {
                    let local = Vec2::new(hover_pos.x - rect.min.x, hover_pos.y - rect.min.y);
                    let before = self.cam.screen_to_world(local, vp_w, vp_h);
                    self.cam.zoom = (self.cam.zoom * zoom_factor).clamp(0.20, 180.0);
                    let after = self.cam.screen_to_world(local, vp_w, vp_h);
                    self.cam.center += before - after;
                } else {
                    self.cam.zoom = (self.cam.zoom * zoom_factor).clamp(0.20, 180.0);
                }
            }
        }

        // Handle pointer drags & clicks
        let pointer_local = response
            .interact_pointer_pos()
            .or_else(|| response.hover_pos())
            .map(|p| Vec2::new(p.x - rect.min.x, p.y - rect.min.y));
        self.hover_world_pos = pointer_local.map(|lp| self.cam.screen_to_world(lp, vp_w, vp_h));

        let middle_pressed =
            response.hovered() && ctx.input(|i| i.pointer.button_pressed(PointerButton::Middle));
        let middle_released = ctx.input(|i| i.pointer.button_released(PointerButton::Middle));
        if middle_pressed {
            self.canvas_drag = Some(CanvasDrag::PanCamera);
        } else if middle_released && matches!(self.canvas_drag, Some(CanvasDrag::PanCamera)) {
            self.canvas_drag = None;
        }
        if matches!(self.canvas_drag, Some(CanvasDrag::PanCamera)) {
            let delta = ctx.input(|i| i.pointer.delta());
            self.cam.center.x -= delta.x / self.cam.zoom;
            self.cam.center.y += delta.y / self.cam.zoom;
        }

        if let Some(local_p) = pointer_local {
            let world_p = self.cam.screen_to_world(local_p, vp_w, vp_h);
            let left_pressed =
                response.hovered() && ctx.input(|i| i.pointer.button_pressed(PointerButton::Primary));
            let right_pressed =
                response.hovered() && ctx.input(|i| i.pointer.button_pressed(PointerButton::Secondary));
            let left_released = ctx.input(|i| i.pointer.button_released(PointerButton::Primary));
            let right_released = ctx.input(|i| i.pointer.button_released(PointerButton::Secondary));

            let alt_held = ctx.input(|i| i.modifiers.alt);

            if right_pressed {
                self.canvas_drag = Some(CanvasDrag::CreateProjectile { start: world_p });
            } else if left_pressed && alt_held {
                if let Some(msg) = self.gauges.toggle_or_pin_at(&self.world, world_p) {
                    self.set_toast(msg);
                }
            } else if left_pressed && self.caliper_mode {
                self.caliper_line = Some((world_p, world_p));
                self.canvas_drag = Some(CanvasDrag::MeasureCaliper { start: world_p });
            } else if left_pressed && self.active_tool != ActiveTool::Interact {
                if self.phase == SimPhase::Staging {
                    self.phase = SimPhase::Running;
                    self.paused = matches!(
                        self.active_tool,
                        ActiveTool::BrushMatter | ActiveTool::EraseMatter
                    );
                    self.prev_detonated_count = self.world.detonated_count;
                }
                match self.active_tool {
                    ActiveTool::BrushMatter => {
                        let bid = self.world.alloc_body_id();
                        self.canvas_drag = Some(CanvasDrag::UseToolBrush { body_id: bid });
                        self.apply_live_tool_continuous(world_p);
                    }
                    ActiveTool::EraseMatter => {
                        self.canvas_drag = Some(CanvasDrag::UseToolErase);
                        self.apply_live_tool_continuous(world_p);
                    }
                    ActiveTool::ThermalLaser => {
                        self.canvas_drag = Some(CanvasDrag::UseToolLaser);
                        self.apply_live_tool_continuous(world_p);
                    }
                    ActiveTool::GravityVortex => {
                        let repel = ctx.input(|i| i.modifiers.shift);
                        self.canvas_drag = Some(CanvasDrag::UseToolGravity { repel });
                        self.apply_live_tool_continuous(world_p);
                    }
                    ActiveTool::ShockBlast => {
                        self.timeline.commit_branch(&mut self.world);
                        let hit = self.world.trigger_shock_blast(
                            world_p,
                            self.blast_radius,
                            self.blast_vel,
                            4800.0,
                        );
                        self.paused = false;
                        if hit > 0 {
                            if self.auto_slowmo {
                                self.slowmo_timer = 0.45;
                            }
                            self.gauges.record_now(&self.world);
                        }
                    }
                    ActiveTool::Interact => {}
                }
            } else if left_pressed && self.phase == SimPhase::Staging {
                let handle_tol = (14.0 / self.cam.zoom).max(2.2);
                let mut picked_handle = None;

                // Check velocity arrowhead handles first!
                for (i, p) in self.scene.projectiles.iter().enumerate() {
                    let tip = Self::velocity_handle_world(p.pos, p.vel_cm_per_us());
                    if (world_p - tip).length() <= handle_tol {
                        picked_handle = Some(SceneSelection::Projectile(i));
                        break;
                    }
                }
                if picked_handle.is_none() {
                    for (i, t) in self.scene.targets.iter().enumerate() {
                        if t.vel.length_squared() > 1e-10 {
                            let tip = Self::velocity_handle_world(t.pos, t.vel);
                            if (world_p - tip).length() <= handle_tol {
                                picked_handle = Some(SceneSelection::Target(i));
                                break;
                            }
                        }
                    }
                }

                if let Some(sel) = picked_handle {
                    self.pending_drag_undo = Some(self.snapshot());
                    self.selection = Some(sel);
                    self.canvas_drag = Some(CanvasDrag::AimVelocity { sel });
                } else if let Some((sel, obj_pos)) = self.hit_test_scene(world_p) {
                    self.pending_drag_undo = Some(self.snapshot());
                    self.selection = Some(sel);
                    self.canvas_drag = Some(CanvasDrag::MoveObject {
                        sel,
                        grab_offset: obj_pos - world_p,
                    });
                    match sel {
                        SceneSelection::Target(_) => {
                            if self.tab == WorkspaceTab::Projectiles {
                                self.tab = WorkspaceTab::Targets;
                                self.target_submode = BuilderSubMode::ParametricRange;
                            }
                        }
                        SceneSelection::Projectile(_) => {
                            if self.tab == WorkspaceTab::Targets {
                                self.tab = WorkspaceTab::Projectiles;
                                self.proj_submode = BuilderSubMode::ParametricRange;
                            }
                        }
                    }
                } else {
                    match self.tab {
                        WorkspaceTab::Targets => {
                            self.canvas_drag = Some(CanvasDrag::CreateTargetShape {
                                shape: self.target_shape,
                                start: world_p,
                            });
                        }
                        WorkspaceTab::Projectiles => {
                            self.canvas_drag = Some(CanvasDrag::CreateProjectile { start: world_p });
                        }
                        WorkspaceTab::Simulation => {
                            self.canvas_drag = Some(CanvasDrag::PanCamera);
                        }
                    }
                }
            } else if left_pressed && self.phase == SimPhase::Running {
                self.canvas_drag = Some(CanvasDrag::PanCamera);
            }

            // Live drag updates
            match self.canvas_drag {
                Some(CanvasDrag::MoveObject { sel, grab_offset }) => {
                    let new_pos = world_p + grab_offset;
                    let mut moved = false;
                    match sel {
                        SceneSelection::Target(i)
                            if i < self.scene.targets.len()
                                && (self.scene.targets[i].pos - new_pos).length_squared()
                                    > 1e-4 =>
                        {
                            self.scene.targets[i].pos = new_pos;
                            moved = true;
                        }
                        SceneSelection::Projectile(i)
                            if i < self.scene.projectiles.len()
                                && (self.scene.projectiles[i].pos - new_pos).length_squared()
                                    > 1e-4 =>
                        {
                            self.scene.projectiles[i].pos = new_pos;
                            moved = true;
                        }
                        _ => {}
                    }
                    if moved {
                        self.rebuild_staging_world();
                    }
                    if left_released {
                        if let Some(snap) = self.pending_drag_undo.take() {
                            if snap.scene != self.scene {
                                self.push_undo(snap);
                            }
                        }
                        self.canvas_drag = None;
                    }
                }
                Some(CanvasDrag::AimVelocity { sel }) => {
                    let origin = match sel {
                        SceneSelection::Projectile(i) if i < self.scene.projectiles.len() => {
                            self.scene.projectiles[i].pos
                        }
                        SceneSelection::Target(i) if i < self.scene.targets.len() => {
                            self.scene.targets[i].pos
                        }
                        _ => Vec2::ZERO,
                    };
                    let d = world_p - origin;
                    let len = d.length();
                    let speed_kms = (((len - 4.5).max(0.0) / 2.2).powf(1.0 / 0.65)).clamp(0.05, 100.0);
                    let angle_deg = if len > 1e-4 {
                        d.y.atan2(d.x).to_degrees()
                    } else {
                        0.0
                    };
                    let mut aimed = false;
                    match sel {
                        SceneSelection::Projectile(i) if i < self.scene.projectiles.len() => {
                            let p = &mut self.scene.projectiles[i];
                            if (p.speed_kms - speed_kms).abs() > 0.01
                                || (p.angle_deg - angle_deg).abs() > 0.2
                            {
                                p.speed_kms = speed_kms;
                                p.angle_deg = angle_deg;
                                aimed = true;
                            }
                        }
                        SceneSelection::Target(i) if i < self.scene.targets.len() => {
                            let t = &mut self.scene.targets[i];
                            if (t.speed_kms() - speed_kms).abs() > 0.01
                                || (t.vel_angle_deg() - angle_deg).abs() > 0.2
                            {
                                t.set_speed_and_angle(speed_kms, angle_deg);
                                aimed = true;
                            }
                        }
                        _ => {}
                    }
                    if aimed {
                        self.rebuild_staging_world();
                    }
                    if left_released {
                        if let Some(snap) = self.pending_drag_undo.take() {
                            if snap.scene != self.scene {
                                self.push_undo(snap);
                            }
                        }
                        self.canvas_drag = None;
                    }
                }
                Some(CanvasDrag::CreateTargetShape { shape, start }) if left_released => {
                    if let Some(spec) = self.build_target_from_drag(shape, start, world_p) {
                        let snap = self.snapshot();
                        let idx = self.scene.targets.len();
                        self.scene.targets.push(spec);
                        self.selection = Some(SceneSelection::Target(idx));
                        self.push_undo(snap);
                        self.rebuild_staging_world();
                    }
                    self.canvas_drag = None;
                }
                Some(CanvasDrag::CreateProjectile { start })
                    if left_released || right_released =>
                {
                    let pull = world_p - start;
                    let mut spec = self.proj_template.clone();
                    spec.pos = start;
                    if pull.length() > 0.6 {
                        let v_cm_us =
                            (pull * 0.024 * self.live_fire_speed_mult).clamp_length_max(10.0);
                        spec.set_vel_cm_per_us(v_cm_us);
                    }
                    if self.phase == SimPhase::Staging {
                        let snap = self.snapshot();
                        let idx = self.scene.projectiles.len();
                        self.scene.projectiles.push(spec);
                        self.selection = Some(SceneSelection::Projectile(idx));
                        self.push_undo(snap);
                        self.rebuild_staging_world();
                    } else {
                        self.timeline.commit_branch(&mut self.world);
                        spec.spawn_into(&mut self.world);
                    }
                    self.canvas_drag = None;
                }
                Some(CanvasDrag::MeasureCaliper { start }) => {
                    self.caliper_line = Some((start, world_p));
                    if left_released {
                        self.canvas_drag = None;
                    }
                }
                Some(CanvasDrag::UseToolBrush { .. })
                | Some(CanvasDrag::UseToolErase)
                | Some(CanvasDrag::UseToolLaser)
                | Some(CanvasDrag::UseToolGravity { .. }) => {
                    if let CanvasDrag::UseToolGravity { .. } =
                        self.canvas_drag.expect("checked match")
                    {
                        let repel = ctx.input(|i| i.modifiers.shift);
                        self.canvas_drag = Some(CanvasDrag::UseToolGravity { repel });
                    }
                    if left_released {
                        self.canvas_drag = None;
                        self.last_gravity_well = None;
                    } else if ctx.input(|i| i.pointer.button_down(PointerButton::Primary)) {
                        self.apply_live_tool_continuous(world_p);
                    }
                }
                Some(CanvasDrag::PanCamera) if left_released || right_released => {
                    self.canvas_drag = None;
                }
                _ => {}
            }
        }

        // Render continuum pixel buffer and upload texture ONLY when state or camera changed
        // (Zero rasterization, zero clone, zero texture upload on pause/hover!)
        let rw = (vp_w.round() as usize).clamp(64, 4096);
        let rh = (vp_h.round() as usize).clamp(64, 2560);
        let trails_active = self.motion_trails && self.phase == SimPhase::Running && !self.paused;
        let render_cam = self.cam;
        let render_key = ViewportRenderKey {
            world_id: self.world.world_id,
            state_epoch: self.world.state_epoch,
            world_len: self.world.len(),
            width: rw,
            height: rh,
            center_x_bits: render_cam.center.x.to_bits(),
            center_y_bits: render_cam.center.y.to_bits(),
            zoom_bits: render_cam.zoom.to_bits(),
            vis_mode: self.vis_mode,
            trails_active,
            show_starfield: self.show_starfield,
        };

        if self.texture.is_none() || self.last_render_key != Some(render_key) {
            let t_ren = Instant::now();
            self.canvas.render_with_opts(
                &self.world,
                &render_cam,
                rw,
                rh,
                self.vis_mode,
                trails_active,
                self.show_starfield,
            );
            self.render_ms = 0.85 * self.render_ms + 0.15 * (t_ren.elapsed().as_secs_f32() * 1000.0);

            if self.gif_recording
                && self.phase == SimPhase::Running
                && !self.paused
                && self.world.step_count >= self.last_gif_capture_step + 4
            {
                self.gif_frames
                    .push(quantize_rgba_downsampled(&self.canvas.pixels, rw, rh, 520));
                self.last_gif_capture_step = self.world.step_count;
                if self.gif_frames.len() >= 120 {
                    self.toggle_or_save_gif_now();
                }
            }

            let color_image = ColorImage {
                size: [rw, rh],
                pixels: self.canvas.pixels.clone(),
            };
            match &mut self.texture {
                Some(tex) => tex.set(color_image, TextureOptions::NEAREST),
                None => {
                    self.texture = Some(ctx.load_texture(
                        "continuum_viewport",
                        color_image,
                        TextureOptions::NEAREST,
                    ));
                }
            }
            self.last_render_key = Some(render_key);
        }
        if let Some(tex) = &self.texture {
            ui.painter().image(
                tex.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        let painter = ui.painter_at(rect);

        // Draw Staging Scene Gizmos (bounding outlines, trajectory rays, velocity arrows & handles)
        if self.phase == SimPhase::Staging {
            self.draw_staging_gizmos(&painter, rect, vp_w, vp_h);
        }

        // Draw active drag creation previews
        if let (Some(drag), Some(hover_screen)) = (self.canvas_drag, response.hover_pos()) {
            let local_end = Vec2::new(hover_screen.x - rect.min.x, hover_screen.y - rect.min.y);
            let end_w = self.cam.screen_to_world(local_end, vp_w, vp_h);
            match drag {
                CanvasDrag::CreateProjectile { start } => {
                    let p0_s = self.cam.world_to_screen(start, vp_w, vp_h);
                    let p1_s = self.cam.world_to_screen(end_w, vp_w, vp_h);
                    let sp0 = Pos2::new(rect.min.x + p0_s.x, rect.min.y + p0_s.y);
                    let sp1 = Pos2::new(rect.min.x + p1_s.x, rect.min.y + p1_s.y);
                    let pull = end_w - start;
                    let v_vec = (pull * 0.024 * self.live_fire_speed_mult).clamp_length_max(10.0);
                    let speed_kms = if pull.length() > 0.6 {
                        v_vec.length() * 10.0
                    } else {
                        self.proj_template.speed_kms
                    };
                    let preview_angle = if pull.length() > 0.6 {
                        pull.y.atan2(pull.x).to_degrees()
                    } else {
                        self.proj_template.angle_deg
                    };
                    let mut preview_proj = self.proj_template.clone();
                    preview_proj.pos = start;
                    preview_proj.angle_deg = preview_angle;
                    let to_screen = |w: Vec2| -> Pos2 {
                        let s = self.cam.world_to_screen(w, vp_w, vp_h);
                        Pos2::new(rect.min.x + s.x, rect.min.y + s.y)
                    };
                    draw_projectile_outline(
                        &painter,
                        &to_screen,
                        self.cam.zoom,
                        &preview_proj,
                        Stroke::new(1.6_f32, Color32::from_rgb(100, 220, 255)),
                    );
                    painter.line_segment(
                        [sp0, sp1],
                        Stroke::new(2.2_f32, Color32::from_rgb(255, 195, 70)),
                    );
                    painter.text(
                        Pos2::new(sp1.x + 10.0, sp1.y - 10.0),
                        Align2::LEFT_BOTTOM,
                        format!(
                            "Launch: {:.2} km/s\n{} [{}]",
                            speed_kms,
                            self.proj_template.shape.name(),
                            self.proj_template.mat.props().short_name
                        ),
                        FontId::monospace(12.0),
                        Color32::from_rgb(255, 225, 120),
                    );
                }
                CanvasDrag::CreateTargetShape { shape, start } => {
                    let to_screen = |w: Vec2| -> Pos2 {
                        let s = self.cam.world_to_screen(w, vp_w, vp_h);
                        Pos2::new(rect.min.x + s.x, rect.min.y + s.y)
                    };
                    let preview_stroke = Stroke::new(2.0_f32, Color32::from_rgb(95, 225, 255));
                    if let Some(preview_spec) = self.build_target_from_drag(shape, start, end_w) {
                        draw_target_outline(&painter, &to_screen, self.cam.zoom, &preview_spec, preview_stroke);
                        let p1 = to_screen(end_w);
                        let dim_text = match &preview_spec.kind {
                            TargetKind::SolidBox { width, height, .. } => {
                                format!("{}: {:.1} × {:.1} cm", shape.short_label(), width, height)
                            }
                            TargetKind::Ellipse { rx, ry, .. } => {
                                format!("{}: {:.1} × {:.1} cm", shape.short_label(), 2.0 * rx, 2.0 * ry)
                            }
                            TargetKind::HollowRing { outer_r, wall_thick, .. } => {
                                format!("Ring R={:.1} cm (wall {:.1} cm)", outer_r, wall_thick)
                            }
                            TargetKind::TriangleWedge { width, height, .. } => {
                                format!("Wedge: {:.1} × {:.1} cm", width, height)
                            }
                            TargetKind::CompositePlate { height, layers } => {
                                let w: f32 = layers.iter().map(|l| l.thickness).sum();
                                format!("Composite: {:.1} × {:.1} cm", w, height)
                            }
                            TargetKind::LayeredPlanet { shells } => {
                                let r: f32 = shells.iter().map(|s| s.thickness).sum();
                                format!("Planet R={:.1} cm", r)
                            }
                            TargetKind::Blueprint { bp } => {
                                format!("Blueprint: {}", bp.name)
                            }
                        };
                        painter.text(
                            Pos2::new(p1.x + 10.0, p1.y - 10.0),
                            Align2::LEFT_BOTTOM,
                            dim_text,
                            FontId::monospace(12.0),
                            Color32::from_rgb(150, 230, 255),
                        );
                    }
                }
                _ => {}
            }
        }

        // Optional velocity vector field overlay
        if self.show_vel_vectors {
            draw_velocity_vectors(&painter, rect, &self.cam, vp_w, vp_h, &self.world);
        }

        // Lagrangian Witness Gauge markers & oscilloscope
        self.gauges
            .draw_markers(&painter, rect, &self.cam, vp_w, vp_h, &self.world);
        self.gauges.draw_oscilloscope(&painter, rect);

        // Ballistic Caliper & LOS RHAe Armor Analyzer overlay
        if let Some((ca, cb)) = self.caliper_line {
            let rep = analyze_caliper_ray(&self.world, ca, cb);
            draw_caliper_overlay(&painter, rect, &self.cam, vp_w, vp_h, ca, cb, &rep);
        }

        // Quantitative colorbar for scientific scalar visualization modes
        draw_quantitative_colorbar(&painter, rect, self.vis_mode);

        // Scale bar overlay
        draw_scale_bar(&painter, rect, self.cam.zoom);

        // Staging banner or Interactive Empty Space Welcome Card
        if self.world.len() == 0
            && self.canvas_drag.is_none()
            && !self.show_scenario_browser
            && !self.show_help_modal
        {
            egui::Area::new(egui::Id::new("empty_space_welcome_card"))
                .order(egui::Order::Middle)
                .fixed_pos(rect.center())
                .pivot(Align2::CENTER_CENTER)
                .show(ctx, |ui| {
                    Frame::new()
                        .fill(bg_glass())
                        .stroke(Stroke::new(1.0_f32, BORDER_GLASS))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(24, 20))
                        .show(ui, |ui| {
                            ui.set_max_width(470.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    egui::RichText::new("RUSTED SPACE SIMULATION")
                                        .strong()
                                        .size(18.0)
                                        .color(ACCENT_CYAN),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new(
                                        "Borderless Vulkan 1.2 Continuum Impact, Detonation & Planetary Hydrocode",
                                    )
                                    .size(12.0)
                                    .color(TEXT_SECONDARY),
                                );
                                ui.add_space(12.0);
                                ui.horizontal(|ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                egui::RichText::new(format!(
                                                    "📂 Browse {} Scenarios",
                                                    ScenarioPreset::ALL.len() - 1
                                                ))
                                                .strong()
                                                .color(Color32::from_rgb(10, 22, 30)),
                                            )
                                            .fill(ACCENT_CYAN)
                                            .corner_radius(CornerRadius::same(7)),
                                        )
                                        .clicked()
                                    {
                                        self.show_scenario_browser = true;
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new("🎯 Targets CAD")
                                                .corner_radius(CornerRadius::same(7)),
                                        )
                                        .clicked()
                                    {
                                        self.tab = WorkspaceTab::Targets;
                                        self.target_submode = BuilderSubMode::BlueprintCad;
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new("🚀 Warhead CAD")
                                                .corner_radius(CornerRadius::same(7)),
                                        )
                                        .clicked()
                                    {
                                        self.tab = WorkspaceTab::Projectiles;
                                        self.proj_submode = BuilderSubMode::BlueprintCad;
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new("✏ Paint (B)")
                                                .corner_radius(CornerRadius::same(7)),
                                        )
                                        .clicked()
                                    {
                                        self.active_tool = ActiveTool::BrushMatter;
                                    }
                                });
                                ui.add_space(10.0);
                                ui.label(
                                    egui::RichText::new(
                                        "Right-Drag: Sling projectile  ·  Scroll: Zoom  ·  Middle-Drag: Pan  ·  F1: Help",
                                    )
                                    .size(10.5)
                                    .color(TEXT_MUTED),
                                );
                            });
                        });
                });
        } else if self.phase == SimPhase::Staging {
            let banner = "SCENE STAGING (t = 0.0 µs)  ·  Drag bodies or arrow tips  ·  Space to Launch";
            let banner_y = if self.active_tool == ActiveTool::Interact {
                56.0
            } else {
                86.0
            };
            let b_rect = Rect::from_center_size(
                Pos2::new(rect.center().x, rect.min.y + banner_y),
                EguiVec2::new(560.0, 24.0),
            );
            draw_glass_panel(&painter, b_rect, BORDER_GLASS, 12);
            painter.text(
                b_rect.center(),
                Align2::CENTER_CENTER,
                banner,
                FontId::monospace(10.8),
                ACCENT_EMERALD,
            );
        }

        // Hover / Pinned Continuum Particle Probe
        let hover_world = response.hover_pos().map(|hover_pos| {
            let local = Vec2::new(hover_pos.x - rect.min.x, hover_pos.y - rect.min.y);
            self.cam.screen_to_world(local, vp_w, vp_h)
        });
        if hover_world.is_some() || self.pinned_probe_idx.is_some() {
            draw_particle_probe(
                &painter,
                rect,
                &self.cam,
                vp_w,
                vp_h,
                &self.world,
                hover_world,
                self.pinned_probe_idx,
            );
        }

        // Live Telemetry Charts
        if self.show_hud_graphs && self.world.history.len() >= 2 {
            draw_telemetry_hud(&painter, rect, &self.world.history, self.world.detonated_count);
        }

        // Interactive live-tool canvas gizmos (laser beam, gravity vortex rings, brush/erase/blast radius)
        if let Some((a, b)) = self.last_laser_beam {
            let sa = self.cam.world_to_screen(a, vp_w, vp_h);
            let sb = self.cam.world_to_screen(b, vp_w, vp_h);
            let p0 = Pos2::new(rect.min.x + sa.x, rect.min.y + sa.y);
            let p1 = Pos2::new(rect.min.x + sb.x, rect.min.y + sb.y);
            let core_w = (0.35 * self.tool_radius * self.cam.zoom).clamp(1.6, 12.0);
            painter.line_segment(
                [p0, p1],
                Stroke::new(core_w * 2.4, Color32::from_rgba_unmultiplied(255, 75, 28, 90)),
            );
            painter.line_segment(
                [p0, p1],
                Stroke::new(core_w * 1.15, Color32::from_rgba_unmultiplied(255, 195, 80, 195)),
            );
            painter.line_segment([p0, p1], Stroke::new((core_w * 0.45).max(1.2), Color32::WHITE));
            painter.circle_filled(p1, core_w * 1.6, Color32::from_rgba_unmultiplied(255, 160, 60, 160));
            painter.circle_filled(p1, (core_w * 0.7).max(2.0), Color32::WHITE);
        }
        if let Some((gc, repel)) = self.last_gravity_well {
            let gs = self.cam.world_to_screen(gc, vp_w, vp_h);
            let gp = Pos2::new(rect.min.x + gs.x, rect.min.y + gs.y);
            let col = if repel {
                Color32::from_rgba_unmultiplied(120, 235, 255, 185)
            } else {
                Color32::from_rgba_unmultiplied(200, 120, 255, 185)
            };
            for ring in [18.0, 34.0, 52.0] {
                painter.circle_stroke(gp, ring, Stroke::new(1.5_f32, col));
            }
            painter.circle_filled(gp, 4.5, Color32::WHITE);
        }
        if self.active_tool != ActiveTool::Interact && !self.caliper_mode {
            if let Some(hp) = response.hover_pos() {
                let (rad_w, ring_col) = match self.active_tool {
                    ActiveTool::BrushMatter => (
                        self.tool_radius,
                        Color32::from_rgba_unmultiplied(110, 235, 165, 200),
                    ),
                    ActiveTool::EraseMatter => (
                        self.tool_radius,
                        Color32::from_rgba_unmultiplied(255, 110, 110, 210),
                    ),
                    ActiveTool::ThermalLaser => (
                        0.45 * self.tool_radius,
                        Color32::from_rgba_unmultiplied(255, 170, 65, 210),
                    ),
                    ActiveTool::GravityVortex => (
                        3.5,
                        Color32::from_rgba_unmultiplied(185, 130, 255, 200),
                    ),
                    ActiveTool::ShockBlast => (
                        self.blast_radius,
                        Color32::from_rgba_unmultiplied(255, 95, 45, 215),
                    ),
                    ActiveTool::Interact => (1.0, Color32::TRANSPARENT),
                };
                painter.circle_stroke(hp, (rad_w * self.cam.zoom).max(4.0), Stroke::new(1.5_f32, ring_col));
            }
        }
        if self.auto_slowmo && self.slowmo_timer > 0.0 && !self.paused {
            let pill_y = if self.active_tool == ActiveTool::Interact {
                58.0
            } else {
                90.0
            };
            let pill = Rect::from_center_size(
                Pos2::new(rect.center().x, rect.min.y + pill_y),
                EguiVec2::new(190.0, 24.0),
            );
            draw_glass_panel(&painter, pill, ACCENT_CYAN, 12);
            painter.text(
                pill.center(),
                Align2::CENTER_CENTER,
                "⏱ BULLET-TIME · 0.22×",
                FontId::monospace(10.8),
                ACCENT_CYAN,
            );
        }

        // Transient status toast notification (PNG/CSV/GIF/Scene/Gauge actions)
        if let Some((msg, ts)) = &self.status_toast {
            let age = ts.elapsed().as_secs_f32();
            if age < 4.0 {
                let alpha = ((4.0 - age) / 0.8).clamp(0.0, 1.0);
                let toast_r = Rect::from_center_size(
                    Pos2::new(rect.center().x, rect.max.y - 26.0),
                    EguiVec2::new(500.0, 28.0),
                );
                let mut a_border = ACCENT_EMERALD;
                a_border = Color32::from_rgba_unmultiplied(
                    a_border.r(),
                    a_border.g(),
                    a_border.b(),
                    (200.0 * alpha) as u8,
                );
                painter.rect_filled(
                    toast_r,
                    CornerRadius::same(14),
                    Color32::from_rgba_unmultiplied(12, 22, 32, (232.0 * alpha) as u8),
                );
                painter.rect_stroke(
                    toast_r,
                    CornerRadius::same(14),
                    Stroke::new(1.0_f32, a_border),
                    StrokeKind::Outside,
                );
                painter.text(
                    toast_r.center(),
                    Align2::CENTER_CENTER,
                    format!("✔ {msg}"),
                    FontId::monospace(11.0),
                    Color32::from_rgba_unmultiplied(165, 245, 205, (255.0 * alpha) as u8),
                );
            } else {
                self.status_toast = None;
            }
        }

        // Floating top-center viewport quick-tool & view pill dock
        self.draw_viewport_pill_dock(ctx, rect);
    }

    fn draw_viewport_3d(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let avail = ui.available_size();
        let (rect, response) = ui.allocate_exact_size(avail, Sense::click_and_drag());
        let vp_w = rect.width().max(64.0);
        let vp_h = rect.height().max(64.0);

        // 3D Dolly zoom via scroll wheel / touchpad pinch
        if response.hovered() {
            let (scroll, pinch) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let zoom_factor = (-scroll * 0.0022).exp() / pinch.max(0.25);
            if (zoom_factor - 1.0).abs() > 1e-4 {
                self.cam3d.distance = (self.cam3d.distance * zoom_factor).clamp(10.0, 680.0);
            }
        }

        let pointer_local = response
            .interact_pointer_pos()
            .or_else(|| response.hover_pos())
            .map(|p| Vec2::new(p.x - rect.min.x, p.y - rect.min.y));

        let plane_z = if self.cutaway_3d { self.cutaway_z } else { 0.0 };
        self.hover_world_pos_3d = pointer_local
            .map(|lp| self.cam3d.screen_to_plane_z(lp, vp_w, vp_h, plane_z));

        let middle_pressed =
            response.hovered() && ctx.input(|i| i.pointer.button_pressed(PointerButton::Middle));
        let middle_released = ctx.input(|i| i.pointer.button_released(PointerButton::Middle));
        if middle_pressed {
            self.canvas_drag = Some(CanvasDrag::Pan3D);
        } else if middle_released && matches!(self.canvas_drag, Some(CanvasDrag::Pan3D)) {
            self.canvas_drag = None;
        }

        let delta = ctx.input(|i| i.pointer.delta());
        match self.canvas_drag {
            Some(CanvasDrag::Orbit3D) => {
                self.cam3d.yaw -= delta.x * 0.0085;
                self.cam3d.pitch = (self.cam3d.pitch + delta.y * 0.0075).clamp(-1.48, 1.48);
            }
            Some(CanvasDrag::Pan3D) => {
                let (_, right, up, _) = self.cam3d.basis();
                let scale = self.cam3d.distance / self.cam3d.focal_px(vp_h).max(1.0);
                self.cam3d.target -= right * (delta.x * scale);
                self.cam3d.target += up * (delta.y * scale);
            }
            _ => {}
        }

        if let Some(local_p) = pointer_local {
            let world_p = self.cam3d.screen_to_plane_z(local_p, vp_w, vp_h, plane_z);
            let (ray_o, ray_d) = self.cam3d.ray_from_screen(local_p, vp_w, vp_h);
            let left_pressed = response.hovered()
                && ctx.input(|i| i.pointer.button_pressed(PointerButton::Primary));
            let right_pressed = response.hovered()
                && ctx.input(|i| i.pointer.button_pressed(PointerButton::Secondary));
            let left_released = ctx.input(|i| i.pointer.button_released(PointerButton::Primary));
            let right_released = ctx.input(|i| i.pointer.button_released(PointerButton::Secondary));
            let shift_held = ctx.input(|i| i.modifiers.shift);

            if right_pressed {
                self.canvas_drag = Some(CanvasDrag::CreateProjectile3D { start: world_p });
            } else if left_pressed && self.active_tool != ActiveTool::Interact {
                if self.phase == SimPhase::Staging {
                    self.phase = SimPhase::Running;
                    self.paused = matches!(
                        self.active_tool,
                        ActiveTool::BrushMatter | ActiveTool::EraseMatter
                    );
                    self.prev_detonated_count = self.world3d.detonated_count;
                }
                match self.active_tool {
                    ActiveTool::BrushMatter => {
                        let bid = self.world3d.alloc_body_id();
                        self.canvas_drag = Some(CanvasDrag::UseToolBrush { body_id: bid });
                        self.apply_live_tool_continuous_3d(world_p, ray_o, ray_d);
                    }
                    ActiveTool::EraseMatter => {
                        self.canvas_drag = Some(CanvasDrag::UseToolErase);
                        self.apply_live_tool_continuous_3d(world_p, ray_o, ray_d);
                    }
                    ActiveTool::ThermalLaser => {
                        self.canvas_drag = Some(CanvasDrag::UseToolLaser);
                        self.apply_live_tool_continuous_3d(world_p, ray_o, ray_d);
                    }
                    ActiveTool::GravityVortex => {
                        self.canvas_drag = Some(CanvasDrag::UseToolGravity { repel: shift_held });
                        self.apply_live_tool_continuous_3d(world_p, ray_o, ray_d);
                    }
                    ActiveTool::ShockBlast => {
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
            } else if left_pressed {
                if shift_held {
                    self.canvas_drag = Some(CanvasDrag::Pan3D);
                } else {
                    self.canvas_drag = Some(CanvasDrag::Orbit3D);
                }
            }

            match self.canvas_drag {
                Some(CanvasDrag::Orbit3D) | Some(CanvasDrag::Pan3D) if left_released => {
                    self.canvas_drag = None;
                }
                Some(CanvasDrag::CreateProjectile3D { start })
                    if left_released || right_released =>
                {
                    let pull = world_p - start;
                    let mut spec = self.proj_template.clone();
                    spec.pos = Vec2::new(start.x, start.y);
                    let pull2 = Vec2::new(pull.x, pull.y);
                    if pull2.length() > 0.6 {
                        let v_cm_us =
                            (pull2 * 0.024 * self.live_fire_speed_mult).clamp_length_max(10.0);
                        spec.set_vel_cm_per_us(v_cm_us);
                    }
                    if self.phase == SimPhase::Staging {
                        let snap = self.snapshot();
                        let idx = self.scene.projectiles.len();
                        self.scene.projectiles.push(spec);
                        self.selection = Some(SceneSelection::Projectile(idx));
                        self.push_undo(snap);
                        self.rebuild_staging_world();
                    } else {
                        self.timeline3d.commit_branch(&mut self.world3d);
                        spawn_projectile_3d(&mut self.world3d, &spec, start.z);
                    }
                    self.canvas_drag = None;
                }
                Some(CanvasDrag::UseToolBrush { .. })
                | Some(CanvasDrag::UseToolErase)
                | Some(CanvasDrag::UseToolLaser)
                | Some(CanvasDrag::UseToolGravity { .. }) => {
                    if let Some(CanvasDrag::UseToolGravity { .. }) = self.canvas_drag {
                        self.canvas_drag = Some(CanvasDrag::UseToolGravity { repel: shift_held });
                    }
                    if left_released {
                        self.canvas_drag = None;
                        self.last_gravity_well_3d = None;
                    } else if ctx.input(|i| i.pointer.button_down(PointerButton::Primary)) {
                        self.apply_live_tool_continuous_3d(world_p, ray_o, ray_d);
                    }
                }
                _ => {}
            }
        }

        let rw = (vp_w.round() as usize).clamp(64, 4096);
        let rh = (vp_h.round() as usize).clamp(64, 2560);
        let render_key = ViewportRenderKey3D {
            world_id: self.world3d.world_id,
            state_epoch: self.world3d.state_epoch,
            world_len: self.world3d.len(),
            width: rw,
            height: rh,
            tx_bits: self.cam3d.target.x.to_bits(),
            ty_bits: self.cam3d.target.y.to_bits(),
            tz_bits: self.cam3d.target.z.to_bits(),
            yaw_bits: self.cam3d.yaw.to_bits(),
            pitch_bits: self.cam3d.pitch.to_bits(),
            dist_bits: self.cam3d.distance.to_bits(),
            vis_mode: self.vis_mode,
            show_starfield: self.show_starfield,
            show_grid: self.show_grid_3d,
            cutaway_enabled: self.cutaway_3d,
            cutaway_z_bits: self.cutaway_z.to_bits(),
        };

        if self.texture.is_none() || self.last_render_key_3d != Some(render_key) {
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
                && self.world3d.step_count >= self.last_gif_capture_step + 4
            {
                self.gif_frames
                    .push(quantize_rgba_downsampled(&self.canvas3d.pixels, rw, rh, 520));
                self.last_gif_capture_step = self.world3d.step_count;
                if self.gif_frames.len() >= 120 {
                    self.toggle_or_save_gif_now();
                }
            }

            let color_image = ColorImage {
                size: [rw, rh],
                pixels: self.canvas3d.pixels.clone(),
            };
            match &mut self.texture {
                Some(tex) => tex.set(color_image, TextureOptions::NEAREST),
                None => {
                    self.texture = Some(ctx.load_texture(
                        "continuum_viewport",
                        color_image,
                        TextureOptions::NEAREST,
                    ));
                }
            }
            self.last_render_key_3d = Some(render_key);
        }
        if let Some(tex) = &self.texture {
            ui.painter().image(
                tex.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        let painter = ui.painter_at(rect);

        // 3D Staging velocity vectors & labels
        if self.phase == SimPhase::Staging {
            for p in &self.scene.projectiles {
                let p0 = Vec3::new(p.pos.x, p.pos.y, 0.0);
                let v2 = p.vel_cm_per_us();
                let dir = if v2.length_squared() > 1e-8 {
                    v2.normalize()
                } else {
                    Vec2::X
                };
                let len = (6.0 + p.speed_kms.powf(0.65) * 2.4).clamp(6.0, 42.0);
                let p1 = p0 + Vec3::new(dir.x * len, dir.y * len, 0.0);
                if let (Some(s0), Some(s1)) = (
                    self.cam3d.project(p0, vp_w, vp_h),
                    self.cam3d.project(p1, vp_w, vp_h),
                ) {
                    let a = Pos2::new(rect.min.x + s0.0, rect.min.y + s0.1);
                    let b = Pos2::new(rect.min.x + s1.0, rect.min.y + s1.1);
                    painter.line_segment([a, b], Stroke::new(2.2_f32, ACCENT_AMBER));
                    painter.circle_filled(b, 4.0, ACCENT_AMBER);
                    painter.text(
                        Pos2::new(b.x + 8.0, b.y - 6.0),
                        Align2::LEFT_BOTTOM,
                        format!("{:.2} km/s", p.speed_kms),
                        FontId::monospace(10.5),
                        ACCENT_AMBER,
                    );
                }
            }
        }

        // Right-drag 3D sling preview
        if let (Some(CanvasDrag::CreateProjectile3D { start }), Some(hover_screen)) =
            (self.canvas_drag, response.hover_pos())
        {
            let lp = Vec2::new(hover_screen.x - rect.min.x, hover_screen.y - rect.min.y);
            let end_w = self.cam3d.screen_to_plane_z(lp, vp_w, vp_h, start.z);
            if let (Some(s0), Some(s1)) = (
                self.cam3d.project(start, vp_w, vp_h),
                self.cam3d.project(end_w, vp_w, vp_h),
            ) {
                let a = Pos2::new(rect.min.x + s0.0, rect.min.y + s0.1);
                let b = Pos2::new(rect.min.x + s1.0, rect.min.y + s1.1);
                let pull2 = Vec2::new(end_w.x - start.x, end_w.y - start.y);
                let speed_kms = if pull2.length() > 0.6 {
                    (pull2 * 0.024 * self.live_fire_speed_mult)
                        .clamp_length_max(10.0)
                        .length()
                        * 10.0
                } else {
                    self.proj_template.speed_kms
                };
                painter.line_segment([a, b], Stroke::new(2.2_f32, ACCENT_AMBER));
                painter.circle_stroke(a, 10.0, Stroke::new(1.5_f32, ACCENT_CYAN));
                painter.text(
                    Pos2::new(b.x + 10.0, b.y - 10.0),
                    Align2::LEFT_BOTTOM,
                    format!(
                        "3D Launch: {:.2} km/s\n{} [{}]",
                        speed_kms,
                        self.proj_template.shape.name(),
                        self.proj_template.mat.props().short_name
                    ),
                    FontId::monospace(11.5),
                    Color32::from_rgb(255, 225, 120),
                );
            }
        }

        // 3D Live laser / gravity gizmos
        if let Some((a3, b3)) = self.last_laser_beam_3d {
            if let (Some(sa), Some(sb)) = (
                self.cam3d.project(a3, vp_w, vp_h),
                self.cam3d.project(b3, vp_w, vp_h),
            ) {
                let p0 = Pos2::new(rect.min.x + sa.0, rect.min.y + sa.1);
                let p1 = Pos2::new(rect.min.x + sb.0, rect.min.y + sb.1);
                painter.line_segment(
                    [p0, p1],
                    Stroke::new(6.0_f32, Color32::from_rgba_unmultiplied(255, 75, 28, 95)),
                );
                painter.line_segment(
                    [p0, p1],
                    Stroke::new(2.5_f32, Color32::from_rgba_unmultiplied(255, 210, 95, 210)),
                );
                painter.circle_filled(p1, 5.5, Color32::WHITE);
            }
        }
        if let Some((gc, repel)) = self.last_gravity_well_3d {
            if let Some(gs) = self.cam3d.project(gc, vp_w, vp_h) {
                let gp = Pos2::new(rect.min.x + gs.0, rect.min.y + gs.1);
                let col = if repel {
                    Color32::from_rgba_unmultiplied(120, 235, 255, 185)
                } else {
                    Color32::from_rgba_unmultiplied(200, 120, 255, 185)
                };
                for ring in [16.0, 30.0, 46.0] {
                    painter.circle_stroke(gp, ring, Stroke::new(1.5_f32, col));
                }
            }
        }

        // Colorbar + 3D orientation triad
        draw_quantitative_colorbar(&painter, rect, self.vis_mode);
        draw_axis_triad_3d(&painter, rect, &self.cam3d);

        // Empty-space welcome card or 3D staging banner
        if self.world3d.len() == 0
            && self.canvas_drag.is_none()
            && !self.show_scenario_browser
            && !self.show_help_modal
        {
            egui::Area::new(egui::Id::new("empty_space_welcome_card_3d"))
                .order(egui::Order::Middle)
                .fixed_pos(rect.center())
                .pivot(Align2::CENTER_CENTER)
                .show(ctx, |ui| {
                    Frame::new()
                        .fill(bg_glass())
                        .stroke(Stroke::new(1.0_f32, BORDER_GLASS))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(24, 20))
                        .show(ui, |ui| {
                            ui.set_max_width(470.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    egui::RichText::new("RUSTED SPACE SIMULATION · 3D MODE")
                                        .strong()
                                        .size(18.0)
                                        .color(ACCENT_VIOLET),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new(
                                        "True 3D Volumetric Vulkan 1.2 Continuum Shock, Detonation & Planetary Hydrocode",
                                    )
                                    .size(12.0)
                                    .color(TEXT_SECONDARY),
                                );
                                ui.add_space(12.0);
                                ui.horizontal(|ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                egui::RichText::new(format!(
                                                    "📂 Browse {} Scenarios",
                                                    ScenarioPreset::ALL.len() - 1
                                                ))
                                                .strong()
                                                .color(Color32::from_rgb(10, 22, 30)),
                                            )
                                            .fill(ACCENT_CYAN)
                                            .corner_radius(CornerRadius::same(7)),
                                        )
                                        .clicked()
                                    {
                                        self.show_scenario_browser = true;
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new("✏ 3D Brush (B)")
                                                .corner_radius(CornerRadius::same(7)),
                                        )
                                        .clicked()
                                    {
                                        self.active_tool = ActiveTool::BrushMatter;
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new("Switch to 2D (F3)")
                                                .corner_radius(CornerRadius::same(7)),
                                        )
                                        .clicked()
                                    {
                                        self.set_sim_dimension(SimDimension::Mode2D);
                                    }
                                });
                                ui.add_space(10.0);
                                ui.label(
                                    egui::RichText::new(
                                        "Left-Drag: Orbit 3D  ·  Shift/Mid-Drag: Pan  ·  Scroll: Zoom  ·  Right-Drag: Fire 3D",
                                    )
                                    .size(10.5)
                                    .color(TEXT_MUTED),
                                );
                            });
                        });
                });
        } else if self.phase == SimPhase::Staging {
            let banner = "3D VOLUMETRIC STAGING  ·  Left-Drag: Orbit  ·  Right-Drag: Sling  ·  Space to Launch";
            let banner_y = if self.active_tool == ActiveTool::Interact {
                82.0
            } else {
                112.0
            };
            let b_rect = Rect::from_center_size(
                Pos2::new(rect.center().x, rect.min.y + banner_y),
                EguiVec2::new(560.0, 24.0),
            );
            draw_glass_panel(&painter, b_rect, BORDER_GLASS, 12);
            painter.text(
                b_rect.center(),
                Align2::CENTER_CENTER,
                banner,
                FontId::monospace(10.6),
                ACCENT_VIOLET,
            );
        }

        // Hover / Pinned 3D Particle Inspector
        let hover_idx = response.hover_pos().and_then(|hp| {
            let local = Vec2::new(hp.x - rect.min.x, hp.y - rect.min.y);
            pick_particle_3d(
                &self.world3d,
                &self.cam3d,
                local,
                vp_w,
                vp_h,
                self.cutaway_3d,
                self.cutaway_z,
            )
        });
        if hover_idx.is_some() || self.pinned_probe_3d_idx.is_some() {
            draw_particle_probe_3d(
                &painter,
                rect,
                &self.cam3d,
                vp_w,
                vp_h,
                &self.world3d,
                hover_idx,
                self.pinned_probe_3d_idx,
            );
        }

        // Live 3D Telemetry Chart
        if self.show_hud_graphs && self.world3d.history.len() >= 2 {
            draw_telemetry_hud(
                &painter,
                rect,
                &self.world3d.history,
                self.world3d.detonated_count,
            );
        }

        // Transient status toast
        if let Some((msg, ts)) = &self.status_toast {
            let age = ts.elapsed().as_secs_f32();
            if age < 4.0 {
                let alpha = ((4.0 - age) / 0.8).clamp(0.0, 1.0);
                let toast_r = Rect::from_center_size(
                    Pos2::new(rect.center().x, rect.max.y - 26.0),
                    EguiVec2::new(520.0, 28.0),
                );
                let a_border = Color32::from_rgba_unmultiplied(
                    ACCENT_EMERALD.r(),
                    ACCENT_EMERALD.g(),
                    ACCENT_EMERALD.b(),
                    (200.0 * alpha) as u8,
                );
                painter.rect_filled(
                    toast_r,
                    CornerRadius::same(14),
                    Color32::from_rgba_unmultiplied(12, 22, 32, (232.0 * alpha) as u8),
                );
                painter.rect_stroke(
                    toast_r,
                    CornerRadius::same(14),
                    Stroke::new(1.0_f32, a_border),
                    StrokeKind::Outside,
                );
                painter.text(
                    toast_r.center(),
                    Align2::CENTER_CENTER,
                    format!("✔ {msg}"),
                    FontId::monospace(11.0),
                    Color32::from_rgba_unmultiplied(165, 245, 205, (255.0 * alpha) as u8),
                );
            } else {
                self.status_toast = None;
            }
        }

        self.draw_viewport_pill_dock(ctx, rect);
    }

    fn draw_viewport_baked(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let Some((anim_is_3d, anim_len, anim_dx, anim_vis, anim_name, anim_fps)) =
            self.baked_anim.as_ref().map(|a| {
                (
                    a.is_3d,
                    a.frames.len(),
                    a.dx,
                    a.vis_mode,
                    a.name.clone(),
                    a.fps,
                )
            })
        else {
            self.exit_baked_playback();
            return;
        };
        if anim_len == 0 {
            self.exit_baked_playback();
            return;
        }

        let avail = ui.available_size();
        let (rect, response) = ui.allocate_exact_size(avail, Sense::click_and_drag());
        let vp_w = rect.width().max(64.0);
        let vp_h = rect.height().max(64.0);

        // Zero-lag movable camera input (2D pan/zoom or 3D orbit/pan/dolly — zero physics!)
        if anim_is_3d {
            if response.hovered() {
                let (scroll, pinch) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
                let zoom_factor = (-scroll * 0.0022).exp() / pinch.max(0.25);
                if (zoom_factor - 1.0).abs() > 1e-4 {
                    self.cam3d.distance = (self.cam3d.distance * zoom_factor).clamp(10.0, 680.0);
                }
            }
            let left_pressed =
                response.hovered() && ctx.input(|i| i.pointer.button_pressed(PointerButton::Primary));
            let middle_pressed =
                response.hovered() && ctx.input(|i| i.pointer.button_pressed(PointerButton::Middle));
            let right_pressed = response.hovered()
                && ctx.input(|i| i.pointer.button_pressed(PointerButton::Secondary));
            let any_released = ctx.input(|i| {
                i.pointer.button_released(PointerButton::Primary)
                    || i.pointer.button_released(PointerButton::Middle)
                    || i.pointer.button_released(PointerButton::Secondary)
            });
            let shift_held = ctx.input(|i| i.modifiers.shift);

            if middle_pressed || right_pressed || (left_pressed && shift_held) {
                self.canvas_drag = Some(CanvasDrag::Pan3D);
            } else if left_pressed {
                self.canvas_drag = Some(CanvasDrag::Orbit3D);
            }
            let delta = ctx.input(|i| i.pointer.delta());
            match self.canvas_drag {
                Some(CanvasDrag::Orbit3D) => {
                    self.cam3d.yaw -= delta.x * 0.0085;
                    self.cam3d.pitch = (self.cam3d.pitch + delta.y * 0.0075).clamp(-1.48, 1.48);
                }
                Some(CanvasDrag::Pan3D) => {
                    let (_, right, up, _) = self.cam3d.basis();
                    let scale = self.cam3d.distance / self.cam3d.focal_px(vp_h).max(1.0);
                    self.cam3d.target -= right * (delta.x * scale);
                    self.cam3d.target += up * (delta.y * scale);
                }
                _ => {}
            }
            if any_released {
                self.canvas_drag = None;
            }
        } else {
            if response.hovered() {
                let (scroll, pinch) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
                let zoom_factor = (scroll * 0.0022).exp() * pinch;
                if (zoom_factor - 1.0).abs() > 1e-4 {
                    if let Some(hover_pos) = response.hover_pos() {
                        let local = Vec2::new(hover_pos.x - rect.min.x, hover_pos.y - rect.min.y);
                        let before = self.cam.screen_to_world(local, vp_w, vp_h);
                        self.cam.zoom = (self.cam.zoom * zoom_factor).clamp(0.20, 180.0);
                        let after = self.cam.screen_to_world(local, vp_w, vp_h);
                        self.cam.center += before - after;
                    } else {
                        self.cam.zoom = (self.cam.zoom * zoom_factor).clamp(0.20, 180.0);
                    }
                }
            }
            let any_pressed = response.hovered()
                && ctx.input(|i| {
                    i.pointer.button_pressed(PointerButton::Primary)
                        || i.pointer.button_pressed(PointerButton::Middle)
                        || i.pointer.button_pressed(PointerButton::Secondary)
                });
            let any_released = ctx.input(|i| {
                i.pointer.button_released(PointerButton::Primary)
                    || i.pointer.button_released(PointerButton::Middle)
                    || i.pointer.button_released(PointerButton::Secondary)
            });
            if any_pressed {
                self.canvas_drag = Some(CanvasDrag::PanCamera);
            }
            if matches!(self.canvas_drag, Some(CanvasDrag::PanCamera)) {
                let delta = ctx.input(|i| i.pointer.delta());
                self.cam.center.x -= delta.x / self.cam.zoom;
                self.cam.center.y += delta.y / self.cam.zoom;
            }
            if any_released {
                self.canvas_drag = None;
            }
        }

        let frame_idx = (self.baked_frame_f.floor() as usize).min(anim_len - 1);
        let rw = (vp_w.round() as usize).clamp(64, 4096);
        let rh = (vp_h.round() as usize).clamp(64, 2560);
        let cam_bits = if anim_is_3d {
            [
                self.cam3d.target.x.to_bits(),
                self.cam3d.target.y.to_bits(),
                self.cam3d.target.z.to_bits(),
                self.cam3d.yaw.to_bits(),
                self.cam3d.pitch.to_bits(),
                self.cam3d.distance.to_bits(),
            ]
        } else {
            [
                self.cam.center.x.to_bits(),
                self.cam.center.y.to_bits(),
                self.cam.zoom.to_bits(),
                0,
                0,
                0,
            ]
        };
        let render_key = ViewportRenderKeyBaked {
            anim_id: self.baked_anim_id,
            frame_idx,
            is_3d: anim_is_3d,
            width: rw,
            height: rh,
            cam_bits,
            show_starfield: self.show_starfield,
            show_grid: self.show_grid_3d,
            cutaway_enabled: self.cutaway_3d,
            cutaway_z_bits: self.cutaway_z.to_bits(),
        };

        if self.texture.is_none() || self.last_render_key_baked != Some(render_key) {
            let t_ren = Instant::now();
            if let Some(anim) = &self.baked_anim {
                let frame = &anim.frames[frame_idx];
                if anim_is_3d {
                    self.baked_canvas.render_3d(
                        frame,
                        anim_dx,
                        &self.cam3d,
                        rw,
                        rh,
                        Render3DOpts {
                            vis_mode: anim_vis,
                            show_starfield: self.show_starfield,
                            show_grid: self.show_grid_3d,
                            cutaway_enabled: self.cutaway_3d,
                            cutaway_z: self.cutaway_z,
                        },
                    );
                } else {
                    self.baked_canvas.render_2d(
                        frame,
                        anim_dx,
                        &self.cam,
                        rw,
                        rh,
                        self.show_starfield,
                    );
                }
            }
            self.render_ms =
                0.85 * self.render_ms + 0.15 * (t_ren.elapsed().as_secs_f32() * 1000.0);

            let color_image = ColorImage {
                size: [rw, rh],
                pixels: self.baked_canvas.pixels.clone(),
            };
            match &mut self.texture {
                Some(tex) => tex.set(color_image, TextureOptions::NEAREST),
                None => {
                    self.texture = Some(ctx.load_texture(
                        "continuum_viewport",
                        color_image,
                        TextureOptions::NEAREST,
                    ));
                }
            }
            self.last_render_key_baked = Some(render_key);
        }

        if let Some(tex) = &self.texture {
            ui.painter().image(
                tex.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        let painter = ui.painter_at(rect);
        draw_quantitative_colorbar(&painter, rect, anim_vis);
        if anim_is_3d {
            draw_axis_triad_3d(&painter, rect, &self.cam3d);
        }

        // Baked mode watermark banner (bottom-left above status bar)
        let banner = format!(
            "PRE-RENDERED {} · '{}' ({}f @ {} FPS) · ZERO PHYSICS",
            if anim_is_3d { "3D" } else { "2D" },
            anim_name,
            anim_len,
            anim_fps
        );
        let b_rect = Rect::from_min_size(
            Pos2::new(rect.min.x + 12.0, rect.max.y - 34.0),
            EguiVec2::new((banner.len() as f32 * 6.8 + 20.0).min(rect.width() - 24.0), 22.0),
        );
        draw_glass_panel(&painter, b_rect, ACCENT_VIOLET, 10);
        painter.text(
            b_rect.center(),
            Align2::CENTER_CENTER,
            banner,
            FontId::monospace(10.2),
            ACCENT_VIOLET,
        );

        // Transient status toast
        if let Some((msg, ts)) = &self.status_toast {
            let age = ts.elapsed().as_secs_f32();
            if age < 4.0 {
                let alpha = ((4.0 - age) / 0.8).clamp(0.0, 1.0);
                let toast_r = Rect::from_center_size(
                    Pos2::new(rect.center().x, rect.max.y - 54.0),
                    EguiVec2::new(540.0, 28.0),
                );
                let a_border = Color32::from_rgba_unmultiplied(
                    ACCENT_EMERALD.r(),
                    ACCENT_EMERALD.g(),
                    ACCENT_EMERALD.b(),
                    (200.0 * alpha) as u8,
                );
                painter.rect_filled(
                    toast_r,
                    CornerRadius::same(14),
                    Color32::from_rgba_unmultiplied(12, 22, 32, (232.0 * alpha) as u8),
                );
                painter.rect_stroke(
                    toast_r,
                    CornerRadius::same(14),
                    Stroke::new(1.0_f32, a_border),
                    StrokeKind::Outside,
                );
                painter.text(
                    toast_r.center(),
                    Align2::CENTER_CENTER,
                    format!("✔ {msg}"),
                    FontId::monospace(11.0),
                    Color32::from_rgba_unmultiplied(165, 245, 205, (255.0 * alpha) as u8),
                );
            } else {
                self.status_toast = None;
            }
        }

        // Floating top-center baked-player dock
        if !self.show_scenario_browser && !self.show_help_modal {
            let mut want_mp4 = false;
            let mut want_rplay = false;
            let mut want_html = false;
            let mut want_png = false;
            let mut want_fit = false;
            let mut want_exit = false;
            egui::Area::new(egui::Id::new("baked_viewport_pill_dock"))
                .order(egui::Order::Middle)
                .fixed_pos(Pos2::new(rect.center().x, rect.min.y + 8.0))
                .pivot(Align2::CENTER_TOP)
                .show(ctx, |ui| {
                    Frame::new()
                        .fill(bg_glass())
                        .stroke(Stroke::new(1.0_f32, ACCENT_VIOLET))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    let (ptxt, pbg, pfg) = if self.baked_playing {
                                        ("⏸ Pause", ACCENT_AMBER, Color32::from_rgb(22, 16, 8))
                                    } else {
                                        ("▶ Play", ACCENT_EMERALD, Color32::from_rgb(10, 22, 16))
                                    };
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                egui::RichText::new(ptxt)
                                                    .strong()
                                                    .size(11.0)
                                                    .color(pfg),
                                            )
                                            .fill(pbg)
                                            .corner_radius(CornerRadius::same(8)),
                                        )
                                        .clicked()
                                    {
                                        self.baked_playing = !self.baked_playing;
                                    }
                                    if ui.small_button("↩ Live Sim").clicked() {
                                        want_exit = true;
                                    }
                                    ui.separator();
                                    if ui
                                        .small_button("🎬 MP4")
                                        .on_hover_text("Export MP4 from this camera angle")
                                        .clicked()
                                    {
                                        want_mp4 = true;
                                    }
                                    if ui
                                        .small_button("💾 .rplay")
                                        .on_hover_text("Save movable replay cache")
                                        .clicked()
                                    {
                                        want_rplay = true;
                                    }
                                    if ui
                                        .small_button("🌐 Movable .html")
                                        .on_hover_text("Export standalone offline movable HTML viewer")
                                        .clicked()
                                    {
                                        want_html = true;
                                    }
                                    if ui.small_button("📷 PNG").clicked() {
                                        want_png = true;
                                    }
                                    ui.separator();
                                    ui.toggle_value(&mut self.show_starfield, "⭐ Stars");
                                    if ui.small_button("⌖ Fit").clicked() {
                                        want_fit = true;
                                    }
                                });
                                if anim_is_3d {
                                    ui.add_space(2.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        for vp in ViewPreset3D::ALL {
                                            if ui.small_button(vp.label()).clicked() {
                                                self.cam3d.apply_preset(vp);
                                                if vp == ViewPreset3D::Cutaway34 {
                                                    self.cutaway_3d = true;
                                                    self.cutaway_z = 0.0;
                                                }
                                            }
                                        }
                                        ui.separator();
                                        ui.toggle_value(&mut self.show_grid_3d, "▦ Grid");
                                        ui.toggle_value(&mut self.cutaway_3d, "✂ Cutaway");
                                        if self.cutaway_3d {
                                            ui.add(
                                                egui::Slider::new(&mut self.cutaway_z, -24.0..=24.0)
                                                    .text("Z"),
                                            );
                                        }
                                    });
                                }
                            });
                        });
                });
            if want_mp4 {
                self.export_baked_mp4_now();
            }
            if want_rplay {
                self.save_baked_rplay_now();
            }
            if want_html {
                self.export_movable_html_now();
            }
            if want_png {
                self.export_png_now();
            }
            if want_fit {
                self.fit_camera_to_baked();
            }
            if want_exit {
                self.exit_baked_playback();
            }
        }
    }

    fn draw_viewport_pill_dock(&mut self, ctx: &egui::Context, rect: Rect) {
        if self.show_scenario_browser || self.show_help_modal {
            return;
        }
        egui::Area::new(egui::Id::new("viewport_pill_dock"))
            .order(egui::Order::Middle)
            .fixed_pos(Pos2::new(rect.center().x, rect.min.y + 8.0))
            .pivot(Align2::CENTER_TOP)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(bg_glass())
                    .stroke(Stroke::new(1.0_f32, BORDER_GLASS))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let (play_txt, play_bg, play_fg) = if self.phase == SimPhase::Staging {
                                    ("▶ Start", ACCENT_EMERALD, Color32::from_rgb(10, 22, 16))
                                } else if self.paused {
                                    ("▶ Resume", ACCENT_EMERALD, Color32::from_rgb(10, 22, 16))
                                } else {
                                    ("⏸ Pause", ACCENT_AMBER, Color32::from_rgb(22, 16, 8))
                                };
                                let play_btn = egui::Button::new(
                                    egui::RichText::new(play_txt).strong().size(11.0).color(play_fg),
                                )
                                .fill(play_bg)
                                .corner_radius(CornerRadius::same(8));
                                if ui.add(play_btn).clicked() {
                                    self.start_simulation();
                                }
                                if ui.small_button("⏭ Step").clicked() {
                                    if self.phase == SimPhase::Staging {
                                        self.phase = SimPhase::Running;
                                    }
                                    self.paused = true;
                                    let dt = self.active_cfl_dt();
                                    self.advance_physics_steps(1, dt);
                                }
                                if self.phase == SimPhase::Running
                                    && ui.small_button("↺ Edit").clicked()
                                {
                                    self.reset_to_staging();
                                }
                                ui.separator();
                                for tool in ActiveTool::ALL {
                                    let active = self.active_tool == tool;
                                    let chip = egui::Button::new(
                                        egui::RichText::new(tool.short_label())
                                            .size(11.0)
                                            .strong()
                                            .color(if active { Color32::WHITE } else { TEXT_SECONDARY }),
                                    )
                                    .fill(if active { ACCENT_SKY_DIM } else { Color32::TRANSPARENT })
                                    .stroke(if active {
                                        Stroke::new(1.0_f32, ACCENT_CYAN)
                                    } else {
                                        Stroke::NONE
                                    })
                                    .corner_radius(CornerRadius::same(7));
                                    if ui.add(chip).clicked() {
                                        self.active_tool = tool;
                                    }
                                }
                                ui.separator();
                                let rec_txt = if self.gif_recording {
                                    format!("⏹ {}f", self.gif_frames.len())
                                } else {
                                    "🔴 GIF".to_string()
                                };
                                if ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new(rec_txt).size(11.0).color(
                                                if self.gif_recording { ACCENT_ROSE } else { TEXT_PRIMARY },
                                            ),
                                        )
                                        .corner_radius(CornerRadius::same(7)),
                                    )
                                    .on_hover_text("Toggle live viewport GIF89a recording")
                                    .clicked()
                                {
                                    self.toggle_or_save_gif_now();
                                }
                                ui.toggle_value(&mut self.show_starfield, "⭐ Stars")
                                    .on_hover_text("Toggle deep-space parallax starfield");
                                if ui
                                    .small_button("⌖ Fit")
                                    .on_hover_text("Fit camera to scene (Key: F)")
                                    .clicked()
                                {
                                    self.fit_camera_to_world();
                                }
                                if self.has_unreacted_energetics()
                                    && ui
                                        .add(
                                            egui::Button::new(
                                                egui::RichText::new("💥 Det (D)")
                                                    .strong()
                                                    .size(11.0)
                                                    .color(Color32::from_rgb(24, 14, 10)),
                                            )
                                            .fill(ACCENT_AMBER)
                                            .corner_radius(CornerRadius::same(7)),
                                        )
                                        .on_hover_text("Command-detonate unreacted explosives (Key: D)")
                                        .clicked()
                                {
                                    self.command_detonate_now(false);
                                }
                            });
                            if self.is_3d() {
                                ui.add_space(2.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    for vp in ViewPreset3D::ALL {
                                        if ui.small_button(vp.label()).clicked() {
                                            self.cam3d.apply_preset(vp);
                                            if vp == ViewPreset3D::Cutaway34 {
                                                self.cutaway_3d = true;
                                                self.cutaway_z = 0.0;
                                            }
                                        }
                                    }
                                    ui.separator();
                                    ui.toggle_value(&mut self.cutaway_3d, "✂ Cutaway")
                                        .on_hover_text("Slice away front Z > slice plane to inspect internal 3D penetration & cores");
                                    if self.cutaway_3d {
                                        ui.add(
                                            egui::Slider::new(&mut self.cutaway_z, -24.0..=24.0)
                                                .text("Z"),
                                        );
                                    }
                                });
                            }
                            if self.active_tool != ActiveTool::Interact {
                                ui.add_space(2.0);
                                ui.horizontal(|ui| {
                                    match self.active_tool {
                                        ActiveTool::BrushMatter => {
                                            ui.add(
                                                egui::Slider::new(&mut self.tool_radius, 0.8..=20.0)
                                                    .text("R (cm)"),
                                            );
                                            material_combo(
                                                ui,
                                                "dock_brush_mat",
                                                "Matter:",
                                                &mut self.brush_mat,
                                            );
                                        }
                                        ActiveTool::EraseMatter => {
                                            ui.add(
                                                egui::Slider::new(&mut self.tool_radius, 0.8..=22.0)
                                                    .text("Eraser R (cm)"),
                                            );
                                        }
                                        ActiveTool::ThermalLaser => {
                                            ui.add(
                                                egui::Slider::new(&mut self.laser_power, 0.4..=8.0)
                                                    .text("Power ×"),
                                            );
                                            ui.add(
                                                egui::Slider::new(
                                                    &mut self.laser_angle_deg,
                                                    -180.0..=180.0,
                                                )
                                                .text("Deg °"),
                                            );
                                        }
                                        ActiveTool::GravityVortex => {
                                            ui.add(
                                                egui::Slider::new(
                                                    &mut self.gravity_strength,
                                                    0.04..=1.2,
                                                )
                                                .text("Pull G"),
                                            );
                                            ui.add(
                                                egui::Slider::new(
                                                    &mut self.gravity_swirl,
                                                    -0.6..=0.6,
                                                )
                                                .text("Swirl"),
                                            );
                                        }
                                        ActiveTool::ShockBlast => {
                                            ui.add(
                                                egui::Slider::new(&mut self.blast_radius, 1.5..=24.0)
                                                    .text("Blast R"),
                                            );
                                            ui.add(
                                                egui::Slider::new(&mut self.blast_vel, 0.08..=1.2)
                                                    .text("Impulse"),
                                            );
                                        }
                                        ActiveTool::Interact => {}
                                    }
                                    ui.label(
                                        egui::RichText::new("[ / ]: Radius")
                                            .size(10.0)
                                            .color(TEXT_MUTED),
                                    );
                                });
                            }
                        });
                    });
            });
    }

    fn draw_scenario_browser_modal(&mut self, ctx: &egui::Context) {
        if !self.show_scenario_browser {
            return;
        }
        let mut open = self.show_scenario_browser;
        let mut pick: Option<ScenarioPreset> = None;
        egui::Window::new("📂 Scenario & Astrophysics Library")
            .open(&mut open)
            .collapsible(false)
            .constrain(true)
            .resizable(true)
            .default_size([860.0, 560.0])
            .max_width(880.0)
            .anchor(Align2::CENTER_CENTER, EguiVec2::ZERO)
            .show(ctx, |ui| {
                ui.set_max_width(840.0);
                ui.horizontal_wrapped(|ui| {
                    for cat in ScenarioCategory::ALL {
                        let active = self.scenario_filter == cat;
                        let pill = egui::Button::new(
                            egui::RichText::new(cat.label())
                                .strong()
                                .size(11.5)
                                .color(if active { Color32::WHITE } else { TEXT_SECONDARY }),
                        )
                        .fill(if active { ACCENT_SKY_DIM } else { BG_CARD })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if active { ACCENT_CYAN } else { BORDER_HAIRLINE },
                        ))
                        .corner_radius(CornerRadius::same(14));
                        if ui.add(pill).clicked() {
                            self.scenario_filter = cat;
                        }
                    }
                });
                ui.add_space(4.0);
                ui.separator();
                egui::ScrollArea::vertical().max_height(460.0).show(ui, |ui| {
                    let filtered: Vec<ScenarioPreset> = ScenarioPreset::ALL
                        .iter()
                        .copied()
                        .filter(|p| {
                            self.scenario_filter == ScenarioCategory::All
                                || p.category() == self.scenario_filter
                        })
                        .collect();
                    for chunk in filtered.chunks(2) {
                        ui.columns(2, |cols| {
                            for (ci, p) in chunk.iter().enumerate() {
                                let col = &mut cols[ci];
                                col.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                                let is_cur = *p == self.preset;
                                let (badge_fg, badge_bg) = match p.category() {
                                    ScenarioCategory::ArmorShapedCharges => {
                                        (ACCENT_AMBER, Color32::from_rgb(42, 30, 14))
                                    }
                                    ScenarioCategory::NavalBunker => {
                                        (ACCENT_EMERALD, Color32::from_rgb(14, 38, 28))
                                    }
                                    ScenarioCategory::PlanetaryOrbital => {
                                        (ACCENT_CYAN, Color32::from_rgb(14, 34, 52))
                                    }
                                    ScenarioCategory::All => {
                                        (ACCENT_VIOLET, Color32::from_rgb(32, 24, 52))
                                    }
                                };
                                Frame::new()
                                    .fill(BG_CARD)
                                    .stroke(Stroke::new(
                                        if is_cur { 1.5_f32 } else { 1.0_f32 },
                                        if is_cur { ACCENT_CYAN } else { BORDER_HAIRLINE },
                                    ))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::symmetric(12, 10))
                                    .show(col, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                                        ui.horizontal(|ui| {
                                            pill_badge(ui, p.category().label(), badge_fg, badge_bg);
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    let load_btn = egui::Button::new(
                                                        egui::RichText::new(if is_cur {
                                                            "Loaded ✔"
                                                        } else {
                                                            "▶ Load"
                                                        })
                                                        .strong()
                                                        .size(11.0)
                                                        .color(if is_cur {
                                                            Color32::from_rgb(10, 22, 16)
                                                        } else {
                                                            Color32::WHITE
                                                        }),
                                                    )
                                                    .fill(if is_cur {
                                                        ACCENT_EMERALD
                                                    } else {
                                                        ACCENT_SKY_DIM
                                                    })
                                                    .corner_radius(CornerRadius::same(6));
                                                    if ui.add(load_btn).clicked() {
                                                        pick = Some(*p);
                                                    }
                                                },
                                            );
                                        });
                                        ui.add_space(4.0);
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(p.title())
                                                    .strong()
                                                    .size(13.0)
                                                    .color(TEXT_PRIMARY),
                                            )
                                            .wrap(),
                                        );
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(p.description())
                                                    .size(11.0)
                                                    .color(TEXT_SECONDARY),
                                            )
                                            .wrap(),
                                        );
                                    });
                            }
                        });
                        ui.add_space(6.0);
                    }
                });
            });
        self.show_scenario_browser = open;
        if let Some(p) = pick {
            self.load_preset(p);
            self.show_scenario_browser = false;
        }
    }

    fn draw_help_modal(&mut self, ctx: &egui::Context) {
        if !self.show_help_modal {
            return;
        }
        let mut open = self.show_help_modal;
        egui::Window::new("⌨ Controls & Continuum Hydrocode Reference")
            .open(&mut open)
            .collapsible(false)
            .constrain(true)
            .resizable(true)
            .default_size([700.0, 560.0])
            .max_width(720.0)
            .anchor(Align2::CENTER_CENTER, EguiVec2::ZERO)
            .show(ctx, |ui| {
                ui.set_max_width(680.0);
                egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
                    studio_card(ui, "KEYBOARD & CANVAS SHORTCUTS", ACCENT_CYAN, |ui| {
                        egui::Grid::new("help_hotkeys_grid")
                            .num_columns(2)
                            .spacing([14.0, 6.0])
                            .show(ui, |ui| {
                                for (k, d) in [
                                    ("Space", "Start simulation / Pause / Resume"),
                                    ("F3", "Switch between 2D and 3D Volumetric Continuum Mode"),
                                    ("S / R / C", "Single CFL step / Reset to Staging / Clear Space"),
                                    ("D / Shift+D", "Command-detonate all HE charges (or near cursor)"),
                                    ("I", "Pin or unpin live Continuum Particle Inspector (2D & 3D)"),
                                    ("Q / B / E", "Interact (3D Orbit) / Matter Brush / Void Eraser"),
                                    ("L / G / X", "Thermal Laser / Gravity Vortex (Shift=Repel) / Shock Blast"),
                                    ("[  /  ]", "Decrease / Increase active tool brush radius"),
                                    ("Right-Drag", "Quick-fire projectile anywhere with velocity sling"),
                                    ("Middle-Drag", "Pan camera smoothly (Shift+Left in 3D); Scroll zooms"),
                                    ("M / V / F", "Ballistic Caliper & RHAe / Flow Vectors / Fit Camera"),
                                    ("Alt + Click", "Pin or remove Lagrangian Witness Sensor Gauge"),
                                    ("◀ / ▶ Arrows", "Scrub recorded timeline replay keyframes"),
                                    ("1–8 / F12 / F1", "Switch Visualization Channel / Save PNG / Toggle Help"),
                                ] {
                                    keycap_badge(ui, k);
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(d).size(11.5).color(TEXT_PRIMARY),
                                        )
                                        .wrap(),
                                    );
                                    ui.end_row();
                                }
                            });
                    });
                    studio_card(ui, "VULKAN / WEBGPU COMPUTE & 2D/3D CONTINUUM ARCHITECTURE", ACCENT_EMERALD, |ui| {
                        for bullet in [
                            "• 2D & 3D GPU Compute: Vulkan 1.2 SPIR-V & WebGPU WGSL (131K 2D/3D spatial hash + 32×32 / 16×16×16 LDS signed self-gravity + HOST_CACHED UMA DMA).",
                            "• True 3D Continuum Physics: 3D Wendland C2 SPH, full 3×3 Cauchy stress & 3D Jaumann spin, revolved axisymmetric warheads, Z-cutaway slice plane, and Blinn-Phong Z-buffered 3D shading.",
                            "• 34 Calibrated Materials: Mie-Grüneisen & Tillotson vaporization EOS, CSPM kernel gradients, Johnson-Cook rate/thermal plasticity, Drucker-Prager brittle confinement & Attractor/Repulsor gravity.",
                            "• Energetics & Thermal Physics: Programmed-burn JWL EOS detonation waves, condensed-phase Thermite reaction, Fourier thermal conduction, Stefan-Boltzmann radiative cooling & molten droplet capillary tension.",
                        ] {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(bullet).size(11.5).color(TEXT_SECONDARY),
                                )
                                .wrap(),
                            );
                        }
                    });
                });
            });
        self.show_help_modal = open;
    }

    fn hit_test_scene(&self, world_p: Vec2) -> Option<(SceneSelection, Vec2)> {
        // Check projectiles first (usually smaller & on top)
        for (i, p) in self.scene.projectiles.iter().enumerate().rev() {
            if p.hit_test(world_p) {
                return Some((SceneSelection::Projectile(i), p.pos));
            }
        }
        for (i, t) in self.scene.targets.iter().enumerate().rev() {
            if t.hit_test(world_p) {
                return Some((SceneSelection::Target(i), t.pos));
            }
        }
        None
    }

    fn draw_staging_gizmos(&self, painter: &egui::Painter, rect: Rect, vp_w: f32, vp_h: f32) {
        let to_screen = |w: Vec2| -> Pos2 {
            let s = self.cam.world_to_screen(w, vp_w, vp_h);
            Pos2::new(rect.min.x + s.x, rect.min.y + s.y)
        };

        // Predicted N-body / ballistic orbital trajectory arcs and impact markers
        let traces = self
            .scene
            .predict_staging_trajectories_with_dx(self.resolution.dx());
        let n_t = self.scene.targets.len();
        for (ti, tr) in traces.iter().enumerate() {
            if tr.points.len() >= 2 {
                let col = if tr.is_projectile {
                    Color32::from_rgba_unmultiplied(255, 200, 95, 145)
                } else {
                    Color32::from_rgba_unmultiplied(110, 220, 255, 130)
                };
                for (si, seg) in tr.points.windows(2).enumerate() {
                    if si % 2 == 0 {
                        painter.line_segment(
                            [to_screen(seg[0]), to_screen(seg[1])],
                            Stroke::new(1.3_f32, col),
                        );
                    }
                }
            }
            if let Some(hit_w) = tr.impact {
                if let Some(body_c) = tr.impact_body_pos {
                    let ghost_stroke =
                        Stroke::new(1.1_f32, Color32::from_rgba_unmultiplied(255, 135, 95, 115));
                    if ti >= n_t {
                        if let Some(p_orig) = self.scene.projectiles.get(ti - n_t) {
                            let mut p_ghost = p_orig.clone();
                            p_ghost.pos = body_c;
                            draw_projectile_outline(
                                painter,
                                &to_screen,
                                self.cam.zoom,
                                &p_ghost,
                                ghost_stroke,
                            );
                        }
                    } else if let Some(t_orig) = self.scene.targets.get(ti) {
                        let mut t_ghost = t_orig.clone();
                        t_ghost.pos = body_c;
                        draw_target_outline(painter, &to_screen, self.cam.zoom, &t_ghost, ghost_stroke);
                    }
                    if (body_c - hit_w).length_squared() > 0.04 {
                        painter.line_segment(
                            [to_screen(body_c), to_screen(hit_w)],
                            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 115, 90, 120)),
                        );
                    }
                }
                let hs = to_screen(hit_w);
                if rect.contains(hs) {
                    let hit_col = Color32::from_rgba_unmultiplied(255, 95, 75, 225);
                    painter.circle_stroke(hs, 6.5, Stroke::new(1.6_f32, hit_col));
                    painter.line_segment(
                        [Pos2::new(hs.x - 4.5, hs.y - 4.5), Pos2::new(hs.x + 4.5, hs.y + 4.5)],
                        Stroke::new(1.5_f32, hit_col),
                    );
                    painter.line_segment(
                        [Pos2::new(hs.x - 4.5, hs.y + 4.5), Pos2::new(hs.x + 4.5, hs.y - 4.5)],
                        Stroke::new(1.5_f32, hit_col),
                    );
                }
            }
        }

        // Draw target outlines & drift vectors
        for (i, t) in self.scene.targets.iter().enumerate() {
            let is_sel = self.selection == Some(SceneSelection::Target(i));
            let col = if is_sel {
                Color32::from_rgb(95, 225, 255)
            } else {
                Color32::from_rgba_unmultiplied(110, 175, 220, 120)
            };
            let stroke = Stroke::new(if is_sel { 2.0_f32 } else { 1.1_f32 }, col);

            draw_target_outline(painter, &to_screen, self.cam.zoom, t, stroke);

            if t.vel.length_squared() > 1e-10 {
                let p0 = to_screen(t.pos);
                let tip_w = Self::velocity_handle_world(t.pos, t.vel);
                let p1 = to_screen(tip_w);
                painter.line_segment([p0, p1], Stroke::new(2.0_f32, Color32::from_rgb(100, 220, 255)));
                painter.circle_filled(p1, 5.0, Color32::from_rgb(100, 220, 255));
            }
        }

        // Draw projectile outlines, trajectory ray & draggable velocity arrow handles
        for (i, p) in self.scene.projectiles.iter().enumerate() {
            let is_sel = self.selection == Some(SceneSelection::Projectile(i));
            let col = if is_sel {
                Color32::from_rgb(255, 205, 85)
            } else {
                Color32::from_rgba_unmultiplied(245, 175, 80, 155)
            };
            let stroke = Stroke::new(if is_sel { 2.0_f32 } else { 1.2_f32 }, col);

            draw_projectile_outline(painter, &to_screen, self.cam.zoom, p, stroke);

            let dir = Vec2::from_angle(p.angle_deg.to_radians());
            let ray_end = to_screen(p.pos + dir * 130.0);
            let p0 = to_screen(p.pos);
            let tip_w = Self::velocity_handle_world(p.pos, p.vel_cm_per_us());
            let p1 = to_screen(tip_w);

            // Dotted-look aim trajectory line
            painter.line_segment(
                [p1, ray_end],
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 195, 80, 75)),
            );
            // Main velocity vector + draggable handle
            painter.line_segment([p0, p1], Stroke::new(2.4_f32, Color32::from_rgb(255, 180, 65)));
            painter.circle_filled(p1, if is_sel { 6.5 } else { 5.0 }, Color32::from_rgb(255, 205, 85));
            painter.text(
                Pos2::new(p1.x + 8.0, p1.y - 6.0),
                Align2::LEFT_BOTTOM,
                format!("{:.2} km/s @ {:.0}°", p.speed_kms, p.angle_deg),
                FontId::monospace(11.0),
                Color32::from_rgb(255, 220, 130),
            );
        }
    }
}

fn draw_rot_box_outline(
    painter: &egui::Painter,
    to_screen: &impl Fn(Vec2) -> Pos2,
    center: Vec2,
    width: f32,
    height: f32,
    angle_deg: f32,
    stroke: Stroke,
) {
    let hw = 0.5 * width;
    let hh = 0.5 * height;
    let rot = Vec2::from_angle(angle_deg.to_radians());
    let corners = [
        to_screen(center + rot.rotate(Vec2::new(-hw, -hh))),
        to_screen(center + rot.rotate(Vec2::new(hw, -hh))),
        to_screen(center + rot.rotate(Vec2::new(hw, hh))),
        to_screen(center + rot.rotate(Vec2::new(-hw, hh))),
    ];
    painter.add(egui::Shape::closed_line(corners.to_vec(), stroke));
}

fn draw_ellipse_outline(
    painter: &egui::Painter,
    to_screen: &impl Fn(Vec2) -> Pos2,
    center: Vec2,
    rx: f32,
    ry: f32,
    angle_deg: f32,
    stroke: Stroke,
) {
    const SEG: usize = 36;
    let rot = Vec2::from_angle(angle_deg.to_radians());
    let pts: Vec<Pos2> = (0..SEG)
        .map(|k| {
            let theta = (k as f32 / SEG as f32) * std::f32::consts::TAU;
            let local = Vec2::new(rx * theta.cos(), ry * theta.sin());
            to_screen(center + rot.rotate(local))
        })
        .collect();
    painter.add(egui::Shape::closed_line(pts, stroke));
}

fn draw_wedge_outline(
    painter: &egui::Painter,
    to_screen: &impl Fn(Vec2) -> Pos2,
    center: Vec2,
    width: f32,
    height: f32,
    angle_deg: f32,
    stroke: Stroke,
) {
    let hw = 0.5 * width;
    let hh = 0.5 * height;
    let rot = Vec2::from_angle(angle_deg.to_radians());
    let pts = vec![
        to_screen(center + rot.rotate(Vec2::new(-hw, -hh))),
        to_screen(center + rot.rotate(Vec2::new(hw, 0.0))),
        to_screen(center + rot.rotate(Vec2::new(-hw, hh))),
    ];
    painter.add(egui::Shape::closed_line(pts, stroke));
}

fn draw_target_outline(
    painter: &egui::Painter,
    to_screen: &impl Fn(Vec2) -> Pos2,
    zoom: f32,
    t: &TargetSpec,
    stroke: Stroke,
) {
    match &t.kind {
        TargetKind::SolidBox { width, height, .. } => {
            draw_rot_box_outline(painter, to_screen, t.pos, *width, *height, t.angle_deg, stroke);
        }
        TargetKind::Ellipse { rx, ry, .. } => {
            draw_ellipse_outline(painter, to_screen, t.pos, *rx, *ry, t.angle_deg, stroke);
        }
        TargetKind::HollowRing {
            outer_r, wall_thick, ..
        } => {
            let c = to_screen(t.pos);
            painter.circle_stroke(c, outer_r * zoom, stroke);
            let inner = (outer_r - wall_thick).max(0.0);
            if inner > 0.2 {
                painter.circle_stroke(c, inner * zoom, stroke);
            }
        }
        TargetKind::TriangleWedge { width, height, .. } => {
            draw_wedge_outline(painter, to_screen, t.pos, *width, *height, t.angle_deg, stroke);
        }
        TargetKind::CompositePlate { height, layers } => {
            let w: f32 = layers.iter().map(|l| l.thickness).sum();
            draw_rot_box_outline(painter, to_screen, t.pos, w, *height, t.angle_deg, stroke);
        }
        TargetKind::LayeredPlanet { shells } => {
            let r: f32 = shells.iter().map(|s| s.thickness).sum();
            painter.circle_stroke(to_screen(t.pos), r * zoom, stroke);
        }
        TargetKind::Blueprint { bp } => {
            let he = bp.world_half_extents(0.35);
            draw_rot_box_outline(
                painter,
                to_screen,
                t.pos,
                2.0 * he.x,
                2.0 * he.y,
                t.angle_deg,
                stroke,
            );
        }
    }
}

fn draw_projectile_outline(
    painter: &egui::Painter,
    to_screen: &impl Fn(Vec2) -> Pos2,
    zoom: f32,
    p: &ProjectileSpec,
    stroke: Stroke,
) {
    match p.shape {
        ProjectileShape::CustomBlueprint => {
            let he = p
                .blueprint
                .as_ref()
                .map(|b| b.world_half_extents(0.35))
                .unwrap_or(Vec2::new(0.5 * p.length_cm, p.radius_cm));
            draw_rot_box_outline(
                painter,
                to_screen,
                p.pos,
                2.0 * he.x,
                2.0 * he.y,
                p.angle_deg,
                stroke,
            );
        }
        ProjectileShape::Sphere | ProjectileShape::DifferentiatedAsteroid => {
            painter.circle_stroke(to_screen(p.pos), p.radius_cm * zoom, stroke);
        }
        ProjectileShape::HollowRing => {
            let c = to_screen(p.pos);
            painter.circle_stroke(c, p.radius_cm * zoom, stroke);
            let inner = (p.radius_cm * (1.0 - p.core_frac.clamp(0.15, 0.85))).max(0.2);
            painter.circle_stroke(c, inner * zoom, stroke);
        }
        ProjectileShape::Ellipse => {
            draw_ellipse_outline(
                painter,
                to_screen,
                p.pos,
                0.5 * p.length_cm,
                p.radius_cm,
                p.angle_deg,
                stroke,
            );
        }
        ProjectileShape::Wedge => {
            draw_wedge_outline(
                painter,
                to_screen,
                p.pos,
                p.length_cm,
                2.0 * p.radius_cm,
                p.angle_deg,
                stroke,
            );
        }
        ProjectileShape::LongRodDart
        | ProjectileShape::BluntSlug
        | ProjectileShape::ShapedJet => {
            draw_rot_box_outline(
                painter,
                to_screen,
                p.pos,
                p.length_cm,
                2.0 * p.radius_cm,
                p.angle_deg,
                stroke,
            );
        }
    }
}

fn material_combo(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    label: &str,
    mat: &mut MaterialId,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(id_salt)
            .selected_text(mat.props().short_name)
            .show_ui(ui, |ui| {
                for cat in MaterialCategory::ALL {
                    ui.label(
                        egui::RichText::new(cat.label())
                            .strong()
                            .size(10.5)
                            .color(Color32::from_rgb(130, 185, 235)),
                    );
                    for m in MaterialId::ALL {
                        let p = m.props();
                        if p.category != cat {
                            continue;
                        }
                        let [r, g, b] = p.color;
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(EguiVec2::new(11.0, 11.0), Sense::hover());
                            ui.painter()
                                .rect_filled(rect, 2.0, Color32::from_rgb(r, g, b));
                            if ui
                                .selectable_value(mat, m, p.name)
                                .on_hover_text(format!(
                                    "{}\nρ₀={:.2} g/cm³ | c₀={:.2} km/s | Tm={:.0} K",
                                    p.name,
                                    p.rho0,
                                    p.sound_speed_kms(),
                                    p.melt_temp
                                ))
                                .clicked()
                            {
                                changed = true;
                            }
                        });
                    }
                }
            });
    });
    changed
}

fn material_stats_card(ui: &mut egui::Ui, mat: MaterialId) {
    let mp = mat.props();
    ui.label(
        egui::RichText::new(format!(
            "ρ₀={:.2} g/cm³ | c₀={:.2} km/s | K={:.0} GPa | Y₀={:.2} | Spall={:.2} | Tm={:.0}K",
            mp.rho0,
            mp.sound_speed_kms(),
            mp.bulk_modulus_gpa(),
            mp.yield_gpa(),
            mp.spall_gpa(),
            mp.melt_temp
        ))
        .monospace()
        .size(10.0)
        .color(Color32::from_rgb(155, 175, 195)),
    );
}

fn edit_target_spec(
    ui: &mut egui::Ui,
    id_prefix: impl std::hash::Hash + Copy,
    spec: &mut TargetSpec,
    changed: &mut bool,
) {
    ui.horizontal(|ui| {
        ui.label("Name:");
        *changed |= ui.text_edit_singleline(&mut spec.name).changed();
    });

    ui.horizontal(|ui| {
        ui.label("Pos X:");
        *changed |= ui
            .add(egui::DragValue::new(&mut spec.pos.x).speed(0.3).suffix(" cm"))
            .changed();
        ui.label("Y:");
        *changed |= ui
            .add(egui::DragValue::new(&mut spec.pos.y).speed(0.3).suffix(" cm"))
            .changed();
    });

    match &mut spec.kind {
        TargetKind::SolidBox { width, height, mat } => {
            *changed |= material_combo(ui, (id_prefix, "box_mat"), "Material:", mat);
            material_stats_card(ui, *mat);
            *changed |= ui
                .add(egui::Slider::new(width, 1.0..=50.0).text("Width / Thick (cm)"))
                .changed();
            *changed |= ui
                .add(egui::Slider::new(height, 2.0..=80.0).text("Height / Length (cm)"))
                .changed();
            *changed |= ui
                .add(egui::Slider::new(&mut spec.angle_deg, -90.0..=90.0).text("Angle (°)"))
                .changed();
            *changed |= ui
                .add(egui::Slider::new(&mut spec.temp_k, 100.0..=2500.0).text("Temp (K)"))
                .changed();
        }
        TargetKind::Ellipse { rx, ry, mat } => {
            *changed |= material_combo(ui, (id_prefix, "ell_mat"), "Material:", mat);
            material_stats_card(ui, *mat);
            *changed |= ui
                .add(egui::Slider::new(rx, 1.0..=40.0).text("Radius X (cm)"))
                .changed();
            *changed |= ui
                .add(egui::Slider::new(ry, 1.0..=40.0).text("Radius Y (cm)"))
                .changed();
            *changed |= ui
                .add(egui::Slider::new(&mut spec.angle_deg, -90.0..=90.0).text("Angle (°)"))
                .changed();
            *changed |= ui
                .add(egui::Slider::new(&mut spec.temp_k, 100.0..=2500.0).text("Temp (K)"))
                .changed();
        }
        TargetKind::HollowRing {
            outer_r,
            wall_thick,
            mat,
        } => {
            *changed |= material_combo(ui, (id_prefix, "ring_mat"), "Material:", mat);
            material_stats_card(ui, *mat);
            *changed |= ui
                .add(egui::Slider::new(outer_r, 2.0..=40.0).text("Outer Radius (cm)"))
                .changed();
            *changed |= ui
                .add(egui::Slider::new(wall_thick, 1.0..=20.0).text("Wall Thick (cm)"))
                .changed();
            *changed |= ui
                .add(egui::Slider::new(&mut spec.temp_k, 100.0..=2500.0).text("Temp (K)"))
                .changed();
        }
        TargetKind::TriangleWedge { width, height, mat } => {
            *changed |= material_combo(ui, (id_prefix, "wedge_mat"), "Material:", mat);
            material_stats_card(ui, *mat);
            *changed |= ui
                .add(egui::Slider::new(width, 2.0..=50.0).text("Length (cm)"))
                .changed();
            *changed |= ui
                .add(egui::Slider::new(height, 2.0..=70.0).text("Base Height (cm)"))
                .changed();
            *changed |= ui
                .add(egui::Slider::new(&mut spec.angle_deg, -180.0..=180.0).text("Point Angle (°)"))
                .changed();
            *changed |= ui
                .add(egui::Slider::new(&mut spec.temp_k, 100.0..=2500.0).text("Temp (K)"))
                .changed();
        }
        TargetKind::CompositePlate { height, layers } => {
            *changed |= ui
                .add(egui::Slider::new(height, 8.0..=80.0).text("Height (cm)"))
                .changed();
            *changed |= ui
                .add(egui::Slider::new(&mut spec.angle_deg, -90.0..=90.0).text("Slope Angle (°)"))
                .changed();

            ui.label(egui::RichText::new("Armor Layers (Front -> Back):").size(11.0));
            let mut remove_idx = None;
            let len = layers.len();
            for (li, layer) in layers.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!("L{}:", li + 1));
                    *changed |= ui
                        .add(
                            egui::DragValue::new(&mut layer.thickness)
                                .range(0.8..=20.0)
                                .speed(0.1)
                                .suffix(" cm"),
                        )
                        .changed();
                    *changed |= material_combo(ui, (id_prefix, "comp_l", li), "", &mut layer.mat);
                    if len > 1 && ui.small_button("×").clicked() {
                        remove_idx = Some(li);
                    }
                });
            }
            if let Some(ri) = remove_idx {
                layers.remove(ri);
                *changed = true;
            }
            if len < 5 && ui.small_button("+ Add Armor Layer").clicked() {
                layers.push(ArmorLayer {
                    thickness: 2.5,
                    mat: MaterialId::RhaSteel,
                });
                *changed = true;
            }
        }
        TargetKind::LayeredPlanet { shells } => {
            ui.label(egui::RichText::new("Radial Shells (Inner Core -> Outer Crust):").size(11.0));
            let mut remove_idx = None;
            let len = shells.len();
            for (si, shell) in shells.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!("S{}:", si + 1));
                    *changed |= ui
                        .add(
                            egui::DragValue::new(&mut shell.thickness)
                                .range(1.0..=28.0)
                                .speed(0.2)
                                .suffix(" cm"),
                        )
                        .changed();
                    *changed |= material_combo(ui, (id_prefix, "shell_m", si), "", &mut shell.mat);
                    *changed |= ui
                        .add(
                            egui::DragValue::new(&mut shell.temp_k)
                                .range(100.0..=3000.0)
                                .speed(10.0)
                                .suffix(" K"),
                        )
                        .changed();
                    if len > 1 && ui.small_button("×").clicked() {
                        remove_idx = Some(si);
                    }
                });
            }
            if let Some(ri) = remove_idx {
                shells.remove(ri);
                *changed = true;
            }
            if len < 4 && ui.small_button("+ Add Outer Shell").clicked() {
                shells.push(PlanetShell {
                    thickness: 4.0,
                    mat: MaterialId::BasaltRock,
                    temp_k: 280.0,
                });
                *changed = true;
            }
        }
        TargetKind::Blueprint { bp } => {
            ui.label(
                egui::RichText::new(format!(
                    "Pixel Blueprint: {}×{} grid ({} particles)",
                    bp.width,
                    bp.height,
                    bp.filled_count()
                ))
                .size(11.0)
                .color(Color32::from_rgb(165, 215, 245)),
            );
            egui::ComboBox::from_id_salt((id_prefix, "bp_preset_swap"))
                .selected_text("Replace with Cutaway Preset...")
                .show_ui(ui, |ui| {
                    for preset in BuiltinTargetBp::ALL {
                        if ui.selectable_label(false, preset.label()).clicked() {
                            *bp = preset.build();
                            spec.name = bp.name.clone();
                            *changed = true;
                        }
                    }
                });
            *changed |= ui
                .add(egui::Slider::new(&mut spec.angle_deg, -180.0..=180.0).text("Angle (°)"))
                .changed();
            *changed |= ui
                .add(egui::Slider::new(&mut spec.temp_k, 100.0..=2500.0).text("Temp (K)"))
                .changed();
        }
    }

    // Optional initial velocity for moving targets / planet collisions
    let mut speed_kms = spec.speed_kms();
    let mut v_ang = spec.vel_angle_deg();
    let mut vel_edited = false;
    ui.horizontal(|ui| {
        ui.label("Drift Speed:");
        vel_edited |= ui
            .add(
                egui::DragValue::new(&mut speed_kms)
                    .range(0.0..=100.0)
                    .speed(0.05)
                    .suffix(" km/s"),
            )
            .changed();
        ui.label("Dir:");
        vel_edited |= ui
            .add(
                egui::DragValue::new(&mut v_ang)
                    .range(-180.0..=180.0)
                    .speed(1.0)
                    .suffix("°"),
            )
            .changed();
    });
    if vel_edited {
        spec.set_speed_and_angle(speed_kms, v_ang);
        *changed = true;
    }
}

fn edit_projectile_spec(
    ui: &mut egui::Ui,
    id_prefix: impl std::hash::Hash + Copy,
    spec: &mut ProjectileSpec,
    targets: &[TargetSpec],
    changed: &mut bool,
) {
    ui.horizontal(|ui| {
        ui.label("Name:");
        *changed |= ui.text_edit_singleline(&mut spec.name).changed();
    });

    ui.label("Shape:");
    egui::Grid::new((id_prefix, "proj_shape_grid"))
        .num_columns(3)
        .spacing([4.0, 4.0])
        .show(ui, |ui| {
            for (idx, s) in ProjectileShape::ALL.iter().enumerate() {
                if ui
                    .selectable_label(spec.shape == *s, s.short_label())
                    .on_hover_text(s.name())
                    .clicked()
                {
                    spec.shape = *s;
                    if *s == ProjectileShape::CustomBlueprint && spec.blueprint.is_none() {
                        let bp = BuiltinProjectileBp::HeatWarhead.build();
                        spec.name = bp.name.clone();
                        spec.speed_kms = BuiltinProjectileBp::HeatWarhead.default_speed_kms();
                        spec.blueprint = Some(bp);
                    }
                    *changed = true;
                }
                if idx % 3 == 2 {
                    ui.end_row();
                }
            }
        });

    if spec.shape == ProjectileShape::CustomBlueprint {
        if spec.blueprint.is_none() {
            spec.blueprint = Some(BuiltinProjectileBp::HeatWarhead.build());
        }
        if let Some(bp) = &mut spec.blueprint {
            ui.label(
                egui::RichText::new(format!(
                    "Warhead Blueprint: {}×{} ({} particles)",
                    bp.width,
                    bp.height,
                    bp.filled_count()
                ))
                .size(11.0)
                .color(Color32::from_rgb(255, 210, 125)),
            );
            egui::ComboBox::from_id_salt((id_prefix, "proj_bp_swap"))
                .selected_text("Load Warhead Preset...")
                .show_ui(ui, |ui| {
                    for preset in BuiltinProjectileBp::ALL {
                        if ui.selectable_label(false, preset.label()).clicked() {
                            *bp = preset.build();
                            spec.name = bp.name.clone();
                            spec.speed_kms = preset.default_speed_kms();
                            let he = bp.world_half_extents(0.35);
                            spec.length_cm = (2.0 * he.x).max(2.0);
                            spec.radius_cm = he.y.max(1.0);
                            *changed = true;
                        }
                    }
                });
        }
    } else {
        *changed |= material_combo(ui, (id_prefix, "proj_mat"), "Material:", &mut spec.mat);
        material_stats_card(ui, spec.mat);

        if spec.shape == ProjectileShape::DifferentiatedAsteroid {
            *changed |= material_combo(
                ui,
                (id_prefix, "proj_core"),
                "Core Material:",
                &mut spec.core_mat,
            );
            *changed |= ui
                .add(egui::Slider::new(&mut spec.core_frac, 0.2..=0.8).text("Core Fraction"))
                .changed();
        } else if spec.shape == ProjectileShape::HollowRing {
            *changed |= ui
                .add(egui::Slider::new(&mut spec.core_frac, 0.15..=0.85).text("Wall Ratio"))
                .changed();
        }

        match spec.shape {
            ProjectileShape::Sphere
            | ProjectileShape::HollowRing
            | ProjectileShape::DifferentiatedAsteroid => {
                *changed |= ui
                    .add(egui::Slider::new(&mut spec.radius_cm, 1.0..=16.0).text("Radius (cm)"))
                    .changed();
            }
            ProjectileShape::LongRodDart
            | ProjectileShape::BluntSlug
            | ProjectileShape::Ellipse
            | ProjectileShape::Wedge
            | ProjectileShape::ShapedJet
            | ProjectileShape::CustomBlueprint => {
                *changed |= ui
                    .add(egui::Slider::new(&mut spec.length_cm, 3.0..=40.0).text("Length (cm)"))
                    .changed();
                *changed |= ui
                    .add(egui::Slider::new(&mut spec.radius_cm, 0.5..=12.0).text("Half-Width (cm)"))
                    .changed();
            }
        }
    }

    *changed |= ui
        .add(egui::Slider::new(&mut spec.temp_k, 100.0..=2500.0).text("Init Temp (K)"))
        .changed();

    ui.separator();
    ui.label(egui::RichText::new("Starting Location & Launch Velocity").strong().size(11.5));
    ui.horizontal(|ui| {
        ui.label("Start X:");
        *changed |= ui
            .add(egui::DragValue::new(&mut spec.pos.x).speed(0.3).suffix(" cm"))
            .changed();
        ui.label("Y:");
        *changed |= ui
            .add(egui::DragValue::new(&mut spec.pos.y).speed(0.3).suffix(" cm"))
            .changed();
    });
    *changed |= ui
        .add(
            egui::Slider::new(&mut spec.speed_kms, 0.05..=100.0)
                .logarithmic(true)
                .text("Speed (km/s)"),
        )
        .changed();
    *changed |= ui
        .add(egui::Slider::new(&mut spec.angle_deg, -180.0..=180.0).text("Launch Angle (°)"))
        .changed();

    if !targets.is_empty() {
        ui.horizontal(|ui| {
            if ui.small_button("🎯 Aim at Target #1").clicked() {
                let d = targets[0].pos - spec.pos;
                if d.length_squared() > 1e-6 {
                    spec.angle_deg = d.y.atan2(d.x).to_degrees();
                    *changed = true;
                }
            }
            if targets.len() > 1 {
                egui::ComboBox::from_id_salt((id_prefix, "aim_target"))
                    .selected_text("Aim at...")
                    .width(110.0)
                    .show_ui(ui, |ui| {
                        for (ti, t) in targets.iter().enumerate() {
                            if ui
                                .selectable_label(false, format!("{}. {}", ti + 1, t.name))
                                .clicked()
                            {
                                let d = t.pos - spec.pos;
                                if d.length_squared() > 1e-6 {
                                    spec.angle_deg = d.y.atan2(d.x).to_degrees();
                                    *changed = true;
                                }
                            }
                        }
                    });
            }
        });
    }
}

fn draw_mode_legend(ui: &mut egui::Ui, mode: VisMode) {
    let text = match mode {
        VisMode::MaterialThermal => {
            "True material colors + dark fracture cracks + Planck blackbody thermal glow (>700 K)"
        }
        VisMode::ShockPressure => {
            "Cyan/White = Compressive Shockwave (+GPa) | Magenta/Red = Tensile Spall Wave (-GPa)"
        }
        VisMode::PlasticStrain => {
            "Permanent plastic deformation εp (Dark = Elastic, Orange/Yellow = Yielded Shear Bands)"
        }
        VisMode::DamageAndPhase => {
            "Blue = Elastic | Green = Plastic | Gold = Cracking | Red = Spalled | Violet = Molten Fluid"
        }
        VisMode::VelocityField => {
            "Particle speed (Indigo = 0 km/s -> Cyan = 1.5 km/s -> Yellow/Red = 5+ km/s)"
        }
        VisMode::TemperatureFlir => {
            "Thermal FLIR temperature (Dark Purple = 290 K -> Orange = 1500 K -> White = 3500+ K)"
        }
        VisMode::BondNetworkXray => {
            "Von Mises deviatoric shear stress σ_eq (Indigo = Relaxed -> Cyan/Green = Elastic -> Red = Yielding)"
        }
        VisMode::PenetrationXray => {
            "Ballistic X-Ray: Slate/Amber = Intact Structure & ERA/Ammo | Bright = Jets, Darts & Spall"
        }
    };
    ui.label(
        egui::RichText::new(text)
            .size(11.0)
            .color(Color32::from_rgb(160, 210, 195)),
    );
}

fn draw_scale_bar(painter: &egui::Painter, rect: Rect, zoom: f32) {
    let cm_len = if zoom > 95.0 {
        0.5
    } else if zoom > 52.0 {
        1.0
    } else if zoom > 28.0 {
        2.0
    } else if zoom > 14.0 {
        10.0
    } else if zoom > 5.0 {
        20.0
    } else if zoom > 1.8 {
        50.0
    } else if zoom > 0.7 {
        200.0
    } else {
        500.0
    };
    let px_len = cm_len * zoom;
    let x0 = rect.min.x + 24.0;
    let y0 = rect.max.y - 24.0;
    draw_glass_panel(
        painter,
        Rect::from_min_size(Pos2::new(x0 - 10.0, y0 - 13.0), EguiVec2::new(px_len + 80.0, 28.0)),
        BORDER_GLASS,
        8,
    );
    let c = Color32::from_rgb(185, 210, 235);
    painter.line_segment([Pos2::new(x0, y0), Pos2::new(x0 + px_len, y0)], Stroke::new(2.0_f32, c));
    painter.line_segment(
        [Pos2::new(x0, y0 - 4.0), Pos2::new(x0, y0 + 4.0)],
        Stroke::new(2.0_f32, c),
    );
    painter.line_segment(
        [Pos2::new(x0 + px_len, y0 - 4.0), Pos2::new(x0 + px_len, y0 + 4.0)],
        Stroke::new(2.0_f32, c),
    );
    let label = if cm_len < 1.0 {
        format!("{:.0} mm", cm_len * 10.0)
    } else {
        format!("{:.0} cm", cm_len)
    };
    painter.text(
        Pos2::new(x0 + px_len + 8.0, y0),
        Align2::LEFT_CENTER,
        label,
        FontId::monospace(11.5),
        c,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_particle_probe(
    painter: &egui::Painter,
    rect: Rect,
    cam: &Camera2D,
    vp_w: f32,
    vp_h: f32,
    world: &ContinuumWorld,
    hover_world_p: Option<Vec2>,
    pinned_idx: Option<usize>,
) {
    let valid_pinned = pinned_idx.filter(|&i| i < world.len());
    let (i, is_pinned) = if let Some(pi) = valid_pinned {
        (pi, true)
    } else if let Some(wp) = hover_world_p {
        let mut best_i = None;
        let mut best_d2 = (2.8 * world.dx) * (2.8 * world.dx);
        for k in 0..world.len() {
            let d2 = (world.pos[k] - wp).length_squared();
            if d2 < best_d2 {
                best_d2 = d2;
                best_i = Some(k);
            }
        }
        let Some(k) = best_i else {
            return;
        };
        (k, false)
    } else {
        return;
    };

    if is_pinned && world.pos[i].is_finite() {
        let sp = cam.world_to_screen(world.pos[i], vp_w, vp_h);
        let cp = Pos2::new(rect.min.x + sp.x, rect.min.y + sp.y);
        if rect.contains(cp) {
            painter.circle_stroke(cp, 8.5, Stroke::new(1.8_f32, ACCENT_CYAN));
            painter.circle_stroke(cp, 4.0, Stroke::new(1.2_f32, Color32::WHITE));
        }
    }

    let props = world.mat[i].props();
    let temp = world.temp[i];
    let dmg = world.damage[i];
    let eps_p = world.plastic_strain[i];
    let det = world.det_state[i];
    let spd_kms = world.vel[i].length() * 10.0;
    let mach = spd_kms / props.sound_speed_kms().max(0.05);
    let comp_ratio = world.rho[i] / world.rho0[i].max(1e-4);
    let melt_pct = (temp / props.melt_temp.max(50.0)) * 100.0;
    let phase = if det == 2 {
        "DETONATION GAS (JWL)"
    } else if det == 1 {
        "ARMED / BURNING FUZE"
    } else if temp >= props.melt_temp {
        "MOLTEN FLUID"
    } else if dmg >= 0.85 {
        "SPALLED FRAGMENT"
    } else if dmg > 0.15 {
        "CRACKING"
    } else if eps_p > 0.015 {
        "PLASTIC SOLID"
    } else {
        "ELASTIC SOLID"
    };

    let tag = if is_pinned { "[PINNED · I]" } else { "PROBE (I:Pin)" };
    let info = format!(
        "{} #{} B{}: {} [{}]\nSpeed: {:5.2} km/s (M{:4.2}) | P: {:+6.2} GPa | σ_eq: {:5.2} GPa\nTemp: {:5.0} K ({:3.0}% Tm) | ρ/ρ₀: {:.3} | εp: {:.3} | Dmg: {:3.0}%",
        tag,
        i,
        world.body_id[i],
        props.short_name,
        phase,
        spd_kms,
        mach,
        world.net_pressure[i] * 100.0,
        world.von_mises_gpa(i),
        temp,
        melt_pct,
        comp_ratio,
        eps_p,
        dmg * 100.0,
    );

    let box_rect = Rect::from_min_size(
        Pos2::new(rect.min.x + 14.0, rect.max.y - 108.0),
        EguiVec2::new(505.0, 62.0),
    );
    draw_glass_panel(
        painter,
        box_rect,
        if is_pinned { ACCENT_CYAN } else { BORDER_GLASS },
        8,
    );
    painter.text(
        Pos2::new(box_rect.min.x + 10.0, box_rect.min.y + 8.0),
        Align2::LEFT_TOP,
        info,
        FontId::monospace(10.6),
        TEXT_PRIMARY,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_particle_probe_3d(
    painter: &egui::Painter,
    rect: Rect,
    cam: &Camera3D,
    vp_w: f32,
    vp_h: f32,
    world: &ContinuumWorld3D,
    hover_idx: Option<usize>,
    pinned_idx: Option<usize>,
) {
    let valid_pinned = pinned_idx.filter(|&i| i < world.len());
    let (i, is_pinned) = if let Some(pi) = valid_pinned {
        (pi, true)
    } else if let Some(hi) = hover_idx.filter(|&k| k < world.len()) {
        (hi, false)
    } else {
        return;
    };

    if is_pinned && world.pos[i].is_finite() {
        if let Some((sx, sy, _, _)) = cam.project(world.pos[i], vp_w, vp_h) {
            let cp = Pos2::new(rect.min.x + sx, rect.min.y + sy);
            if rect.contains(cp) {
                painter.circle_stroke(cp, 8.5, Stroke::new(1.8_f32, ACCENT_VIOLET));
                painter.circle_stroke(cp, 4.0, Stroke::new(1.2_f32, Color32::WHITE));
            }
        }
    }

    let props = world.mat[i].props();
    let temp = world.temp[i];
    let dmg = world.damage[i];
    let eps_p = world.plastic_strain[i];
    let det = world.det_state[i];
    let spd_kms = world.vel[i].length() * 10.0;
    let mach = spd_kms / props.sound_speed_kms().max(0.05);
    let comp_ratio = world.rho[i] / world.rho0[i].max(1e-4);
    let melt_pct = (temp / props.melt_temp.max(50.0)) * 100.0;
    let phase = if det == 2 {
        "DETONATION GAS (JWL)"
    } else if det == 1 {
        "ARMED / BURNING FUZE"
    } else if temp >= props.melt_temp {
        "MOLTEN FLUID"
    } else if dmg >= 0.85 {
        "SPALLED FRAGMENT"
    } else if dmg > 0.15 {
        "CRACKING"
    } else if eps_p > 0.015 {
        "PLASTIC SOLID"
    } else {
        "ELASTIC SOLID"
    };

    let p = world.pos[i];
    let tag = if is_pinned { "[3D PIN · I]" } else { "3D PROBE (I:Pin)" };
    let info = format!(
        "{} #{} B{}: {} [{}] ({:+.1},{:+.1},{:+.1})\nSpeed: {:5.2} km/s (M{:4.2}) | P: {:+6.2} GPa | σ_eq: {:5.2} GPa\nTemp: {:5.0} K ({:3.0}% Tm) | ρ/ρ₀: {:.3} | εp: {:.3} | Dmg: {:3.0}%",
        tag,
        i,
        world.body_id[i],
        props.short_name,
        phase,
        p.x,
        p.y,
        p.z,
        spd_kms,
        mach,
        world.net_pressure[i] * 100.0,
        world.von_mises_gpa(i),
        temp,
        melt_pct,
        comp_ratio,
        eps_p,
        dmg * 100.0,
    );

    let box_rect = Rect::from_min_size(
        Pos2::new(rect.min.x + 100.0, rect.max.y - 108.0),
        EguiVec2::new(535.0, 62.0),
    );
    draw_glass_panel(
        painter,
        box_rect,
        if is_pinned { ACCENT_VIOLET } else { BORDER_GLASS },
        8,
    );
    painter.text(
        Pos2::new(box_rect.min.x + 10.0, box_rect.min.y + 8.0),
        Align2::LEFT_TOP,
        info,
        FontId::monospace(10.5),
        TEXT_PRIMARY,
    );
}

fn draw_telemetry_hud(
    painter: &egui::Painter,
    rect: Rect,
    hist: &[TelemetrySample],
    detonated_count: usize,
) {
    let w = 316.0;
    let h = 122.0;
    let panel = Rect::from_min_size(
        Pos2::new(rect.max.x - w - 14.0, rect.max.y - h - 12.0),
        EguiVec2::new(w, h),
    );
    draw_glass_panel(painter, panel, BORDER_GLASS, 8);

    let latest = hist.last().copied().unwrap_or_default();
    let e_init = hist
        .first()
        .map(|s| (s.kinetic_energy + s.internal_energy + s.elastic_energy).max(1e-6))
        .unwrap_or(1e-6);
    let e_cur = latest.kinetic_energy + latest.internal_energy + latest.elastic_energy;
    let max_e = hist
        .iter()
        .map(|s| (s.kinetic_energy + s.internal_energy + s.elastic_energy).max(1e-5))
        .fold(1e-5f32, f32::max);
    let max_p = hist
        .iter()
        .map(|s| s.peak_pressure_gpa)
        .fold(5.0f32, f32::max);

    painter.text(
        Pos2::new(panel.min.x + 8.0, panel.min.y + 6.0),
        Align2::LEFT_TOP,
        format!(
            "P:{:5.1}GPa | vmax:{:4.2}km/s | Spall:{:3.0}% | Det:{}",
            latest.peak_pressure_gpa,
            latest.max_speed_kms,
            latest.fractured_frac * 100.0,
            detonated_count,
        ),
        FontId::monospace(9.8),
        Color32::from_rgb(195, 215, 238),
    );
    painter.text(
        Pos2::new(panel.min.x + 8.0, panel.min.y + 20.0),
        Align2::LEFT_TOP,
        format!(
            "Cyan:KE  Org:IntE  Pink:P  (E/E0:{:.2}x | |p|:{:.1})",
            e_cur / e_init,
            latest.momentum.length()
        ),
        FontId::monospace(9.3),
        Color32::from_rgb(145, 165, 188),
    );

    let plot = Rect::from_min_max(
        Pos2::new(panel.min.x + 8.0, panel.min.y + 37.0),
        Pos2::new(panel.max.x - 8.0, panel.max.y - 8.0),
    );
    painter.rect_filled(plot, CornerRadius::same(3), Color32::from_rgb(8, 11, 16));

    let n = hist.len();
    let to_pt = |idx: usize, val_norm: f32| -> Pos2 {
        let x = plot.min.x + (idx as f32 / (n - 1).max(1) as f32) * plot.width();
        let y = plot.max.y - val_norm.clamp(0.0, 1.0) * plot.height();
        Pos2::new(x, y)
    };

    let ke_pts: Vec<Pos2> = hist
        .iter()
        .enumerate()
        .map(|(i, s)| to_pt(i, s.kinetic_energy / max_e))
        .collect();
    let ie_pts: Vec<Pos2> = hist
        .iter()
        .enumerate()
        .map(|(i, s)| to_pt(i, s.internal_energy / max_e))
        .collect();
    let p_pts: Vec<Pos2> = hist
        .iter()
        .enumerate()
        .map(|(i, s)| to_pt(i, s.peak_pressure_gpa / max_p))
        .collect();

    painter.add(egui::Shape::line(
        ke_pts,
        Stroke::new(1.6_f32, Color32::from_rgb(70, 210, 255)),
    ));
    painter.add(egui::Shape::line(
        ie_pts,
        Stroke::new(1.6_f32, Color32::from_rgb(255, 155, 55)),
    ));
    painter.add(egui::Shape::line(
        p_pts,
        Stroke::new(1.3_f32, Color32::from_rgb(255, 85, 175)),
    ));
}

fn configure_dark_theme(ctx: &egui::Context) {
    configure_modern_theme(ctx);
}

#[cfg(not(target_arch = "wasm32"))]
fn run_headless_benchmark() {
    println!("=== Rusted Space Simulation (rssim) — Vulkan GPU & Continuum Elasto-Plastic Verification ===");
    let mut vk_opt = VulkanPhysicsEngine::new().ok();
    if let Some(vk) = &vk_opt {
        println!(
            "Active Vulkan Compute Device: {} (Unified Memory: {})",
            vk.device_name, vk.is_unified_mem
        );
    } else {
        println!("Vulkan Compute unavailable — running CPU Rayon fallback");
    }

    for preset in [
        ScenarioPreset::HeatVsRhaArmor,
        ScenarioPreset::ApfsdsVsKontakt5Era,
        ScenarioPreset::EfpVsSpacedArmor,
        ScenarioPreset::ApheTankAmmoRack,
        ScenarioPreset::LowSpeedPlasticRicochet,
        ScenarioPreset::PlanetaryImpact,
    ] {
        let mut world = scenarios::build_scenario(preset, SimResolution::Balanced.dx());
        let t0 = Instant::now();
        let total_steps = 540usize;
        let batch = 12usize;
        let mut max_shock_gpa = 0.0f32;

        if let Some(vk) = &mut vk_opt {
            for _ in 0..(total_steps / batch) {
                let dt = world.compute_cfl_dt();
                vk.step_batch(&mut world, batch, dt);
                for &p in &world.sph_pressure {
                    max_shock_gpa = max_shock_gpa.max(p * 100.0);
                }
            }
        } else {
            for _ in 0..total_steps {
                let dt = world.compute_cfl_dt();
                world.step(dt);
                for &p in &world.sph_pressure {
                    max_shock_gpa = max_shock_gpa.max(p * 100.0);
                }
            }
        }

        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let has_nan = world
            .pos
            .iter()
            .any(|v| v.x.is_nan() || v.y.is_nan() || v.x.is_infinite() || v.y.is_infinite());
        assert!(!has_nan, "NaN detected in preset {:?}", preset);
        println!(
            "{:<50} | {:>5} pts | {:>4} spall | {:>4} det | {:>4} melt | Peak P = {:>5.1} GPa | {:.3} ms/step",
            preset.title(),
            world.len(),
            world.fractured_count,
            world.detonated_count,
            world.melted_count,
            max_shock_gpa,
            elapsed_ms / total_steps as f64
        );
    }

    // Also benchmark parallel pixelated crumb rasterizer across normal & extreme zoom on active HEAT impact!
    let mut bench_world = scenarios::build_scenario(
        ScenarioPreset::HeatVsRhaArmor,
        SimResolution::Balanced.dx(),
    );
    if let Some(vk) = &mut vk_opt {
        for _ in 0..20 {
            let dt = bench_world.compute_cfl_dt();
            vk.step_batch(&mut bench_world, 12, dt);
        }
    }
    let mut canvas = PixelCanvas::new();
    for &(z, label) in &[(12.5f32, "12.5x normal"), (65.0f32, "65x closeup"), (150.0f32, "150x microscope")] {
        let cam = Camera2D {
            center: Vec2::new(4.0, 0.0),
            zoom: z,
        };
        canvas.render(&bench_world, &cam, 1440, 900, VisMode::MaterialThermal, false);
        let tr = Instant::now();
        for _ in 0..10 {
            canvas.render(&bench_world, &cam, 1440, 900, VisMode::MaterialThermal, false);
        }
        let r_ms = tr.elapsed().as_secs_f64() * 100.0;
        println!(
            "Pixelated Crumb Rasterizer (1440x900 @ {:<16}): {:.2} ms/frame",
            label, r_ms
        );
    }

    // Also benchmark 3D Volumetric Vulkan GPU Continuum Solver + 3D Shaded Renderer!
    println!("--- 3D Volumetric Continuum Vulkan GPU & Shaded Rasterizer Verification ---");
    let mut vk3_opt = VulkanPhysicsEngine3D::new().ok();
    if let Some(vk3) = &vk3_opt {
        println!(
            "Active 3D Vulkan Compute Device: {} (Unified Memory: {})",
            vk3.device_name, vk3.is_unified_mem
        );
    }
    for preset in [ScenarioPreset::HeatVsRhaArmor, ScenarioPreset::PlanetaryImpact] {
        let scene = preset_to_scene(preset);
        let mut w3 = build_world_3d_from_scene(&scene, SimResolution::Balanced.dx_3d());
        let t0 = Instant::now();
        let total_steps = 120usize;
        let batch = 8usize;
        let mut max_p_gpa = 0.0f32;
        if let Some(vk3) = &mut vk3_opt {
            for _ in 0..(total_steps / batch) {
                let dt = w3.compute_cfl_dt();
                vk3.step_batch(&mut w3, batch, dt);
                for &p in &w3.sph_pressure {
                    max_p_gpa = max_p_gpa.max(p * 100.0);
                }
            }
        } else {
            for _ in 0..total_steps {
                let dt = w3.compute_cfl_dt();
                w3.step(dt);
                for &p in &w3.sph_pressure {
                    max_p_gpa = max_p_gpa.max(p * 100.0);
                }
            }
        }
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(
            w3.pos.iter().all(|v| v.is_finite()),
            "NaN detected in 3D preset {:?}",
            preset
        );
        println!(
            "[3D] {:<45} | {:>5} pts | {:>4} spall | {:>4} det | Peak P = {:>5.1} GPa | {:.3} ms/step",
            preset.title(),
            w3.len(),
            w3.fractured_count,
            w3.detonated_count,
            max_p_gpa,
            elapsed_ms / total_steps as f64
        );
        if preset == ScenarioPreset::HeatVsRhaArmor {
            let mut cam3 = Camera3D::default();
            cam3.fit_world(&w3);
            let mut c3 = PixelCanvas3D::new();
            let opts = Render3DOpts {
                vis_mode: VisMode::MaterialThermal,
                show_starfield: true,
                show_grid: true,
                cutaway_enabled: true,
                cutaway_z: 0.0,
            };
            c3.render(&w3, &cam3, 1280, 720, opts);
            let tr = Instant::now();
            for _ in 0..10 {
                c3.render(&w3, &cam3, 1280, 720, opts);
            }
            println!(
                "3D Shaded Cutaway Rasterizer (1280x720, {} pts): {:.2} ms/frame",
                w3.len(),
                tr.elapsed().as_secs_f64() * 100.0
            );
        }
    }
    println!("All 2D & 3D Vulkan GPU continuum elasto-plastic & reactive detonation invariants verified cleanly.");
}

#[cfg(not(target_arch = "wasm32"))]
fn print_help() {
    println!(
        "Rusted Space Simulation (rssim) v1.1.0
2D & 3D Vulkan GPU / WebGPU Continuum Elasto-Plastic, Reactive Detonation & Planetary Hydrocode
(Mie-Gruneisen + JWL EOS + CSPM Renormalization + Johnson-Cook Viscoplasticity + 2D/3D LDS Self-Gravity)

USAGE:
    rssim            Launch interactive 2D/3D Vulkan GPU simulator, Blueprint CAD & Ballistic Lab GUI
    rssim --bench    Run headless 2D & 3D Vulkan GPU shock-physics, warhead & rasterizer benchmark
    rssim --help     Show this help message

KEY CAPABILITIES & INSTRUMENTATION:
    • True 3D Mode (F3): Full 3D continuum SPH, 3x3 Cauchy stress & Jaumann spin, 16x16x16 3D LDS self-gravity, revolved 3D warheads, Z-cutaway slice & Blinn-Phong 3D renderer
    • Zero-Lag Baked Movable Playback & Video/HTML Export: Bake 2D/3D frames offline, freely orbit/pan/zoom/cutaway with zero physics lag, or export H.264 MP4, .rplay, & standalone Movable HTML5
    • 34 Continuum Materials (Metals, Ceramics, Polymers, Water, Octol, Thermite, Attractor & Repulsor)
    • Vulkan 1.2 SPIR-V & WebGPU WGSL Compute Pipelines (131K 2D/3D spatial hash, GPU-resident LDS self-gravity, HOST_CACHED DMA)
    • Live Physics Tools: Matter Brush, Void Eraser, Thermal Laser, Gravity Vortex, Shock Blast, Detonate (Q/B/E/L/G/X/D)
    • Orbital N-Body Trajectory Preview & 19 Presets (HEAT, EFP, ERA, APHE, HE-Frag, Attractor-Repulsor, Europa)
    • GIF89a Recorder, Remnant Cluster Analyzer, Caliper RHAe Analyzer (M), Witness Gauges & CSV/PNG (F12)"
    );
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return Ok(());
    }
    if args.iter().any(|a| a == "--bench") {
        run_headless_benchmark();
        return Ok(());
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_app_id("rssim")
        .with_title("Rusted Space Simulation (rssim) — Continuum Impact & Shock Physics")
        .with_inner_size([1520.0, 920.0])
        .with_min_inner_size([1024.0, 640.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../packaging/rssim.png")) {
        viewport = viewport.with_icon(icon);
    }

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Rusted Space Simulation",
        native_options,
        Box::new(|cc| Ok(Box::new(RustedSpaceSimApp::new(cc)))),
    )
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub async fn start_web() {
    use wasm_bindgen::JsCast;

    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let Some(elem) = document.get_element_by_id("rssim_canvas") else {
        return;
    };
    let Ok(canvas) = elem.dyn_into::<web_sys::HtmlCanvasElement>() else {
        return;
    };

    let search = window.location().search().unwrap_or_default();
    let backends = if search.contains("backend=webgl") {
        eframe::wgpu::Backends::GL
    } else if search.contains("backend=webgpu") {
        eframe::wgpu::Backends::BROWSER_WEBGPU
    } else {
        eframe::wgpu::Backends::BROWSER_WEBGPU | eframe::wgpu::Backends::GL
    };

    let web_options = eframe::WebOptions {
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            wgpu_setup: eframe::egui_wgpu::WgpuSetup::CreateNew(
                eframe::egui_wgpu::WgpuSetupCreateNew {
                    instance_descriptor: eframe::wgpu::InstanceDescriptor {
                        backends,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ),
            ..Default::default()
        },
        ..Default::default()
    };

    let res = eframe::WebRunner::new()
        .start(
            canvas,
            web_options,
            Box::new(|cc| Ok(Box::new(RustedSpaceSimApp::new(cc)))),
        )
        .await;

    if let Some(loader) = document.get_element_by_id("rssim_loading") {
        match res {
            Ok(()) => loader.remove(),
            Err(e) => {
                loader.set_inner_html(&format!(
                    "<div style='color:#ff6b6b;font-family:monospace;padding:24px'>Failed to start WebGPU/WebGL2 renderer: {:?}</div>",
                    e
                ));
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {}
