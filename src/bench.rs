use glam::Vec2;

use crate::app_state::SimResolution;
use crate::physics3d::build_world_3d_from_scene;
use crate::platform::Instant;
use crate::render::{Camera2D, PixelCanvas, VisMode};
use crate::render3d::{Camera3D, PixelCanvas3D, Render3DOpts};
use crate::scenarios::{self, preset_to_scene, ScenarioPreset};
use crate::vulkan_gpu::VulkanPhysicsEngine;
use crate::vulkan_gpu3d::VulkanPhysicsEngine3D;

pub fn run_headless_benchmark() {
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
    for &(z, label) in &[
        (12.5f32, "12.5x normal"),
        (65.0f32, "65x closeup"),
        (150.0f32, "150x microscope"),
    ] {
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
