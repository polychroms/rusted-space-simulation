# Rusted Space Simulation (`rssim`)

2D & 3D Vulkan 1.2 GPU, WebGPU/WASM, and Rayon CPU continuum shock, armor penetration, reactive detonation, and self-gravitating planetary collision simulator written in Rust.

## Key Capabilities (`v1.1.0`)

- **Offline Pre-Render Baking, Zero-Lag Movable Area & MP4 / HTML5 Export (`v1.1.0`)**: Pre-bake 2D or 3D physics simulations once via a non-blocking Vulkan GPU / Rayon CPU baker (`BakeJob` in [`bake.rs`](src/bake.rs)), then scrub, play/pause, speed-scale (`0.25x`–`2x`), pan/zoom (2D), and 360° orbit/pan/zoom/Z-cutaway (3D) at 60+ FPS with zero live physics processing. Export camera-matched **H.264/MPEG-4 `.mp4` videos** (`720p` / `1080p` / `Viewport` at `24` / `30` / `60` FPS via `ffmpeg`), compact binary **`.rplay` movable caches**, or self-contained **offline interactive `.html` movable viewers** (`captures/`).
- **True 3D Volumetric Continuum Mode (`v1.0.0`)**: Instant `2D | 3D` studio switch (`F3`) backed by a dedicated 3D continuum elasto-plastic & reactive detonation hydrocode ([`physics3d.rs`](src/physics3d.rs)): 3D Wendland C2 SPH kernel, 131K 3D spatial hash, full 3×3 symmetric Cauchy stress with 3D Jaumann spin, J2 Johnson-Cook & Drucker-Prager plasticity, Mie-Grüneisen / Tillotson / JWL EOS, 16×16×16 signed 3D LDS self-gravity with hydrostatic equilibration, and 6 dedicated Vulkan 1.2 / WebGPU WGSL 3D compute shaders.
- **3D Volumetric Lifting, Cutaway & Orbit Renderer (`v1.0.0`)**: Automatically lifts all 19 built-in scenarios and custom blueprints into true 3D geometry — revolving shaped-charge warheads (`HEAT`, `Tandem HEAT`, `EFP`, `APHE`, `HESH`, `Octol HE-Frag`) into axisymmetric 3D cones/casings, spheres/planets into 3D layered globes, and armor stacks into thick 3D slabs. Rendered via parallel Z-buffered Blinn-Phong 3D sphere shading ([`render3d.rs`](src/render3d.rs)) with interactive orbit/pan/zoom camera, quick view presets (`Iso`, `Front`, `Top`, `Side`, `Cutaway`), interactive **Z-Cutaway cross-section slice plane**, depth-tested 3D FBM fireballs, 3D spherical starfield, 3D orientation triad, 3D live tools (`Brush`, `Erase`, `Laser`, `Gravity`, `Blast`, `Detonate`), and 3D ray-picked Particle Inspector (`I`).
- **WebAssembly & WebGPU / WebGL2 Browser Support (`v1.0.0`)**: Compiles all 2D & 3D GLSL compute shaders to WGSL via `naga` at build time ([`build.rs`](build.rs)), enabling browser execution via async `wgpu` compute ([`webgpu_gpu.rs`](src/webgpu_gpu.rs), [`webgpu_gpu3d.rs`](src/webgpu_gpu3d.rs)) with automatic WebGL2 + WASM CPU fallback and Nginx Docker deployment ([`web/`](web/)).
- **Shaped-Charge Penetration & Explosion Physics**: High-confinement `HEAT` copper cone liner collapse and hypervelocity adiabatic thermal-shear plugging (`hydro_shear` across CPU + GPU) for deep RHA armor cratering, paired with bilinear additive HDR fireball plasma over dark turbulent smoke and bright spark streaks.
- **Attractor & Repulsor Gravity Materials**: Dedicated `Attractor` (`+3.5×` cyan core) and `Repulsor` (`-3.5×` violet anti-gravity field) continuum materials with momentum-conserving signed gravity grids (2D 32×32 + 3D 16×16×16 across CPU + Vulkan + WebGPU + predictor parity), automatic gravity activation, and same-sign internal cohesion.
- **Exact Swept Orbital & Ballistic Impact Predictor**: Multi-node extended-body mass quadrature with dynamic spatial softening parity, adaptive symplectic Velocity-Verlet integration, exact shape-vs-shape swept collision up to `100 km/s`, surface-accurate contact markers, and translucent ghost silhouettes at impact.
- **Modern Obsidian Glass Studio UI**: Dedicated [`ui_theme.rs`](src/ui_theme.rs) design system with obsidian canvas hierarchy, frosted-glass floating dock & HUD cards, segmented top workspace rail & status strip, interactive Empty-Space Welcome launcher, categorized 2-column Scenario Browser, and keycap shortcut reference.
- **34 Calibrated Continuum Materials**: Metals (`Tungsten`, `RHA`, `HHA`, `Mild Steel`, `Depleted Uranium`, `Copper`, `Gold`, `Aluminum`, `Titanium`, `Magnesium`, `Lead`), Ceramics/Minerals (`Boron Carbide`, `Silicon Carbide`, `Tungsten Carbide`, `Armor Glass`, `Concrete`, `Granite`, `Basalt Rock`, `Planetary Fe-Ni`, `Water Ice`, `Liquid Water`), Polymers/NERA (`Aramid`, `UHMWPE`, `Rubber`, `Textolite`), Reactive Energetics (`Comp-B`, `Octol`, `C4`, `Cast TNT`, condensed exothermic `Thermite`, `Piezo Impact Fuze`, `Base Delay Fuze`), and Gravity & Space (`Attractor`, `Repulsor`).
- **Live Interactive Physics Tools (`Q / B / E / L / G / X / D`)**: Matter Brush, Void Eraser, Thermal Ablation Laser, Gravity Vortex / Repulsor, Shock Blast, and Command-Detonate (`D`) across both 2D and 3D modes, plus Camera Tracking (`Free`, `Fastest Core`, `System CoM`) and `Auto Bullet-Time`.
- **Studio Workspace & 19 Built-In Scenarios**: Categorized library (`HEAT`, `APFSDS`, `Tandem HEAT`, `EFP`, `APHE`, `HESH`, `Chobham NERA`, `Bunker-Buster`, `Roche-Limit Ring Disruption`, `Binary Proto-Planet Merger`, `Europa Ocean-Moon Hyper-Impact`, `Planetary Impact`, `Icy Comet`, `Whipple Shield`, `Sub-Hydrodynamic Plastic Dent`, `Octol HE-Frag Shell`, `Attractor-Repulsor Orbital Slingshot`, `Empty Space`), Blueprint CAD (`.rsim`), and `.rscene` persistence.
- **Laboratory Analysis & Exports**: Line-of-Sight Caliper RHAe analyzer (`M`), Hover & Pinned Continuum Particle Probe (`I`), Lagrangian Witness Gauges & oscilloscope (`Alt+Click`), Connected-Component Remnant Cluster & Escape Analyzer, lossless PNG (`F12`), telemetry CSV, and native pure-Rust animated GIF89a capture (`Record GIF` / `Replay GIF`).

## Quick Install (Linux x86_64)

Download and run the installer from release `v1.1.0` to fetch release files from GitHub into your user `~/bin` directory (and desktop application menu):

```bash
curl -fsSL https://github.com/polychroms/rusted-space-simulation/releases/download/v1.1.0/install.sh | bash
```

Or run `Rusted_Space_Simulation-1.1.0-x86_64.AppImage` directly from [GitHub Releases](https://github.com/polychroms/rusted-space-simulation/releases) or [GitLab Releases](https://gitlab.com/polychroms/rssim/-/releases):

```bash
chmod +x Rusted_Space_Simulation-1.1.0-x86_64.AppImage
./Rusted_Space_Simulation-1.1.0-x86_64.AppImage
```

Installer options:
- `INSTALL_DIR=/custom/bin ./install.sh` or `./install.sh --dir /custom/bin` installs to a custom bin directory.
- `./install.sh --from-source` downloads the `v1.1.0` source archive from GitHub and compiles with `cargo build --release`.

## Windows x86_64 Standalone App

Download `rssim.exe` or `rssim-v1.1.0-x86_64-windows.zip` from [GitHub Releases](https://github.com/polychroms/rusted-space-simulation/releases) or [GitLab Releases](https://gitlab.com/polychroms/rssim/-/releases) and double-click `rssim.exe`. No installer or Visual C++ Redistributable is required (static CRT, Vulkan 1.2 compute with automatic CPU fallback). Saved blueprints, scenes, and captures live in `%LOCALAPPDATA%\rssim\`.

## Building from Source

Dependencies:
- Rust toolchain (`cargo`, `rustc`)
- `glslc` (from `shaderc` / Vulkan SDK) for `build.rs` SPIR-V & WGSL shader compilation
- Vulkan runtime loader and GPU Vulkan 1.2 driver

```bash
cargo build --release
cargo test --release
./target/release/rssim --bench
```
