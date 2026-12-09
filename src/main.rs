#![cfg_attr(all(not(debug_assertions), not(test)), windows_subsystem = "windows")]

mod analysis;
mod app_state;
mod bake;
mod bench;
mod blueprint;
mod color;
mod materials;
mod par;
mod physics;
mod physics3d;
mod platform;
mod render;
mod render3d;
mod scenarios;
mod scene;
mod vulkan_gpu;
mod vulkan_gpu3d;

use std::sync::Mutex;

use tauri::{ipc::Response, Manager, State};

use crate::app_state::{
    AppState, CadOp, CatalogDto, FullStateDto, ProjectileDto, SelectionDto, SettingsPatch,
    SimDimension, TargetDto,
};

type SharedState = Mutex<AppState>;

fn lock_state<'a>(state: &'a State<'_, SharedState>) -> std::sync::MutexGuard<'a, AppState> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

#[tauri::command]
fn get_catalog(state: State<'_, SharedState>) -> CatalogDto {
    lock_state(&state).catalog()
}

#[tauri::command]
fn get_state(state: State<'_, SharedState>) -> FullStateDto {
    lock_state(&state).full_state()
}

#[tauri::command]
fn tick_frame(state: State<'_, SharedState>, width: usize, height: usize, force: bool) -> Response {
    let bytes = lock_state(&state).tick_frame(width, height, force);
    Response::new(bytes)
}

#[tauri::command]
fn update_settings(state: State<'_, SharedState>, patch: SettingsPatch) -> FullStateDto {
    let mut app = lock_state(&state);
    app.update_settings(patch);
    app.full_state()
}

#[tauri::command]
fn set_sim_dimension(state: State<'_, SharedState>, dim: SimDimension) -> FullStateDto {
    let mut app = lock_state(&state);
    app.set_sim_dimension(dim);
    app.full_state()
}

#[tauri::command]
fn apply_view_preset_3d(state: State<'_, SharedState>, idx: usize) {
    lock_state(&state).apply_view_preset_3d(idx);
}

#[tauri::command]
fn load_preset(state: State<'_, SharedState>, idx: usize) -> FullStateDto {
    let mut app = lock_state(&state);
    app.load_preset(idx);
    app.full_state()
}

#[tauri::command]
fn transport(state: State<'_, SharedState>, action: String) -> FullStateDto {
    let mut app = lock_state(&state);
    app.transport(&action);
    app.full_state()
}

#[tauri::command]
fn scrub_timeline(state: State<'_, SharedState>, idx: usize) {
    lock_state(&state).scrub_timeline(idx);
}

#[tauri::command]
fn step_timeline(state: State<'_, SharedState>, delta: i32) {
    lock_state(&state).step_timeline(delta);
}

#[tauri::command]
fn scrub_baked(state: State<'_, SharedState>, idx: usize) {
    lock_state(&state).scrub_baked(idx);
}

#[tauri::command]
fn save_scene(state: State<'_, SharedState>, name: String) -> FullStateDto {
    let mut app = lock_state(&state);
    app.save_scene(&name);
    app.full_state()
}

#[tauri::command]
fn load_saved_scene(state: State<'_, SharedState>, idx: usize) -> FullStateDto {
    let mut app = lock_state(&state);
    app.load_saved_scene(idx);
    app.full_state()
}

#[tauri::command]
fn load_saved_rplay(state: State<'_, SharedState>, idx: usize) -> FullStateDto {
    let mut app = lock_state(&state);
    app.load_saved_rplay(idx);
    app.full_state()
}

#[tauri::command]
fn select_object(state: State<'_, SharedState>, sel: Option<SelectionDto>) -> FullStateDto {
    let mut app = lock_state(&state);
    app.select_object(sel);
    app.full_state()
}

#[tauri::command]
fn update_target_template(state: State<'_, SharedState>, dto: TargetDto) -> FullStateDto {
    let mut app = lock_state(&state);
    app.update_target_template(dto);
    app.full_state()
}

#[tauri::command]
fn add_target_from_template(state: State<'_, SharedState>) -> FullStateDto {
    let mut app = lock_state(&state);
    app.add_target_from_template();
    app.full_state()
}

#[tauri::command]
fn update_scene_target(state: State<'_, SharedState>, idx: usize, dto: TargetDto) -> FullStateDto {
    let mut app = lock_state(&state);
    app.update_scene_target(idx, dto);
    app.full_state()
}

#[tauri::command]
fn duplicate_target(state: State<'_, SharedState>, idx: usize) -> FullStateDto {
    let mut app = lock_state(&state);
    app.duplicate_target(idx);
    app.full_state()
}

#[tauri::command]
fn delete_target(state: State<'_, SharedState>, idx: usize) -> FullStateDto {
    let mut app = lock_state(&state);
    app.delete_target(idx);
    app.full_state()
}

#[tauri::command]
fn update_proj_template(state: State<'_, SharedState>, dto: ProjectileDto) -> FullStateDto {
    let mut app = lock_state(&state);
    app.update_proj_template(dto);
    app.full_state()
}

#[tauri::command]
fn add_proj_from_template(state: State<'_, SharedState>) -> FullStateDto {
    let mut app = lock_state(&state);
    app.add_proj_from_template();
    app.full_state()
}

#[tauri::command]
fn update_scene_proj(state: State<'_, SharedState>, idx: usize, dto: ProjectileDto) -> FullStateDto {
    let mut app = lock_state(&state);
    app.update_scene_proj(idx, dto);
    app.full_state()
}

#[tauri::command]
fn delete_proj(state: State<'_, SharedState>, idx: usize) -> FullStateDto {
    let mut app = lock_state(&state);
    app.delete_proj(idx);
    app.full_state()
}

#[tauri::command]
fn set_orbit_velocity(
    state: State<'_, SharedState>,
    is_proj: bool,
    idx: usize,
    retrograde: bool,
    factor: f32,
) -> FullStateDto {
    let mut app = lock_state(&state);
    app.set_orbit_velocity(is_proj, idx, retrograde, factor);
    app.full_state()
}

#[tauri::command]
fn cad_grid(state: State<'_, SharedState>, kind: String) -> Response {
    Response::new(lock_state(&state).cad_grid(&kind))
}

#[tauri::command]
fn cad_pick(state: State<'_, SharedState>, kind: String, x: i32, y: i32) -> Option<u8> {
    lock_state(&state).cad_pick(&kind, x, y)
}

#[tauri::command]
fn cad_op(state: State<'_, SharedState>, kind: String, op: CadOp) -> FullStateDto {
    let mut app = lock_state(&state);
    app.cad_op(&kind, op);
    app.full_state()
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn pointer_down(
    state: State<'_, SharedState>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    button: u8,
    shift: bool,
    alt: bool,
) {
    lock_state(&state).pointer_down(x, y, w, h, button, shift, alt);
}

#[tauri::command]
fn pointer_move(state: State<'_, SharedState>, x: f32, y: f32, w: f32, h: f32, shift: bool) {
    lock_state(&state).pointer_move(x, y, w, h, shift);
}

#[tauri::command]
fn pointer_up(state: State<'_, SharedState>, x: f32, y: f32, w: f32, h: f32) {
    lock_state(&state).pointer_up(x, y, w, h);
}

#[tauri::command]
fn pointer_leave(state: State<'_, SharedState>) {
    lock_state(&state).pointer_leave();
}

#[tauri::command]
fn wheel_zoom(state: State<'_, SharedState>, x: f32, y: f32, w: f32, h: f32, delta_y: f32) {
    lock_state(&state).wheel_zoom(x, y, w, h, delta_y);
}

fn print_help() {
    println!(
        "Rusted Space Simulation (rssim) v1.2.2
2D & 3D Vulkan GPU Continuum Elasto-Plastic, Reactive Detonation & Planetary Hydrocode
(Mie-Gruneisen + JWL EOS + CSPM Renormalization + Johnson-Cook Viscoplasticity + 2D/3D LDS Self-Gravity)

USAGE:
    rssim            Launch interactive 2D/3D Vulkan GPU simulator with Liquid Glass Tauri UI
    rssim --bench    Run headless 2D & 3D Vulkan GPU shock-physics, warhead & rasterizer benchmark
    rssim --help     Show this help message

KEY CAPABILITIES & INSTRUMENTATION:
    • True 3D Mode (F3): Full 3D continuum SPH, 3x3 Cauchy stress & Jaumann spin, 16x16x16 3D LDS self-gravity, revolved 3D warheads, Z-cutaway slice & Blinn-Phong 3D renderer
    • Zero-Lag Baked Movable Playback & Video/HTML Export: Bake 2D/3D frames offline, freely orbit/pan/zoom/cutaway with zero physics lag, or export H.264 MP4, .rplay, & standalone Movable HTML5
    • 34 Continuum Materials (Metals, Ceramics, Polymers, Water, Octol, Thermite, Attractor & Repulsor)
    • Vulkan 1.2 SPIR-V Compute Pipelines (131K 2D/3D spatial hash, GPU-resident LDS self-gravity, HOST_CACHED DMA)
    • Live Physics Tools: Matter Brush, Void Eraser, Thermal Laser, Gravity Vortex, Shock Blast, Detonate (Q/B/E/L/G/X/D)
    • Orbital N-Body Trajectory Preview & 19 Presets (HEAT, EFP, ERA, APHE, HE-Frag, Attractor-Repulsor, Europa)
    • Pixel Blueprint CAD, GIF89a Recorder, Remnant Cluster Analyzer, Caliper RHAe Analyzer (M), Witness Gauges & CSV/PNG (F12)"
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return;
    }
    if args.iter().any(|a| a == "--bench") {
        bench::run_headless_benchmark();
        return;
    }

    tauri::Builder::default()
        .manage(Mutex::new(AppState::new()))
        .setup(|app| {
            app.set_theme(Some(tauri::Theme::Dark));
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_theme(Some(tauri::Theme::Dark));
                if let Ok(icon) = tauri::image::Image::from_bytes(include_bytes!("../packaging/rssim.png")) {
                    let _ = win.set_icon(icon);
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_catalog,
            get_state,
            tick_frame,
            update_settings,
            set_sim_dimension,
            apply_view_preset_3d,
            load_preset,
            transport,
            scrub_timeline,
            step_timeline,
            scrub_baked,
            save_scene,
            load_saved_scene,
            load_saved_rplay,
            select_object,
            update_target_template,
            add_target_from_template,
            update_scene_target,
            duplicate_target,
            delete_target,
            update_proj_template,
            add_proj_from_template,
            update_scene_proj,
            delete_proj,
            set_orbit_velocity,
            cad_grid,
            cad_pick,
            cad_op,
            pointer_down,
            pointer_move,
            pointer_up,
            pointer_leave,
            wheel_zoom,
        ])
        .run(tauri::generate_context!())
        .expect("Failed to launch Rusted Space Simulation Tauri window");
}
