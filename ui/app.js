import { CadViewport } from "./cad.js";
import { drawGaugeOscilloscope, drawTelemetrySparkline, drawViewportOverlays } from "./overlays.js";

const invoke = window.__TAURI__.core.invoke;
const $ = (id) => document.getElementById(id);
const textDec = new TextDecoder();

const TOOLS = [
  { id: "interact", label: "Interact", key: "Q" },
  { id: "brush", label: "Brush", key: "B" },
  { id: "erase", label: "Erase", key: "E" },
  { id: "laser", label: "Laser", key: "L" },
  { id: "gravity", label: "Gravity", key: "G" },
  { id: "blast", label: "Blast", key: "X" },
];

const CAD_TOOLS = [
  ["brush", "Brush"],
  ["eraser", "Erase"],
  ["line", "Line"],
  ["rect", "Rect"],
  ["ellipse", "Ellipse"],
  ["wedge", "Wedge"],
  ["fill", "Fill"],
  ["pick", "Pick"],
];

let catalog = null;
let state = null;
let lastRenderedRev = -1;
let lastMeta = null;
let forceNextFrame = true;
let drawerOpen = true;
let scenCatFilter = 0;
let cadCatFilter = -1;
let cadDeploySpeed = 0.35;
let cadDeployAngle = 0;
let sceneSaveName = "Custom_Armor_Range";
let matByIdx = new Map();
let imgDataCache = null;
let pendingMove = null;
let simDragging = false;
let loopRunning = false;
let idleTimer = null;
let lastOvSig = "";
const probeNodes = [0, 1].map((i) => {
  const root = $(`probe-${i}`);
  return {
    root,
    head: root.querySelector(".probe-head"),
    l1: root.querySelector(".probe-l1"),
    l2: root.querySelector(".probe-l2"),
    l3: root.querySelector(".probe-l3"),
    vis: false,
    key: "",
    pos: "",
  };
});

const simCv = $("sim-canvas");
const simCtx = simCv.getContext("2d", { alpha: false });
const ovCv = $("overlay-canvas");
const ovCtx = ovCv.getContext("2d");
const cadCv = $("cad-canvas");

let cad = null;

function esc(s) {
  return String(s ?? "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function rgbCss(c) {
  return `rgb(${c[0]},${c[1]},${c[2]})`;
}

function getMatColor(idx) {
  const m = matByIdx.get(idx);
  return m ? rgbCss(m.color) : "#8899aa";
}

function isInCad(st = state) {
  if (!st) return false;
  return (st.tab === "targets" && st.target_submode === "cad") ||
    (st.tab === "projectiles" && st.proj_submode === "cad");
}

function activeCadKind(st = state) {
  return st?.tab === "targets" ? "target" : "projectile";
}

async function patchSettings(patch, rebuildDrawer = true) {
  const next = await invoke("update_settings", { patch });
  applyState(next, rebuildDrawer);
  wakeLoop();
}

async function runTransport(action) {
  const next = await invoke("transport", { action });
  applyState(next, true);
  if (isInCad(next)) await cad.sync(activeCadKind(next));
  wakeLoop();
}

function wakeLoop() {
  if (idleTimer !== null) {
    clearTimeout(idleTimer);
    idleTimer = null;
  }
  if (!loopRunning) {
    loopRunning = true;
    requestAnimationFrame(frameLoop);
  }
}

function buildMatOptions(selectedIdx) {
  let html = "";
  for (const cat of catalog.categories) {
    html += `<optgroup label="${esc(cat.label)}">`;
    for (const m of catalog.materials) {
      if (m.cat !== cat.id) continue;
      html += `<option value="${m.idx}"${m.idx === selectedIdx ? " selected" : ""}>${esc(m.name)}</option>`;
    }
    html += `</optgroup>`;
  }
  return html;
}

function applyState(next, rebuildDrawer = true) {
  const prevCad = isInCad(state);
  const prevKind = activeCadKind(state);
  state = next;
  lastRenderedRev = next.scene_rev;
  const nowCad = isInCad(next);
  const nowKind = activeCadKind(next);

  // Toggle sim vs CAD viewport
  cadCv.classList.toggle("hidden", !nowCad);
  simCv.classList.toggle("hidden", nowCad);
  ovCv.classList.toggle("hidden", nowCad);
  $("vp-dock-wrap").classList.toggle("hidden", nowCad);
  if (nowCad && (!prevCad || prevKind !== nowKind)) {
    cad.sym = nowKind === "projectile" ? 1 : 0;
    cad.sync(nowKind, true);
  }
  if (!nowCad && prevCad) forceNextFrame = true;

  // Top bar toggles
  $("seg-dim").querySelectorAll("button").forEach((b) => b.classList.toggle("active", b.dataset.dim === next.sim_dim));
  $("seg-tab").querySelectorAll("button").forEach((b) => b.classList.toggle("active", b.dataset.tab === next.tab));
  $("seg-res").querySelectorAll("button").forEach((b) => b.classList.toggle("active", b.dataset.res === next.resolution));
  $("sel-preset").value = String(next.preset_idx);
  $("btn-undo").disabled = !next.can_undo;
  $("btn-redo").disabled = !next.can_redo;
  $("btn-caliper").classList.toggle("active", next.caliper_mode);

  const gpuBadge = $("badge-gpu");
  if (next.use_vulkan_gpu && catalog.gpu_available) {
    gpuBadge.textContent = "⚡ VK-GPU";
    gpuBadge.className = "pill pill-emerald";
  } else {
    gpuBadge.textContent = "CPU";
    gpuBadge.className = "pill pill-amber";
  }

  // Primary transport pills
  const playBtn = $("btn-play");
  const stepBtn = $("btn-step");
  const editBtn = $("btn-edit");
  if (next.phase === "baked") {
    playBtn.textContent = "⏸ Pause";
    playBtn.className = "gbtn btn-amber";
    stepBtn.classList.add("hidden");
    editBtn.classList.remove("hidden");
    editBtn.textContent = "↩ Live Sim";
  } else if (next.phase === "staging") {
    playBtn.textContent = "▶ Launch";
    playBtn.className = "gbtn btn-emerald";
    stepBtn.classList.add("hidden");
    editBtn.classList.add("hidden");
  } else {
    playBtn.textContent = next.paused ? "▶ Resume" : "⏸ Pause";
    playBtn.className = next.paused ? "gbtn btn-emerald" : "gbtn btn-amber";
    stepBtn.classList.remove("hidden");
    editBtn.classList.remove("hidden");
    editBtn.textContent = "↺ Edit";
  }

  // Baked & timeline replay speed controls
  $("bp-loop").classList.toggle("active", next.baked_loop);
  $("bp-speeds").querySelectorAll("button").forEach((b) => {
    b.classList.toggle("active", Math.abs(parseFloat(b.dataset.spd) - next.baked_speed) < 0.01);
  });
  $("tl-speeds").querySelectorAll("button").forEach((b) => {
    b.classList.toggle("active", Math.abs(parseFloat(b.dataset.spd) - next.tl_speed) < 0.01);
  });

  renderDock();
  if (rebuildDrawer) renderDrawer();
}

// ============================================================================
// FLOATING TOP-CENTER VIEWPORT QUICK DOCK
// ============================================================================
function renderDock() {
  const dock = $("vp-dock");
  const mainRow = $("dock-main-row");
  const row3d = $("dock-3d-row");
  const rowTool = $("dock-tool-row");

  if (state.phase === "baked") {
    dock.classList.add("glass-violet");
    const playing = lastMeta ? lastMeta.baked_playing : true;
    mainRow.innerHTML = `
      <button class="gbtn btn-sm ${playing ? "btn-amber" : "btn-emerald"}" data-act="play_toggle">${playing ? "⏸ Pause" : "▶ Play"}</button>
      <button class="gbtn btn-sm" data-act="exit_baked">↩ Live Sim</button>
      <div class="bar-sep"></div>
      <button class="gbtn btn-sm btn-cyan-tint" data-act="export_mp4">MP4</button>
      <button class="gbtn btn-sm" data-act="save_rplay">.rplay</button>
      <button class="gbtn btn-sm" data-act="export_html">Movable .html</button>
      <button class="gbtn btn-sm" data-act="export_png">PNG</button>
      <div class="bar-sep"></div>
      <button class="gbtn btn-sm ${state.show_starfield ? "active" : ""}" id="dk-stars">Stars</button>
      <button class="gbtn btn-sm" data-act="fit">⌖ Fit</button>
    `;
    rowTool.classList.add("hidden");
  } else {
    dock.classList.remove("glass-violet");
    const pTxt = state.phase === "staging" ? "▶ Start" : state.paused ? "▶ Resume" : "⏸ Pause";
    const pCls = state.phase === "running" && !state.paused ? "btn-amber" : "btn-emerald";
    const toolsHtml = TOOLS.map((t) =>
      `<button class="gbtn btn-sm ${state.active_tool === t.id ? "active" : ""}" data-tool="${t.id}">${t.label} <span class="dim">${t.key}</span></button>`
    ).join("");
    const gifActive = lastMeta?.gif_rec;
    const gifTxt = gifActive ? `⏹ ${lastMeta.gif_frames}f` : "● GIF";
    mainRow.innerHTML = `
      <button class="gbtn btn-sm ${pCls}" data-act="play_toggle">${pTxt}</button>
      <button class="gbtn btn-sm" data-act="step">Step</button>
      ${state.phase === "running" ? `<button class="gbtn btn-sm" data-act="edit">Edit</button>` : ""}
      <div class="bar-sep"></div>
      ${toolsHtml}
      <div class="bar-sep"></div>
      <button id="dk-gif" class="gbtn btn-sm ${gifActive ? "btn-rose-tint" : ""}" data-act="toggle_gif">${gifTxt}</button>
      <button id="dk-stars" class="gbtn btn-sm ${state.show_starfield ? "active" : ""}">Stars</button>
      <button class="gbtn btn-sm" data-act="fit">Fit</button>
      <button id="dk-det" class="gbtn btn-sm btn-amber ${lastMeta?.has_energetics ? "" : "hidden"}" data-act="detonate">Detonate (D)</button>
    `;

    // Active live tool sub-pill
    if (state.active_tool === "interact") {
      rowTool.classList.add("hidden");
    } else {
      rowTool.classList.remove("hidden");
      if (state.active_tool === "brush") {
        rowTool.innerHTML = `
          <span class="dim">R</span>
          <input type="range" id="dt-rad" min="0.8" max="20" step="0.2" value="${state.tool_radius}" style="width:92px"/>
          <span class="mono" id="dt-rad-v">${state.tool_radius.toFixed(1)}</span>
          <select id="dt-mat" class="gselect" style="max-width:155px">${buildMatOptions(state.brush_mat)}</select>
          <span class="dim">T</span>
          <input type="range" id="dt-tmp" min="80" max="4500" step="20" value="${state.brush_temp_k}" style="width:74px"/>
          <span class="mono" id="dt-tmp-v">${Math.round(state.brush_temp_k)}K</span>
        `;
        bindSlider("dt-rad", "dt-rad-v", (v) => v.toFixed(1), (v) => patchSettings({ tool_radius: v }, false));
        bindSlider("dt-tmp", "dt-tmp-v", (v) => `${Math.round(v)}K`, (v) => patchSettings({ brush_temp_k: v }, false));
        $("dt-mat").onchange = (e) => patchSettings({ brush_mat: +e.target.value }, false);
      } else if (state.active_tool === "erase") {
        rowTool.innerHTML = `
          <span class="dim">Eraser R (cm)</span>
          <input type="range" id="dt-rad" min="0.8" max="22" step="0.2" value="${state.tool_radius}" style="width:130px"/>
          <span class="mono" id="dt-rad-v">${state.tool_radius.toFixed(1)}</span>
        `;
        bindSlider("dt-rad", "dt-rad-v", (v) => v.toFixed(1), (v) => patchSettings({ tool_radius: v }, false));
      } else if (state.active_tool === "laser") {
        rowTool.innerHTML = `
          <span class="dim">Power</span>
          <input type="range" id="dt-lp" min="0.4" max="8" step="0.1" value="${state.laser_power}" style="width:96px"/>
          <span class="mono" id="dt-lp-v">${state.laser_power.toFixed(1)}×</span>
          <span class="dim">Angle</span>
          <input type="range" id="dt-la" min="-180" max="180" step="1" value="${state.laser_angle_deg}" style="width:96px"/>
          <span class="mono" id="dt-la-v">${Math.round(state.laser_angle_deg)}°</span>
        `;
        bindSlider("dt-lp", "dt-lp-v", (v) => `${v.toFixed(1)}×`, (v) => patchSettings({ laser_power: v }, false));
        bindSlider("dt-la", "dt-la-v", (v) => `${Math.round(v)}°`, (v) => patchSettings({ laser_angle_deg: v }, false));
      } else if (state.active_tool === "gravity") {
        rowTool.innerHTML = `
          <span class="dim">Pull G</span>
          <input type="range" id="dt-gs" min="0.04" max="1.2" step="0.02" value="${state.gravity_strength}" style="width:92px"/>
          <span class="mono" id="dt-gs-v">${state.gravity_strength.toFixed(2)}</span>
          <span class="dim">Swirl</span>
          <input type="range" id="dt-gw" min="-0.6" max="0.6" step="0.02" value="${state.gravity_swirl}" style="width:86px"/>
          <span class="mono" id="dt-gw-v">${state.gravity_swirl.toFixed(2)}</span>
          <span class="dim">(Shift: repel)</span>
        `;
        bindSlider("dt-gs", "dt-gs-v", (v) => v.toFixed(2), (v) => patchSettings({ gravity_strength: v }, false));
        bindSlider("dt-gw", "dt-gw-v", (v) => v.toFixed(2), (v) => patchSettings({ gravity_swirl: v }, false));
      } else if (state.active_tool === "blast") {
        rowTool.innerHTML = `
          <span class="dim">Blast R</span>
          <input type="range" id="dt-br" min="1.5" max="24" step="0.3" value="${state.blast_radius}" style="width:92px"/>
          <span class="mono" id="dt-br-v">${state.blast_radius.toFixed(1)}</span>
          <span class="dim">Impulse</span>
          <input type="range" id="dt-bv" min="0.08" max="1.6" step="0.02" value="${state.blast_vel}" style="width:88px"/>
          <span class="mono" id="dt-bv-v">${(state.blast_vel * 10).toFixed(1)} km/s</span>
        `;
        bindSlider("dt-br", "dt-br-v", (v) => v.toFixed(1), (v) => patchSettings({ blast_radius: v }, false));
        bindSlider("dt-bv", "dt-bv-v", (v) => `${(v * 10).toFixed(1)} km/s`, (v) => patchSettings({ blast_vel: v }, false));
      }
    }
  }

  mainRow.querySelectorAll("[data-act]").forEach((b) => (b.onclick = () => runTransport(b.dataset.act)));
  mainRow.querySelectorAll("[data-tool]").forEach((b) => (b.onclick = () => patchSettings({ active_tool: b.dataset.tool }, false)));
  const starBtn = $("dk-stars");
  if (starBtn) starBtn.onclick = () => patchSettings({ show_starfield: !state.show_starfield }, true);

  // 3D camera presets & Z-cutaway row
  const show3d = (state.phase === "baked" && state.baked?.is_3d) || (state.phase !== "baked" && state.sim_dim === "3d");
  row3d.classList.toggle("hidden", !show3d);
  if (show3d) {
    row3d.innerHTML = `
      ${catalog.view_presets_3d.map((lbl, i) => `<button class="gbtn btn-sm" data-vp3="${i}">${esc(lbl)}</button>`).join("")}
      <div class="bar-sep"></div>
      <button id="dk-grid" class="gbtn btn-sm ${state.show_grid_3d ? "active" : ""}">Grid</button>
      <button id="dk-cut" class="gbtn btn-sm ${state.cutaway_3d ? "active" : ""}">✂ Cutaway</button>
      ${state.cutaway_3d ? `<input id="dk-cutz" type="range" min="-28" max="28" step="0.2" value="${state.cutaway_z}" style="width:94px"/><span class="mono" id="dk-cutz-v">${state.cutaway_z.toFixed(1)}</span>` : ""}
    `;
    row3d.querySelectorAll("[data-vp3]").forEach((b) => (b.onclick = () => invoke("apply_view_preset_3d", { idx: +b.dataset.vp3 }).then(wakeLoop)));
    $("dk-grid").onclick = () => patchSettings({ show_grid_3d: !state.show_grid_3d }, false);
    $("dk-cut").onclick = () => patchSettings({ cutaway_3d: !state.cutaway_3d }, false);
    if (state.cutaway_3d) {
      bindSlider("dk-cutz", "dk-cutz-v", (v) => v.toFixed(1), (v) => patchSettings({ cutaway_z: v }, false));
    }
  }
}

// ============================================================================
// LEFT LIQUID GLASS WORKBENCH DRAWER
// ============================================================================
function renderDrawer() {
  const root = $("drawer-scroll");
  const prevScroll = root.scrollTop;
  if (state.tab === "simulation") {
    renderSimulationTab(root);
  } else if (state.tab === "targets") {
    renderBuilderTab(root, "target");
  } else {
    renderBuilderTab(root, "projectile");
  }
  root.scrollTop = prevScroll;
}

function renderSimulationTab(root) {
  const scen = catalog.scenarios[state.preset_idx] || { description: "" };
  const hasTl = (lastMeta?.tl_len || 0) >= 2;
  const hasSource = Boolean(state.baked) || hasTl;
  const baking = Boolean(lastMeta?.bake);

  const stagingList = state.phase === "staging" ? `
    <div class="card">
      <div class="card-title emerald"><span>Scene Bodies</span><span class="mono dim">${state.targets.length}T · ${state.projectiles.length}P</span></div>
      ${state.targets.length === 0 && state.projectiles.length === 0
        ? `<div class="section-hint">Space is empty. Pick a scenario, open Targets/Projectiles CAD, or paint live with Brush (B).</div>`
        : `<div class="obj-list">
            ${state.targets.map((t, i) => `
              <div class="obj-row ${state.selection?.kind === "target" && state.selection.idx === i ? "selected" : ""}" data-selt="${i}">
                <span class="cyan">●</span>
                <span class="obj-name">${esc(t.name)}</span>
                <span class="mono dim">${t.speed_kms > 0.01 ? t.speed_kms.toFixed(1) + " km/s" : ""}</span>
                <button class="mini-x" data-delt="${i}" title="Remove">×</button>
              </div>`).join("")}
            ${state.projectiles.map((p, i) => `
              <div class="obj-row ${state.selection?.kind === "projectile" && state.selection.idx === i ? "selected" : ""}" data-selp="${i}">
                <span style="color:var(--amber)">▲</span>
                <span class="obj-name">${esc(p.name)}</span>
                <span class="mono dim">${p.speed_kms.toFixed(2)} km/s</span>
                <button class="mini-x" data-delp="${i}" title="Remove">×</button>
              </div>`).join("")}
          </div>`
      }
    </div>` : "";

  root.innerHTML = `
    ${stagingList}

    <div class="card">
      <div class="card-title"><span>Solver &amp; Compute</span><span class="mono dim">${esc(catalog.gpu_name.slice(0, 22))}</span></div>
      <div class="row-between">
        <label class="gcheck"><input type="checkbox" id="s-gpu" ${state.use_vulkan_gpu ? "checked" : ""} ${catalog.gpu_available ? "" : "disabled"}/> Vulkan 1.2 GPU Compute</label>
        <label class="gcheck"><input type="checkbox" id="s-grav" ${state.self_gravity ? "checked" : ""}/> Gravity</label>
      </div>
      ${state.effective_self_gravity ? `
        <div class="field">
          <span>Gravity G</span>
          <input type="range" id="s-gravg" min="0" max="0.0004" step="0.000005" value="${state.grav_g}"/>
          <span class="val" id="s-gravg-v">${(state.grav_g * 1e5).toFixed(1)}e-5</span>
        </div>` : ""}
      <div class="field">
        <span>Substeps / f</span>
        <input type="range" id="s-sub" min="1" max="32" step="1" value="${state.substeps_per_frame}"/>
        <span class="val" id="s-sub-v">${state.substeps_per_frame}</span>
      </div>
      <div class="field">
        <span>Time Scale</span>
        <input type="range" id="s-ts" min="0.05" max="4.0" step="0.05" value="${state.time_scale}"/>
        <span class="val" id="s-ts-v">${state.time_scale.toFixed(2)}×</span>
      </div>
      <div class="row-wrap">
        ${[0.1, 0.25, 0.5, 1.0, 2.0].map((v) =>
          `<button class="gbtn btn-sm ${Math.abs(state.time_scale - v) < 0.02 ? "active" : ""}" data-ts="${v}">${v}×</button>`
        ).join("")}
      </div>
    </div>

    <div class="card card-violet">
      <div class="card-title violet"><span>Render, Bake &amp; Export</span><span>MP4 / Movable</span></div>
      <div class="section-hint">Pre-bake particle physics once, then orbit/pan/zoom with 0.0 ms physics cost, or export MP4 &amp; offline HTML5.</div>
      <div class="field">
        <span>Frames</span>
        <input type="range" id="b-frames" min="30" max="360" step="5" value="${state.bake_frames}"/>
        <span class="val" id="b-frames-v">${state.bake_frames} f</span>
      </div>
      <div class="field">
        <span>Substeps / f</span>
        <input type="range" id="b-sub" min="1" max="24" step="1" value="${state.bake_substeps}"/>
        <span class="val" id="b-sub-v">${state.bake_substeps}</span>
      </div>
      <div class="row-between">
        <span class="dim" style="font-size:11px">FPS</span>
        <div class="seg seg-compact" id="b-fps">
          ${[24, 30, 60].map((f) => `<button data-fps="${f}" class="${state.bake_fps === f ? "active" : ""}">${f}</button>`).join("")}
        </div>
        <div class="seg seg-compact" id="b-res">
          ${["720p", "1080p", "View"].map((r, i) => `<button data-mres="${i}" class="${state.mp4_res === i ? "active" : ""}">${r}</button>`).join("")}
        </div>
      </div>
      <div class="row-wrap">
        <button class="gbtn btn-sm btn-violet-tint grow" data-act="bake" ${baking ? "disabled" : ""}>Bake Movable Area</button>
        <button class="gbtn btn-sm btn-cyan-tint grow" data-act="bake_mp4" ${baking ? "disabled" : ""}>Bake &amp; MP4</button>
      </div>
      ${state.baked ? `<div class="mono violet" style="font-size:10px">Cached: '${esc(state.baked.name)}' (${state.baked.is_3d ? "3D" : "2D"} · ${state.baked.frames}f @ ${state.baked.fps}fps · ${state.baked.mem_mb.toFixed(1)} MB)</div>` : ""}
      <div class="row-wrap">
        ${state.baked ? (state.phase === "baked"
          ? `<button class="gbtn btn-sm" data-act="exit_baked">↩ Back to Live</button>`
          : `<button class="gbtn btn-sm btn-violet-tint" data-act="open_baked">▶ Open Player</button>`) : ""}
        <button class="gbtn btn-sm" data-act="export_mp4" ${hasSource && !baking ? "" : "disabled"}>Export MP4</button>
        <button class="gbtn btn-sm" data-act="save_rplay" ${hasSource && !baking ? "" : "disabled"}>Save .rplay</button>
        <button class="gbtn btn-sm" data-act="export_html" ${hasSource && !baking ? "" : "disabled"}>Movable .html</button>
      </div>
      ${state.saved_rplays.length ? `
        <select id="sel-rplay" class="gselect">
          <option value="">Load Saved .rplay (${state.saved_rplays.length})...</option>
          ${state.saved_rplays.map((n, i) => `<option value="${i}">${esc(n)}</option>`).join("")}
        </select>` : ""}
    </div>

    <div class="card">
      <div class="card-title"><span>Visualization &amp; Camera</span></div>
      <div class="vis-list">
        ${catalog.vis_modes.map((v) =>
          `<button class="vis-item ${state.vis_idx === v.idx ? "active" : ""}" data-vis="${v.idx}">${esc(v.label)}</button>`
        ).join("")}
      </div>
      <div class="check-grid">
        <label class="gcheck"><input type="checkbox" id="v-trails" ${state.motion_trails ? "checked" : ""}/> Motion Trails</label>
        <label class="gcheck"><input type="checkbox" id="v-stars" ${state.show_starfield ? "checked" : ""}/> Parallax Stars</label>
        <label class="gcheck"><input type="checkbox" id="v-vec" ${state.show_vel_vectors ? "checked" : ""}/> Vectors (V)</label>
        <label class="gcheck"><input type="checkbox" id="v-hud" ${state.show_hud_graphs ? "checked" : ""}/> HUD Graphs</label>
        <label class="gcheck"><input type="checkbox" id="v-slow" ${state.auto_slowmo ? "checked" : ""}/> Bullet-Time</label>
      </div>
      <div class="row-between">
        <span class="dim" style="font-size:11px">Cam Track</span>
        <div class="seg seg-compact" id="v-track">
          ${[["free", "Free"], ["fastest", "Fastest"], ["com", "CoM"]].map(([k, l]) =>
            `<button data-trk="${k}" class="${state.camera_track === k ? "active" : ""}">${l}</button>`
          ).join("")}
        </div>
      </div>
    </div>

    <div class="card">
      <div class="card-title emerald"><span>Lab Instrumentation</span></div>
      <div class="row-between">
        <label class="gcheck"><input type="checkbox" id="l-cal" ${state.caliper_mode ? "checked" : ""}/> Caliper &amp; RHAe (M)</label>
        ${state.has_caliper_line ? `<button class="gbtn btn-sm" data-act="clear_caliper">Clear Ray</button>` : ""}
      </div>
      <div class="section-hint">Alt+Click particles (2D) to pin up to 8 Lagrangian Witness Gauges. Press I to pin particle probe.</div>
      ${state.gauge_count ? `
        <div class="seg seg-compact" id="l-gch">
          ${["P(t)", "v(t)", "σ_eq", "T(t)"].map((l, i) => `<button data-gch="${i}" class="${state.gauge_channel === i ? "active" : ""}">${l}</button>`).join("")}
        </div>
        <button class="gbtn btn-sm" data-act="clear_gauges">Clear ${state.gauge_count} Gauge(s)</button>` : ""}
      <div class="row-wrap">
        <button class="gbtn btn-sm" data-act="export_csv">CSV</button>
        <button class="gbtn btn-sm" data-act="export_png">PNG</button>
        <button class="gbtn btn-sm" data-act="toggle_gif">${lastMeta?.gif_rec ? "Stop GIF" : "Rec GIF"}</button>
        <button class="gbtn btn-sm" data-act="replay_gif">Replay GIF</button>
        <button class="gbtn btn-sm" data-act="remnants">Remnants</button>
      </div>
      ${state.remnant ? `
        <div class="kv-grid mono">
          <span class="dim">Clusters</span><span class="cyan">${state.remnant.cluster_count}</span>
          <span class="dim">Largest / 2nd</span><span style="color:var(--emerald)">${state.remnant.largest_pct.toFixed(1)}% / ${state.remnant.second_pct.toFixed(1)}%</span>
          <span class="dim">Bound / Escaped</span><span>${state.remnant.bound_pct.toFixed(1)}% / ${state.remnant.escaped_pct.toFixed(1)}%</span>
          <span class="dim">Peak Ejecta</span><span style="color:var(--amber)">${state.remnant.peak_ejecta_kms.toFixed(2)} km/s</span>
        </div>` : ""}
      <div id="live-session-stats" class="mono dim" style="font-size:10px"></div>
      <div class="ebar"><span id="eb-ke" style="background:#5eead4;width:0%"></span><span id="eb-ie" style="background:#fbbf24;width:0%"></span><span id="eb-ee" style="background:#56d4ff;width:0%"></span></div>
    </div>

    <div class="card">
      <div class="card-title neutral"><span>Scene Persistence</span></div>
      <div class="row">
        <input id="sc-name" type="text" class="ginput grow" value="${esc(sceneSaveName)}" placeholder="Scene name"/>
        <button id="sc-save" class="gbtn btn-sm btn-cyan-tint">Save</button>
      </div>
      ${state.saved_scenes.length ? `
        <select id="sc-load" class="gselect">
          <option value="">Load Saved .rscene (${state.saved_scenes.length})...</option>
          ${state.saved_scenes.map((n, i) => `<option value="${i}">${esc(n)}</option>`).join("")}
        </select>` : ""}
    </div>

    <div class="card">
      <div class="card-title neutral"><span>Scenario Brief</span></div>
      <div class="section-hint">${esc(scen.description)}</div>
    </div>
  `;

  root.querySelectorAll("[data-act]").forEach((b) => (b.onclick = () => runTransport(b.dataset.act)));
  root.querySelectorAll("[data-selt]").forEach((el) => (el.onclick = () => invoke("select_object", { sel: { kind: "target", idx: +el.dataset.selt } }).then(applyState)));
  root.querySelectorAll("[data-selp]").forEach((el) => (el.onclick = () => invoke("select_object", { sel: { kind: "projectile", idx: +el.dataset.selp } }).then(applyState)));
  root.querySelectorAll("[data-delt]").forEach((b) => (b.onclick = (e) => { e.stopPropagation(); invoke("delete_target", { idx: +b.dataset.delt }).then(applyState); }));
  root.querySelectorAll("[data-delp]").forEach((b) => (b.onclick = (e) => { e.stopPropagation(); invoke("delete_proj", { idx: +b.dataset.delp }).then(applyState); }));

  $("s-gpu").onchange = (e) => patchSettings({ use_vulkan_gpu: e.target.checked }, true);
  $("s-grav").onchange = (e) => patchSettings({ self_gravity: e.target.checked }, true);
  if ($("s-gravg")) bindSlider("s-gravg", "s-gravg-v", (v) => `${(v * 1e5).toFixed(1)}e-5`, (v) => patchSettings({ grav_g: v }, false));
  bindSlider("s-sub", "s-sub-v", (v) => `${Math.round(v)}`, (v) => patchSettings({ substeps_per_frame: Math.round(v) }, false));
  bindSlider("s-ts", "s-ts-v", (v) => `${v.toFixed(2)}×`, (v) => patchSettings({ time_scale: v }, false));
  root.querySelectorAll("[data-ts]").forEach((b) => (b.onclick = () => patchSettings({ time_scale: +b.dataset.ts }, true)));

  bindSlider("b-frames", "b-frames-v", (v) => `${Math.round(v)} f`, (v) => patchSettings({ bake_frames: Math.round(v) }, false));
  bindSlider("b-sub", "b-sub-v", (v) => `${Math.round(v)}`, (v) => patchSettings({ bake_substeps: Math.round(v) }, false));
  root.querySelectorAll("[data-fps]").forEach((b) => (b.onclick = () => patchSettings({ bake_fps: +b.dataset.fps }, true)));
  root.querySelectorAll("[data-mres]").forEach((b) => (b.onclick = () => patchSettings({ mp4_res: +b.dataset.mres }, true)));
  if ($("sel-rplay")) $("sel-rplay").onchange = (e) => { if (e.target.value !== "") invoke("load_saved_rplay", { idx: +e.target.value }).then(applyState); };

  root.querySelectorAll("[data-vis]").forEach((b) => (b.onclick = () => patchSettings({ vis_idx: +b.dataset.vis }, true)));
  $("v-trails").onchange = (e) => patchSettings({ motion_trails: e.target.checked }, false);
  $("v-stars").onchange = (e) => patchSettings({ show_starfield: e.target.checked }, true);
  $("v-vec").onchange = (e) => patchSettings({ show_vel_vectors: e.target.checked }, false);
  $("v-hud").onchange = (e) => patchSettings({ show_hud_graphs: e.target.checked }, false);
  $("v-slow").onchange = (e) => patchSettings({ auto_slowmo: e.target.checked }, false);
  root.querySelectorAll("[data-trk]").forEach((b) => (b.onclick = () => patchSettings({ camera_track: b.dataset.trk }, true)));

  $("l-cal").onchange = (e) => patchSettings({ caliper_mode: e.target.checked }, true);
  root.querySelectorAll("[data-gch]").forEach((b) => (b.onclick = () => patchSettings({ gauge_channel: +b.dataset.gch }, true)));

  $("sc-name").oninput = (e) => (sceneSaveName = e.target.value);
  $("sc-save").onclick = () => invoke("save_scene", { name: sceneSaveName }).then(applyState);
  if ($("sc-load")) $("sc-load").onchange = (e) => { if (e.target.value !== "") invoke("load_saved_scene", { idx: +e.target.value }).then(applyState); };
}

// ============================================================================
// TARGETS & PROJECTILES BUILDER TABS (CAD + PARAMETRIC)
// ============================================================================
function renderBuilderTab(root, kind) {
  const isTgt = kind === "target";
  const sub = isTgt ? state.target_submode : state.proj_submode;
  const header = `
    <div class="row-between">
      <span class="card-title ${isTgt ? "" : "amber"}">${isTgt ? "Targets & Armor Builder" : "Projectiles & Warheads"}</span>
      <div class="seg seg-compact" id="b-submode">
        <button data-sm="cad" class="${sub === "cad" ? "active" : ""}">Blueprint CAD</button>
        <button data-sm="parametric" class="${sub === "parametric" ? "active" : ""}">Parametric</button>
      </div>
    </div>
  `;
  if (sub === "cad") {
    renderCadSidebar(root, kind, header);
  } else if (isTgt) {
    renderTargetParametric(root, header);
  } else {
    renderProjParametric(root, header);
  }
  root.querySelectorAll("[data-sm]").forEach((b) => {
    b.onclick = () => patchSettings(isTgt ? { target_submode: b.dataset.sm } : { proj_submode: b.dataset.sm }, true);
  });
}

function renderCadSidebar(root, kind, header) {
  const isTgt = kind === "target";
  const info = isTgt ? state.target_cad : state.proj_cad;
  const builtins = isTgt ? catalog.builtin_target_bps : catalog.builtin_proj_bps;
  const curMat = matByIdx.get(cad.mat);

  const mats = catalog.materials.filter((m) => cadCatFilter === -1 || m.cat === cadCatFilter);
  root.innerHTML = `
    ${header}
    <div class="card">
      <div class="card-title ${isTgt ? "emerald" : "amber"}"><span>Deploy Blueprint</span><span class="mono dim">${info.width}×${info.height} · ${info.filled} cells</span></div>
      ${!isTgt ? `
        <div class="field">
          <span>Speed (km/s)</span>
          <input type="range" id="cd-spd" min="0" max="20" step="0.05" value="${cadDeploySpeed}"/>
          <span class="val" id="cd-spd-v">${cadDeploySpeed.toFixed(2)}</span>
        </div>
        <div class="field">
          <span>Angle (deg)</span>
          <input type="range" id="cd-ang" min="-180" max="180" step="1" value="${cadDeployAngle}"/>
          <span class="val" id="cd-ang-v">${cadDeployAngle}°</span>
        </div>` : ""}
      <div class="row-wrap">
        <button id="cd-deploy" class="gbtn btn-sm btn-emerald grow">${isTgt ? "Place in Scene" : "Add to Scene"}</button>
        ${!isTgt ? `<button id="cd-settgt" class="gbtn btn-sm btn-cyan-tint">Set Right-Drag</button>` : ""}
      </div>
      ${info.charge > 0 ? `
        <div class="kv-grid mono">
          <span class="dim">HE / Inert</span><span>${info.charge.toFixed(0)} / ${info.inert.toFixed(0)} g</span>
          <span class="dim">C/M · Gurney</span><span style="color:var(--amber)">${info.c_over_m.toFixed(2)} · ${info.v_frag.toFixed(2)} km/s</span>
        </div>` : ""}
    </div>

    <div class="card">
      <div class="card-title"><span>Drawing Tools</span><span class="dim">Right-drag: Erase</span></div>
      <div class="shape-grid">
        ${CAD_TOOLS.map(([id, lbl]) => `<button class="gbtn btn-sm ${cad.tool === id ? "active" : ""}" data-ctool="${id}">${lbl}</button>`).join("")}
      </div>
      <div class="field">
        <span>Brush / Thick</span>
        <input type="range" id="cd-rad" min="0" max="12" step="1" value="${cad.radius}"/>
        <span class="val" id="cd-rad-v">${cad.radius}</span>
      </div>
      <div class="row-between">
        <label class="gcheck"><input type="checkbox" id="cd-fill" ${cad.filled ? "checked" : ""}/> Filled Shapes</label>
        <button id="cd-fit" class="gbtn btn-sm">Fit Grid</button>
      </div>
      <div class="row-between">
        <span class="dim" style="font-size:10.5px">Mirror</span>
        <div class="seg seg-compact">
          ${catalog.symmetry_modes.map((s) => `<button data-csym="${s.id}" class="${cad.sym === +s.id ? "active" : ""}">${esc(s.label)}</button>`).join("")}
        </div>
      </div>
      <div class="row-wrap">
        <button class="gbtn btn-sm" data-cop="undo" ${info.can_undo ? "" : "disabled"}>↩ Undo</button>
        <button class="gbtn btn-sm" data-cop="redo" ${info.can_redo ? "" : "disabled"}>↪ Redo</button>
        <button class="gbtn btn-sm" data-cop="flip_h">Flip H</button>
        <button class="gbtn btn-sm" data-cop="flip_v">Flip V</button>
        <button class="gbtn btn-sm" data-cop="rotate_cw">Rot 90°</button>
        <button class="gbtn btn-sm" data-cop="center">Center</button>
        <button class="gbtn btn-sm" data-cop="crop">Crop</button>
        <button class="gbtn btn-sm btn-rose-tint" data-cop="clear">Clear</button>
      </div>
      <div class="row">
        <span class="dim">Size</span>
        <input id="cd-w" type="number" class="ginput" min="12" max="300" value="${info.width}" style="width:66px"/>
        <span class="dim">×</span>
        <input id="cd-h" type="number" class="ginput" min="12" max="300" value="${info.height}" style="width:66px"/>
        <button id="cd-resize" class="gbtn btn-sm">Resize</button>
      </div>
    </div>

    <div class="card">
      <div class="card-title"><span>Materials (34)</span><span class="dim">Alt+Click: Pick</span></div>
      <div class="row-wrap">
        <button class="gbtn btn-sm ${cadCatFilter === -1 ? "active" : ""}" data-mcat="-1">All</button>
        ${catalog.categories.map((c) => `<button class="gbtn btn-sm ${cadCatFilter === c.id ? "active" : ""}" data-mcat="${c.id}">${esc(c.label.split(" ")[0])}</button>`).join("")}
      </div>
      <div class="swatch-grid">
        ${mats.map((m) => `
          <button class="swatch ${cad.mat === m.idx ? "active" : ""}" data-cmat="${m.idx}" title="${esc(m.name)}">
            <span class="swatch-dot" style="background:${rgbCss(m.color)}"></span>
            <span class="obj-name">${esc(m.short_name)}</span>
          </button>`).join("")}
      </div>
      ${curMat ? `<div class="mono dim" style="font-size:10px">${esc(curMat.name)} · ρ ${curMat.rho0.toFixed(2)} g/cc · Y ${curMat.yield_gpa.toFixed(2)} GPa · c₀ ${curMat.sound_kms.toFixed(2)} km/s · Tₘ ${Math.round(curMat.melt_k)}K</div>` : ""}
    </div>

    <div class="card">
      <div class="card-title neutral"><span>Templates &amp; .rsim Files</span></div>
      <select id="cd-builtin" class="gselect">
        <option value="">Load Built-in Template...</option>
        ${builtins.map((b) => `<option value="${b.idx}">${esc(b.label)}</option>`).join("")}
      </select>
      <div class="row">
        <input id="cd-name" type="text" class="ginput grow" value="${esc(info.name)}"/>
        <button id="cd-save" class="gbtn btn-sm btn-cyan-tint">Save</button>
      </div>
      ${info.saved.length ? `
        <select id="cd-saved" class="gselect">
          <option value="">Load Saved .rsim (${info.saved.length})...</option>
          ${info.saved.map((n, i) => `<option value="${i}">${esc(n)}</option>`).join("")}
        </select>` : ""}
    </div>
  `;

  const sendOp = async (op, refit = false) => {
    const st = await invoke("cad_op", { kind, op });
    applyState(st, true);
    if (isInCad(st)) await cad.sync(kind, refit);
  };

  if ($("cd-spd")) bindSlider("cd-spd", "cd-spd-v", (v) => v.toFixed(2), (v) => (cadDeploySpeed = v));
  if ($("cd-ang")) bindSlider("cd-ang", "cd-ang-v", (v) => `${Math.round(v)}°`, (v) => (cadDeployAngle = Math.round(v)));
  $("cd-deploy").onclick = () => sendOp({ op: "deploy", speed_kms: cadDeploySpeed, angle_deg: cadDeployAngle, set_template_only: false });
  if ($("cd-settgt")) $("cd-settgt").onclick = () => sendOp({ op: "deploy", speed_kms: cadDeploySpeed, angle_deg: cadDeployAngle, set_template_only: true });

  root.querySelectorAll("[data-ctool]").forEach((b) => (b.onclick = () => { cad.tool = b.dataset.ctool; renderDrawer(); }));
  bindSlider("cd-rad", "cd-rad-v", (v) => `${Math.round(v)}`, (v) => { cad.radius = Math.round(v); cad.render(); });
  $("cd-fill").onchange = (e) => (cad.filled = e.target.checked);
  $("cd-fit").onclick = () => { cad.fit(); cad.render(); };
  root.querySelectorAll("[data-csym]").forEach((b) => (b.onclick = () => { cad.sym = +b.dataset.csym; cad.render(); renderDrawer(); }));
  root.querySelectorAll("[data-cop]").forEach((b) => (b.onclick = () => sendOp({ op: b.dataset.cop })));
  $("cd-resize").onclick = () => sendOp({ op: "resize", width: +$("cd-w").value, height: +$("cd-h").value }, true);

  root.querySelectorAll("[data-mcat]").forEach((b) => (b.onclick = () => { cadCatFilter = +b.dataset.mcat; renderDrawer(); }));
  root.querySelectorAll("[data-cmat]").forEach((b) => (b.onclick = () => { cad.mat = +b.dataset.cmat; if (cad.tool === "eraser") cad.tool = "brush"; renderDrawer(); }));
  $("cd-builtin").onchange = (e) => {
    if (e.target.value === "") return;
    const idx = +e.target.value;
    if (!isTgt && builtins[idx]) cadDeploySpeed = builtins[idx].default_speed_kms;
    sendOp({ op: "load_builtin", idx }, true);
  };
  $("cd-name").onchange = (e) => sendOp({ op: "set_name", name: e.target.value });
  $("cd-save").onclick = () => sendOp({ op: "save", name: $("cd-name").value });
  if ($("cd-saved")) $("cd-saved").onchange = (e) => { if (e.target.value !== "") sendOp({ op: "load_saved", idx: +e.target.value }, true); };
}

function renderTargetForm(container, dto, onChange, isScene, sceneIdx) {
  const k = dto.kind;
  let geomHtml = "";
  if (k.type === "box" || k.type === "wedge") {
    geomHtml = `
      <select class="gselect tf-mat">${buildMatOptions(k.mat)}</select>
      <div class="field"><span>Width (cm)</span><input type="range" class="tf-w" min="1" max="80" step="0.5" value="${k.width}"/><span class="val">${k.width.toFixed(1)}</span></div>
      <div class="field"><span>Height (cm)</span><input type="range" class="tf-h" min="1" max="120" step="0.5" value="${k.height}"/><span class="val">${k.height.toFixed(1)}</span></div>
    `;
  } else if (k.type === "ellipse") {
    geomHtml = `
      <select class="gselect tf-mat">${buildMatOptions(k.mat)}</select>
      <div class="field"><span>Radius X</span><input type="range" class="tf-rx" min="1" max="60" step="0.5" value="${k.rx}"/><span class="val">${k.rx.toFixed(1)}</span></div>
      <div class="field"><span>Radius Y</span><input type="range" class="tf-ry" min="1" max="60" step="0.5" value="${k.ry}"/><span class="val">${k.ry.toFixed(1)}</span></div>
    `;
  } else if (k.type === "ring") {
    geomHtml = `
      <select class="gselect tf-mat">${buildMatOptions(k.mat)}</select>
      <div class="field"><span>Outer R</span><input type="range" class="tf-or" min="2" max="60" step="0.5" value="${k.outer_r}"/><span class="val">${k.outer_r.toFixed(1)}</span></div>
      <div class="field"><span>Wall</span><input type="range" class="tf-wt" min="0.8" max="40" step="0.2" value="${k.wall_thick}"/><span class="val">${k.wall_thick.toFixed(1)}</span></div>
    `;
  } else if (k.type === "composite") {
    geomHtml = `
      <div class="field"><span>Height (cm)</span><input type="range" class="tf-h" min="4" max="120" step="1" value="${k.height}"/><span class="val">${k.height.toFixed(0)}</span></div>
      ${k.layers.map((l, i) => `
        <div class="layer-row">
          <select class="gselect tl-mat" data-li="${i}">${buildMatOptions(l.mat)}</select>
          <input type="number" class="ginput tl-th" data-li="${i}" min="0.6" max="50" step="0.4" value="${l.thickness.toFixed(1)}"/>
          <button class="mini-x tl-rm" data-li="${i}">×</button>
        </div>`).join("")}
      <button class="gbtn btn-sm tl-add">+ Add Armor Layer</button>
    `;
  } else if (k.type === "planet") {
    geomHtml = `
      <div class="section-hint">Shells ordered core → crust (thickness cm, temp K):</div>
      ${k.shells.map((s, i) => `
        <div class="shell-row">
          <select class="gselect ps-mat" data-si="${i}">${buildMatOptions(s.mat)}</select>
          <input type="number" class="ginput ps-th" data-si="${i}" min="1" max="45" step="0.5" value="${s.thickness.toFixed(1)}"/>
          <input type="number" class="ginput ps-tk" data-si="${i}" min="50" max="5000" step="50" value="${Math.round(s.temp_k)}"/>
          <button class="mini-x ps-rm" data-si="${i}">×</button>
        </div>`).join("")}
      <button class="gbtn btn-sm ps-add">+ Add Planet Shell</button>
    `;
  } else {
    geomHtml = `<div class="section-hint mono">Blueprint '${esc(k.bp_name)}' (${k.width}×${k.height}, ${k.filled} cells)</div>`;
  }

  container.innerHTML = `
    <input type="text" class="ginput tf-name" value="${esc(dto.name)}"/>
    <div class="row">
      <span class="dim">X</span><input type="number" class="ginput tf-x grow" step="0.5" value="${dto.x.toFixed(1)}"/>
      <span class="dim">Y</span><input type="number" class="ginput tf-y grow" step="0.5" value="${dto.y.toFixed(1)}"/>
      <span class="dim">∠</span><input type="number" class="ginput tf-a" step="1" style="width:58px" value="${dto.angle_deg.toFixed(0)}"/>
    </div>
    ${geomHtml}
    <div class="field"><span>Speed km/s</span><input type="range" class="tf-spd" min="0" max="20" step="0.05" value="${dto.speed_kms}"/><span class="val">${dto.speed_kms.toFixed(2)}</span></div>
    <div class="field"><span>Vel Angle</span><input type="range" class="tf-va" min="-180" max="180" step="1" value="${dto.vel_angle_deg}"/><span class="val">${Math.round(dto.vel_angle_deg)}°</span></div>
    <div class="field"><span>Temp (K)</span><input type="range" class="tf-tmp" min="60" max="4500" step="20" value="${dto.temp_k}"/><span class="val">${Math.round(dto.temp_k)}</span></div>
    ${isScene ? `
      <div class="row-wrap">
        <button class="gbtn btn-sm orb-pro">Orbit CCW</button>
        <button class="gbtn btn-sm orb-ret">Orbit CW</button>
        <button class="gbtn btn-sm orb-ell">Elliptical</button>
      </div>` : ""}
  `;

  const clone = () => structuredClone(dto);
  const emit = (mut, rebuild = false) => { const d = clone(); mut(d); dto = d; onChange(d, rebuild); };
  container.querySelector(".tf-name").onchange = (e) => emit((d) => (d.name = e.target.value), true);
  container.querySelector(".tf-x").onchange = (e) => emit((d) => (d.x = +e.target.value || 0), false);
  container.querySelector(".tf-y").onchange = (e) => emit((d) => (d.y = +e.target.value || 0), false);
  container.querySelector(".tf-a").onchange = (e) => emit((d) => (d.angle_deg = +e.target.value || 0), false);
  bindClassSlider(container, ".tf-spd", (v) => v.toFixed(2), (v) => emit((d) => (d.speed_kms = v)));
  bindClassSlider(container, ".tf-va", (v) => `${Math.round(v)}°`, (v) => emit((d) => (d.vel_angle_deg = v)));
  bindClassSlider(container, ".tf-tmp", (v) => `${Math.round(v)}`, (v) => emit((d) => (d.temp_k = v)));

  const matEl = container.querySelector(".tf-mat");
  if (matEl) matEl.onchange = (e) => emit((d) => (d.kind.mat = +e.target.value), false);
  bindClassSlider(container, ".tf-w", (v) => v.toFixed(1), (v) => emit((d) => (d.kind.width = v)));
  bindClassSlider(container, ".tf-h", (v) => v.toFixed(1), (v) => emit((d) => (d.kind.height = v)));
  bindClassSlider(container, ".tf-rx", (v) => v.toFixed(1), (v) => emit((d) => (d.kind.rx = v)));
  bindClassSlider(container, ".tf-ry", (v) => v.toFixed(1), (v) => emit((d) => (d.kind.ry = v)));
  bindClassSlider(container, ".tf-or", (v) => v.toFixed(1), (v) => emit((d) => (d.kind.outer_r = v)));
  bindClassSlider(container, ".tf-wt", (v) => v.toFixed(1), (v) => emit((d) => (d.kind.wall_thick = v)));

  container.querySelectorAll(".tl-mat").forEach((el) => (el.onchange = () => emit((d) => (d.kind.layers[+el.dataset.li].mat = +el.value))));
  container.querySelectorAll(".tl-th").forEach((el) => (el.onchange = () => emit((d) => (d.kind.layers[+el.dataset.li].thickness = +el.value || 2))));
  container.querySelectorAll(".tl-rm").forEach((el) => (el.onclick = () => emit((d) => { if (d.kind.layers.length > 1) d.kind.layers.splice(+el.dataset.li, 1); }, true)));
  const addL = container.querySelector(".tl-add");
  if (addL) addL.onclick = () => emit((d) => d.kind.layers.push({ thickness: 3.0, mat: 1 }), true);

  container.querySelectorAll(".ps-mat").forEach((el) => (el.onchange = () => emit((d) => (d.kind.shells[+el.dataset.si].mat = +el.value))));
  container.querySelectorAll(".ps-th").forEach((el) => (el.onchange = () => emit((d) => (d.kind.shells[+el.dataset.si].thickness = +el.value || 4))));
  container.querySelectorAll(".ps-tk").forEach((el) => (el.onchange = () => emit((d) => (d.kind.shells[+el.dataset.si].temp_k = +el.value || 293))));
  container.querySelectorAll(".ps-rm").forEach((el) => (el.onclick = () => emit((d) => { if (d.kind.shells.length > 1) d.kind.shells.splice(+el.dataset.si, 1); }, true)));
  const addS = container.querySelector(".ps-add");
  if (addS) addS.onclick = () => emit((d) => d.kind.shells.push({ thickness: 4.0, mat: 8, temp_k: 200 }), true);

  if (isScene) {
    container.querySelector(".orb-pro").onclick = () => invoke("set_orbit_velocity", { isProj: false, idx: sceneIdx, retrograde: false, factor: 1.0 }).then(applyState);
    container.querySelector(".orb-ret").onclick = () => invoke("set_orbit_velocity", { isProj: false, idx: sceneIdx, retrograde: true, factor: 1.0 }).then(applyState);
    container.querySelector(".orb-ell").onclick = () => invoke("set_orbit_velocity", { isProj: false, idx: sceneIdx, retrograde: false, factor: 0.84 }).then(applyState);
  }
}

function renderTargetParametric(root, header) {
  const selIdx = state.selection?.kind === "target" ? state.selection.idx : -1;
  root.innerHTML = `
    ${header}
    <div class="card">
      <div class="card-title"><span>Drag-Create Shape</span></div>
      <div class="shape-grid">
        ${catalog.target_shapes.map((s) => `<button class="gbtn btn-sm ${state.target_shape === s.id ? "active" : ""}" data-tsh="${s.id}">${esc(s.label.split(" ")[0])}</button>`).join("")}
      </div>
      <div class="section-hint">Click-drag on empty 2D viewport to draw this shape directly, or click Add Target below.</div>
      <div id="tgt-tpl-form" style="display:flex;flex-direction:column;gap:6px"></div>
      <button id="btn-add-tgt" class="gbtn btn-sm btn-emerald">+ Add Target to Scene</button>
    </div>

    <div class="card">
      <div class="card-title emerald"><span>Scene Targets (${state.targets.length})</span></div>
      <div class="obj-list">
        ${state.targets.map((t, i) => `
          <div class="obj-row ${selIdx === i ? "selected" : ""}" data-selt="${i}">
            <span class="obj-name">${esc(t.name)}</span>
            <button class="gbtn btn-sm" data-dupt="${i}" title="Duplicate">⧉</button>
            <button class="mini-x" data-delt="${i}">×</button>
          </div>`).join("") || `<div class="section-hint">No targets yet.</div>`}
      </div>
    </div>
    ${selIdx >= 0 && state.targets[selIdx] ? `<div class="card"><div class="card-title cyan"><span>Selected Target #${selIdx + 1}</span></div><div id="tgt-sel-form" style="display:flex;flex-direction:column;gap:6px"></div></div>` : ""}
  `;
  root.querySelectorAll("[data-tsh]").forEach((b) => (b.onclick = () => patchSettings({ target_shape: b.dataset.tsh }, true)));
  renderTargetForm($("tgt-tpl-form"), state.target_template, (dto, rb) => invoke("update_target_template", { dto }).then((s) => applyState(s, rb)), false, -1);
  $("btn-add-tgt").onclick = () => invoke("add_target_from_template").then(applyState);
  root.querySelectorAll("[data-selt]").forEach((el) => (el.onclick = () => invoke("select_object", { sel: { kind: "target", idx: +el.dataset.selt } }).then(applyState)));
  root.querySelectorAll("[data-dupt]").forEach((b) => (b.onclick = (e) => { e.stopPropagation(); invoke("duplicate_target", { idx: +b.dataset.dupt }).then(applyState); }));
  root.querySelectorAll("[data-delt]").forEach((b) => (b.onclick = (e) => { e.stopPropagation(); invoke("delete_target", { idx: +b.dataset.delt }).then(applyState); }));
  if (selIdx >= 0 && state.targets[selIdx]) {
    renderTargetForm($("tgt-sel-form"), state.targets[selIdx], (dto, rb) => invoke("update_scene_target", { idx: selIdx, dto }).then((s) => applyState(s, rb)), true, selIdx);
  }
}

function renderProjForm(container, dto, onChange, isScene, sceneIdx) {
  const isBp = dto.shape === "BLUEPRINT";
  const hasCore = dto.shape === "ASTEROID";
  container.innerHTML = `
    <input type="text" class="ginput pf-name" value="${esc(dto.name)}"/>
    <select class="gselect pf-shape">
      ${catalog.projectile_shapes.map((s) => `<option value="${esc(s.id)}"${s.id === dto.shape ? " selected" : ""}>${esc(s.label)}</option>`).join("")}
    </select>
    ${isBp
      ? `<div class="section-hint mono">Blueprint: ${esc(dto.bp_name || "Active CAD Warhead")}</div>`
      : `<select class="gselect pf-mat">${buildMatOptions(dto.mat)}</select>
         ${hasCore ? `<select class="gselect pf-cmat">${buildMatOptions(dto.core_mat)}</select>
         <div class="field"><span>Core Frac</span><input type="range" class="pf-cf" min="0.15" max="0.85" step="0.05" value="${dto.core_frac}"/><span class="val">${(dto.core_frac * 100).toFixed(0)}%</span></div>` : ""}
         <div class="field"><span>Length cm</span><input type="range" class="pf-len" min="1.5" max="60" step="0.5" value="${dto.length_cm}"/><span class="val">${dto.length_cm.toFixed(1)}</span></div>
         <div class="field"><span>Radius cm</span><input type="range" class="pf-rad" min="0.6" max="28" step="0.1" value="${dto.radius_cm}"/><span class="val">${dto.radius_cm.toFixed(1)}</span></div>`}
    <div class="row">
      <span class="dim">X</span><input type="number" class="ginput pf-x grow" step="0.5" value="${dto.x.toFixed(1)}"/>
      <span class="dim">Y</span><input type="number" class="ginput pf-y grow" step="0.5" value="${dto.y.toFixed(1)}"/>
    </div>
    <div class="field"><span>Speed km/s</span><input type="range" class="pf-spd" min="0" max="25" step="0.05" value="${dto.speed_kms}"/><span class="val">${dto.speed_kms.toFixed(2)}</span></div>
    <div class="field"><span>Angle deg</span><input type="range" class="pf-ang" min="-180" max="180" step="1" value="${dto.angle_deg}"/><span class="val">${Math.round(dto.angle_deg)}°</span></div>
    <div class="field"><span>Temp (K)</span><input type="range" class="pf-tmp" min="60" max="4500" step="20" value="${dto.temp_k}"/><span class="val">${Math.round(dto.temp_k)}</span></div>
    ${isScene ? `
      <div class="row-wrap">
        <button class="gbtn btn-sm orb-pro">Orbit CCW</button>
        <button class="gbtn btn-sm orb-ret">Orbit CW</button>
        <button class="gbtn btn-sm orb-ell">Elliptical</button>
      </div>` : ""}
  `;
  const emit = (mut, rb = false) => { const d = structuredClone(dto); mut(d); dto = d; onChange(d, rb); };
  container.querySelector(".pf-name").onchange = (e) => emit((d) => (d.name = e.target.value), true);
  container.querySelector(".pf-shape").onchange = (e) => emit((d) => (d.shape = e.target.value), true);
  container.querySelector(".pf-x").onchange = (e) => emit((d) => (d.x = +e.target.value || 0));
  container.querySelector(".pf-y").onchange = (e) => emit((d) => (d.y = +e.target.value || 0));
  if (container.querySelector(".pf-mat")) container.querySelector(".pf-mat").onchange = (e) => emit((d) => (d.mat = +e.target.value));
  if (container.querySelector(".pf-cmat")) container.querySelector(".pf-cmat").onchange = (e) => emit((d) => (d.core_mat = +e.target.value));
  bindClassSlider(container, ".pf-cf", (v) => `${(v * 100).toFixed(0)}%`, (v) => emit((d) => (d.core_frac = v)));
  bindClassSlider(container, ".pf-len", (v) => v.toFixed(1), (v) => emit((d) => (d.length_cm = v)));
  bindClassSlider(container, ".pf-rad", (v) => v.toFixed(1), (v) => emit((d) => (d.radius_cm = v)));
  bindClassSlider(container, ".pf-spd", (v) => v.toFixed(2), (v) => emit((d) => (d.speed_kms = v)));
  bindClassSlider(container, ".pf-ang", (v) => `${Math.round(v)}°`, (v) => emit((d) => (d.angle_deg = v)));
  bindClassSlider(container, ".pf-tmp", (v) => `${Math.round(v)}`, (v) => emit((d) => (d.temp_k = v)));
  if (isScene) {
    container.querySelector(".orb-pro").onclick = () => invoke("set_orbit_velocity", { isProj: true, idx: sceneIdx, retrograde: false, factor: 1.0 }).then(applyState);
    container.querySelector(".orb-ret").onclick = () => invoke("set_orbit_velocity", { isProj: true, idx: sceneIdx, retrograde: true, factor: 1.0 }).then(applyState);
    container.querySelector(".orb-ell").onclick = () => invoke("set_orbit_velocity", { isProj: true, idx: sceneIdx, retrograde: false, factor: 0.84 }).then(applyState);
  }
}

function renderProjParametric(root, header) {
  const selIdx = state.selection?.kind === "projectile" ? state.selection.idx : -1;
  root.innerHTML = `
    ${header}
    <div class="card">
      <div class="card-title amber"><span>Active Projectile / Sling</span></div>
      <div class="field">
        <span>Sling Mult</span>
        <input type="range" id="lf-mult" min="0.2" max="5" step="0.1" value="${state.live_fire_speed_mult}"/>
        <span class="val" id="lf-mult-v">${state.live_fire_speed_mult.toFixed(1)}×</span>
      </div>
      <div id="proj-tpl-form" style="display:flex;flex-direction:column;gap:6px"></div>
      <button id="btn-add-proj" class="gbtn btn-sm btn-emerald">+ Add Projectile to Scene</button>
    </div>

    <div class="card">
      <div class="card-title emerald"><span>Scene Projectiles (${state.projectiles.length})</span></div>
      <div class="obj-list">
        ${state.projectiles.map((p, i) => `
          <div class="obj-row ${selIdx === i ? "selected" : ""}" data-selp="${i}">
            <span class="obj-name">${esc(p.name)}</span>
            <span class="mono dim">${p.speed_kms.toFixed(2)} km/s</span>
            <button class="mini-x" data-delp="${i}">×</button>
          </div>`).join("") || `<div class="section-hint">No projectiles yet. Right-drag anywhere on viewport to sling-launch.</div>`}
      </div>
    </div>
    ${selIdx >= 0 && state.projectiles[selIdx] ? `<div class="card"><div class="card-title amber"><span>Selected Projectile #${selIdx + 1}</span></div><div id="proj-sel-form" style="display:flex;flex-direction:column;gap:6px"></div></div>` : ""}
  `;
  bindSlider("lf-mult", "lf-mult-v", (v) => `${v.toFixed(1)}×`, (v) => patchSettings({ live_fire_speed_mult: v }, false));
  renderProjForm($("proj-tpl-form"), state.proj_template, (dto, rb) => invoke("update_proj_template", { dto }).then((s) => applyState(s, rb)), false, -1);
  $("btn-add-proj").onclick = () => invoke("add_proj_from_template").then(applyState);
  root.querySelectorAll("[data-selp]").forEach((el) => (el.onclick = () => invoke("select_object", { sel: { kind: "projectile", idx: +el.dataset.selp } }).then(applyState)));
  root.querySelectorAll("[data-delp]").forEach((b) => (b.onclick = (e) => { e.stopPropagation(); invoke("delete_proj", { idx: +b.dataset.delp }).then(applyState); }));
  if (selIdx >= 0 && state.projectiles[selIdx]) {
    renderProjForm($("proj-sel-form"), state.projectiles[selIdx], (dto, rb) => invoke("update_scene_proj", { idx: selIdx, dto }).then((s) => applyState(s, rb)), true, selIdx);
  }
}

function bindSlider(id, valId, fmt, onVal) {
  const el = $(id), vEl = $(valId);
  if (!el) return;
  el.oninput = () => { const v = +el.value; if (vEl) vEl.textContent = fmt(v); onVal(v); };
}

function bindClassSlider(root, sel, fmt, onVal) {
  const el = root.querySelector(sel);
  if (!el) return;
  const vEl = el.parentElement?.querySelector(".val");
  el.oninput = () => { const v = +el.value; if (vEl) vEl.textContent = fmt(v); onVal(v); };
}

// ============================================================================
// SCENARIO BROWSER & WELCOME LAUNCHER
// ============================================================================
function initStaticCatalog() {
  $("brand-ver").textContent = `v${catalog.version}`;
  catalog.materials.forEach((m) => matByIdx.set(m.idx, m));

  $("sel-preset").innerHTML = catalog.scenarios.map((s) => `<option value="${s.idx}">${esc(s.title)}</option>`).join("");
  $("scen-cats").innerHTML = catalog.scenario_categories
    .map((c) => `<button data-scat="${c.id}" class="${c.id === 0 ? "active" : ""}">${esc(c.label)}</button>`)
    .join("");
  $("scen-cats").querySelectorAll("button").forEach((b) => {
    b.onclick = () => {
      scenCatFilter = +b.dataset.scat;
      $("scen-cats").querySelectorAll("button").forEach((x) => x.classList.toggle("active", +x.dataset.scat === scenCatFilter));
      renderScenarioGrid();
    };
  });
  $("scen-search").oninput = renderScenarioGrid;

  const featured = [0, 1, 2, 8, 12, 15];
  $("welcome-presets").innerHTML = featured.map((idx) => {
    const s = catalog.scenarios[idx];
    if (!s) return "";
    return `<button class="w-tile" data-wscen="${idx}"><strong>${esc(s.title)}</strong><span>${esc(s.description.slice(0, 68))}…</span></button>`;
  }).join("");
  $("welcome-presets").querySelectorAll("[data-wscen]").forEach((b) => {
    b.onclick = () => invoke("load_preset", { idx: +b.dataset.wscen }).then(applyState);
  });
}

function renderScenarioGrid() {
  const q = $("scen-search").value.trim().toLowerCase();
  const list = catalog.scenarios.filter((s) =>
    (scenCatFilter === 0 || s.cat === scenCatFilter) &&
    (!q || s.title.toLowerCase().includes(q) || s.description.toLowerCase().includes(q))
  );
  $("scen-grid").innerHTML = list.map((s) => `
    <button class="scen-card ${state?.preset_idx === s.idx ? "active" : ""}" data-pickscen="${s.idx}">
      <strong>${esc(s.title)}</strong>
      <p>${esc(s.description)}</p>
    </button>
  `).join("");
  $("scen-grid").querySelectorAll("[data-pickscen]").forEach((b) => {
    b.onclick = () => {
      $("modal-scenarios").classList.add("hidden");
      invoke("load_preset", { idx: +b.dataset.pickscen }).then(applyState);
    };
  });
}

// ============================================================================
// REAL-TIME BINARY FRAME LOOP & HUD UPDATE
// ============================================================================
function overlaySignature(meta, w, h, drawer) {
  if (meta.phase === "running" && (!meta.paused || meta.tl_playing)) return "";
  return JSON.stringify([
    w, h, drawer, meta.phase, meta.scene_rev,
    meta.handles, meta.trajs, meta.drag_preview,
    meta.laser, meta.grav_well, meta.vectors,
    meta.caliper, meta.gauges?.markers, meta.triad,
  ]);
}

async function frameLoop() {
  try {
    if (pendingMove && !isInCad()) {
      const m = pendingMove;
      pendingMove = null;
      await invoke("pointer_move", m);
    }

    const w = Math.max(64, Math.round(simCv.clientWidth || window.innerWidth));
    const h = Math.max(64, Math.round(simCv.clientHeight || window.innerHeight));
    const force = forceNextFrame;
    forceNextFrame = false;

    const buf = await invoke("tick_frame", { width: w, height: h, force });
    const dv = new DataView(buf);
    const fw = dv.getUint32(0, true);
    const fh = dv.getUint32(4, true);
    const metaLen = dv.getUint32(8, true);
    const meta = JSON.parse(textDec.decode(new Uint8Array(buf, 12, metaLen)));
    lastMeta = meta;

    if (fw > 0 && fh > 0 && !isInCad()) {
      if (simCv.width !== fw || simCv.height !== fh) {
        simCv.width = fw;
        simCv.height = fh;
        imgDataCache = simCtx.createImageData(fw, fh);
      }
      imgDataCache.data.set(new Uint8Array(buf, 12 + metaLen, fw * fh * 4));
      simCtx.putImageData(imgDataCache, 0, 0);
    }

    if (!isInCad()) {
      const sig = overlaySignature(meta, w, h, drawerOpen);
      if (sig === "" || sig !== lastOvSig) {
        lastOvSig = sig;
        if (ovCv.width !== w || ovCv.height !== h) {
          ovCv.width = w;
          ovCv.height = h;
        }
        drawViewportOverlays(ovCtx, w, h, meta, drawerOpen);
      }
    }

    updateLiveHud(meta, w, h);

    if (state && meta.scene_rev !== lastRenderedRev) {
      const fresh = await invoke("get_state");
      applyState(fresh, true);
    }
  } catch (err) {
    console.error("tick_frame error:", err);
  }

  const active = Boolean(
    pendingMove || simDragging || lastMeta?.bake || lastMeta?.toast ||
    (lastMeta?.phase === "running" && (!lastMeta?.paused || lastMeta?.tl_playing)) ||
    (lastMeta?.phase === "baked" && lastMeta?.baked_playing)
  );
  if (active) {
    requestAnimationFrame(frameLoop);
  } else {
    loopRunning = false;
    idleTimer = setTimeout(() => {
      idleTimer = null;
      wakeLoop();
    }, 55);
  }
}

function updateLiveHud(meta, vw, vh) {
  const inCad = isInCad();
  const modalsOpen = !$("modal-scenarios").classList.contains("hidden") || !$("modal-help").classList.contains("hidden");
  $("welcome-card").classList.toggle("hidden", inCad || modalsOpen || meta.phase !== "staging" || meta.pts > 0);

  // Contextual top dock buttons (avoid full re-render every frame)
  const detBtn = $("dk-det");
  if (detBtn) detBtn.classList.toggle("hidden", !meta.has_energetics);
  const gifBtn = $("dk-gif");
  if (gifBtn) {
    gifBtn.textContent = meta.gif_rec ? `⏹ ${meta.gif_frames}f` : "● GIF";
    gifBtn.classList.toggle("btn-rose-tint", meta.gif_rec);
  }
  if (meta.phase === "baked") {
    const playBtn = $("btn-play");
    playBtn.textContent = meta.baked_playing ? "⏸ Pause" : "▶ Play";
    playBtn.className = meta.baked_playing ? "gbtn btn-amber" : "gbtn btn-emerald";
    const bpPlay = $("bp-play");
    bpPlay.textContent = meta.baked_playing ? "⏸" : "▶";
    bpPlay.className = `gbtn btn-sm icon-btn ${meta.baked_playing ? "btn-amber" : "btn-emerald"}`;
  }

  // Colorbar
  const cb = $("colorbar");
  const vm = catalog.vis_modes[meta.vis_idx];
  if (!inCad && vm?.bar) {
    cb.classList.remove("hidden");
    $("cb-title").textContent = vm.bar.title;
    $("cb-min").textContent = vm.bar.min;
    $("cb-mid").textContent = vm.bar.mid;
    $("cb-max").textContent = vm.bar.max;
    $("cb-grad").style.background = `linear-gradient(90deg, ${vm.bar.stops.map(rgbCss).join(",")})`;
  } else {
    cb.classList.add("hidden");
  }

  // Witness gauge oscilloscope
  const gh = $("gauge-hud");
  if (!inCad && meta.gauges) {
    gh.classList.remove("hidden");
    $("gauge-title").textContent = `WITNESS GAUGES — ${meta.gauges.channel_label}`;
    drawGaugeOscilloscope($("gauge-canvas"), meta.gauges);
    $("gauge-legend").innerHTML = meta.gauges.series.slice(0, 4)
      .map((s) => `<span style="color:${rgbCss(s.color)}">G${s.id}: ${s.latest >= 0 ? "+" : ""}${s.latest.toFixed(1)}</span>`)
      .join("");
  } else {
    gh.classList.add("hidden");
  }

  // Telemetry sparkline
  const th = $("telem-hud");
  if (!inCad && meta.hud_hist) {
    th.classList.remove("hidden");
    $("telem-peaks").textContent = `${meta.hud_hist.max_p.toFixed(1)} GPa`;
    $("telem-det").textContent = meta.hud_hist.det ? `Det ${meta.hud_hist.det}` : "";
    drawTelemetrySparkline($("telem-canvas"), meta.hud_hist);
  } else {
    th.classList.add("hidden");
  }

  // Sidebar live peak stats
  const ls = $("live-session-stats");
  if (ls) {
    ls.textContent = `Peak: ${meta.peak_p_gpa.toFixed(1)} GPa | ${meta.peak_v_kms.toFixed(2)} km/s (Det ${meta.det} · Spall ${meta.spall} · Melt ${meta.melt})`;
    if (meta.energy) {
      $("eb-ke").style.width = `${meta.energy[0].toFixed(1)}%`;
      $("eb-ie").style.width = `${meta.energy[1].toFixed(1)}%`;
      $("eb-ee").style.width = `${meta.energy[2].toFixed(1)}%`;
    }
  }

  // Pooled particle inspector probe cards (reuse DOM + transform3d for crisp zero-flicker text)
  const probes = (!inCad && meta.probes?.length) ? meta.probes : [];
  for (let i = 0; i < probeNodes.length; i++) {
    const slot = probeNodes[i];
    const p = probes[i];
    if (!p) {
      if (slot.vis) {
        slot.root.classList.add("hidden");
        slot.vis = false;
      }
      continue;
    }
    if (!slot.vis) {
      slot.root.classList.remove("hidden");
      slot.vis = true;
    }
    slot.root.classList.toggle("pinned", Boolean(p.pinned));
    const headTxt = `${p.pinned ? "📌 " : ""}#${p.idx} ${p.mat}${p.det_state === 2 ? " [GAS]" : ""}`;
    const l1Txt = `|v| ${p.speed_kms.toFixed(2)} km/s · ρ ${p.rho.toFixed(2)}`;
    const l2Txt = `P ${p.press_gpa >= 0 ? "+" : ""}${p.press_gpa.toFixed(2)} GPa · T ${Math.round(p.temp_k)} K`;
    const l3Txt = `Dmg ${p.damage_pct.toFixed(0)}% · εp ${p.strain.toFixed(3)}`;
    const key = `${headTxt}|${l1Txt}|${l2Txt}|${l3Txt}`;
    if (slot.key !== key) {
      slot.key = key;
      slot.head.textContent = headTxt;
      slot.l1.textContent = l1Txt;
      slot.l2.textContent = l2Txt;
      slot.l3.textContent = l3Txt;
    }
    const left = Math.round(Math.min(vw - 210, Math.max(12, p.sx + 16)));
    const top = Math.round(Math.min(vh - 144, Math.max(68, p.sy - 28)));
    const tf = `translate3d(${left}px, ${top}px, 0)`;
    if (slot.pos !== tf) {
      slot.pos = tf;
      slot.root.style.transform = tf;
    }
  }

  // Bottom progress / zero-lag baked player / timeline bar
  const barBake = $("bar-bake");
  const barBaked = $("bar-baked");
  const barTl = $("bar-timeline");
  const wm = $("baked-watermark");
  if (meta.bake) {
    barBake.classList.remove("hidden");
    barBaked.classList.add("hidden");
    barTl.classList.add("hidden");
    wm.classList.add("hidden");
    const pct = Math.min(100, (meta.bake.done / Math.max(1, meta.bake.total)) * 100);
    $("bake-label").textContent = meta.bake.auto_mp4 ? "BAKING MP4" : "BAKING MOVABLE AREA";
    $("bake-fill").style.width = `${pct.toFixed(1)}%`;
    $("bake-stat").textContent = `${meta.bake.done}/${meta.bake.total}f (${pct.toFixed(0)}%) · ${meta.bake.elapsed_s.toFixed(1)}s`;
  } else if (!inCad && meta.phase === "baked" && meta.baked_len > 0) {
    barBake.classList.add("hidden");
    barBaked.classList.remove("hidden");
    barTl.classList.add("hidden");
    wm.classList.remove("hidden");
    $("baked-tag").textContent = meta.baked_is_3d ? "3D MOVABLE" : "2D MOVABLE";
    const sl = $("bp-slider");
    sl.max = String(Math.max(0, meta.baked_len - 1));
    if (document.activeElement !== sl) sl.value = String(meta.baked_idx);
    $("bp-stat").textContent = `F ${meta.baked_idx + 1}/${meta.baked_len} · ${meta.time_us.toFixed(1)} µs (${meta.baked_mem_mb.toFixed(1)} MB)`;
    wm.textContent = `PRE-RENDERED ${meta.baked_is_3d ? "3D" : "2D"} · ${meta.baked_name} (${meta.baked_len}f @ ${meta.baked_fps} FPS) · ZERO PHYSICS`;
  } else if (!inCad && meta.phase === "running" && meta.tl_len > 1) {
    barBake.classList.add("hidden");
    barBaked.classList.add("hidden");
    barTl.classList.remove("hidden");
    wm.classList.add("hidden");
    $("tl-tag").textContent = meta.sim_dim === "3d" ? "3D REPLAY" : "REPLAY";
    const tlPlay = $("tl-play");
    tlPlay.textContent = meta.tl_playing ? "⏸" : "▶";
    tlPlay.className = `gbtn btn-sm icon-btn ${meta.tl_playing ? "btn-amber" : "btn-emerald"}`;
    const sl = $("tl-slider");
    sl.max = String(meta.tl_len - 1);
    if (document.activeElement !== sl) sl.value = String(meta.tl_idx);
    $("tl-stat").textContent = `t ${meta.time_us.toFixed(1)} µs · KF ${meta.tl_idx + 1}/${meta.tl_len}`;
    $("tl-resume").classList.toggle("hidden", !meta.tl_branched);
  } else {
    barBake.classList.add("hidden");
    barBaked.classList.add("hidden");
    barTl.classList.add("hidden");
    wm.classList.add("hidden");
  }

  // Toast
  const toastEl = $("toast");
  if (meta.toast) {
    toastEl.classList.remove("hidden");
    toastEl.textContent = `✓ ${meta.toast.msg}`;
    toastEl.style.opacity = String(meta.toast.alpha);
  } else {
    toastEl.classList.add("hidden");
  }

  // Status bar
  const ph = $("st-phase");
  if (meta.bake) { ph.textContent = "⚙ BAKING"; ph.className = "pill pill-violet"; }
  else if (meta.phase === "baked") { ph.textContent = "BAKED · ZERO-LAG"; ph.className = "pill pill-violet"; }
  else if (meta.phase === "staging") { ph.textContent = "• STAGING"; ph.className = "pill pill-emerald"; }
  else if (meta.paused) { ph.textContent = "⏸ PAUSED"; ph.className = "pill pill-amber"; }
  else { ph.textContent = "▶ RUNNING"; ph.className = "pill pill-cyan"; }

  const toolInfo = TOOLS.find((t) => t.id === state?.active_tool);
  $("st-tool").classList.toggle("hidden", meta.phase === "baked");
  if (toolInfo) $("st-tool").textContent = `${toolInfo.label} (${toolInfo.key})`;
  $("st-gif").classList.toggle("hidden", !meta.gif_rec);
  $("st-gif").textContent = `• REC GIF ${meta.gif_frames}f`;

  if (meta.phase === "baked") {
    $("st-cursor").textContent = meta.baked_is_3d ? "Drag: Orbit · Shift/Right: Pan · Scroll: Zoom (0 physics)" : "Drag: Pan · Scroll: Zoom (0 physics)";
    $("st-metrics").textContent = `${meta.baked_is_3d ? "3D" : "2D"} Baked | ${meta.pts} pts | F ${meta.baked_idx + 1}/${meta.baked_len} | t ${meta.time_us.toFixed(1)} µs | ${Math.round(meta.fps)} FPS | phys 0.0 ms | ren ${meta.ren_ms.toFixed(1)} ms`;
  } else {
    if (meta.sim_dim === "3d") {
      $("st-cursor").textContent = meta.hover ? `3D (${meta.hover.map((n) => (n >= 0 ? "+" : "") + n.toFixed(1)).join(", ")}) cm` : "Left: Orbit · Shift/Mid: Pan · Right: Fire";
    } else {
      $("st-cursor").textContent = meta.hover ? `(${meta.hover.map((n) => (n >= 0 ? "+" : "") + n.toFixed(1)).join(", ")}) cm` : "Cursor (--, --) cm";
    }
    const modeTag = meta.sim_dim === "3d"
      ? (state?.use_vulkan_gpu && catalog.gpu3d_available ? "3D · Vulkan" : "3D · CPU")
      : (state?.use_vulkan_gpu && catalog.gpu_available ? "2D · Vulkan" : "2D · CPU");
    $("st-metrics").textContent = `${modeTag} | ${meta.pts} pts | t ${meta.time_us.toFixed(1)} µs | dt ${Math.round(meta.dt_ns)} ns | ${Math.round(meta.fps)} FPS | phys ${meta.phys_ms.toFixed(1)} ms | ren ${meta.ren_ms.toFixed(1)} ms`;
  }
}

// ============================================================================
// GLOBAL EVENTS, POINTER INPUT & LIQUID SPECULAR TRACKING
// ============================================================================
function bindGlobalControls() {
  $("btn-drawer").onclick = () => {
    drawerOpen = !drawerOpen;
    document.body.classList.toggle("drawer-collapsed", !drawerOpen);
    $("btn-drawer").classList.toggle("active", drawerOpen);
    lastOvSig = "";
    if (isInCad()) cad.render(); else wakeLoop();
  };

  $("seg-dim").querySelectorAll("button").forEach((b) => {
    b.onclick = () => invoke("set_sim_dimension", { dim: b.dataset.dim }).then((s) => { applyState(s, true); wakeLoop(); });
  });
  $("seg-tab").querySelectorAll("button").forEach((b) => {
    b.onclick = () => patchSettings({ tab: b.dataset.tab }, true);
  });
  $("seg-res").querySelectorAll("button").forEach((b) => {
    b.onclick = () => patchSettings({ resolution: b.dataset.res }, true);
  });
  $("sel-preset").onchange = (e) => invoke("load_preset", { idx: +e.target.value }).then((s) => { applyState(s, true); wakeLoop(); });

  $("btn-play").onclick = () => runTransport("play_toggle");
  $("btn-step").onclick = () => runTransport("step");
  $("btn-edit").onclick = () => runTransport("edit");
  $("btn-undo").onclick = () => runTransport("undo");
  $("btn-redo").onclick = () => runTransport("redo");
  $("btn-clear").onclick = () => runTransport("clear");
  $("btn-fit").onclick = () => isInCad() ? (cad.fit(), cad.render()) : runTransport("fit");
  $("btn-caliper").onclick = () => patchSettings({ caliper_mode: !state.caliper_mode }, true);
  $("btn-png").onclick = () => runTransport("export_png");
  $("btn-gauge-clear").onclick = () => runTransport("clear_gauges");

  $("btn-scenarios").onclick = () => { renderScenarioGrid(); $("modal-scenarios").classList.remove("hidden"); $("scen-search").focus(); };
  $("btn-help").onclick = () => $("modal-help").classList.toggle("hidden");
  document.querySelectorAll(".modal-close").forEach((b) => (b.onclick = () => $(b.dataset.close).classList.add("hidden")));
  document.querySelectorAll(".modal-backdrop").forEach((m) => (m.onclick = (e) => { if (e.target === m) m.classList.add("hidden"); }));

  $("w-browse").onclick = () => { renderScenarioGrid(); $("modal-scenarios").classList.remove("hidden"); };
  $("w-cad-proj").onclick = () => patchSettings({ tab: "projectiles", proj_submode: "cad" }, true);
  $("w-cad-tgt").onclick = () => patchSettings({ tab: "targets", target_submode: "cad" }, true);
  $("w-mode-3d").onclick = () => invoke("set_sim_dimension", { dim: "3d" }).then(applyState);

  // Bottom scrubber bars
  $("btn-bake-cancel").onclick = () => runTransport("cancel_bake");
  $("bp-first").onclick = () => invoke("scrub_baked", { idx: 0 }).then(wakeLoop);
  $("bp-prev").onclick = () => invoke("step_timeline", { delta: -1 }).then(wakeLoop);
  $("bp-play").onclick = () => runTransport("play_toggle");
  $("bp-next").onclick = () => invoke("step_timeline", { delta: 1 }).then(wakeLoop);
  $("bp-last").onclick = () => invoke("scrub_baked", { idx: Math.max(0, (lastMeta?.baked_len || 1) - 1) }).then(wakeLoop);
  $("bp-loop").onclick = () => patchSettings({ baked_loop: !state.baked_loop }, false);
  $("bp-slider").oninput = (e) => invoke("scrub_baked", { idx: +e.target.value }).then(wakeLoop);
  $("bp-speeds").querySelectorAll("button").forEach((b) => (b.onclick = () => patchSettings({ baked_speed: +b.dataset.spd }, false)));
  $("bp-mp4").onclick = () => runTransport("export_mp4");
  $("bp-rplay").onclick = () => runTransport("save_rplay");
  $("bp-html").onclick = () => runTransport("export_html");
  $("bp-exit").onclick = () => runTransport("exit_baked");

  $("tl-first").onclick = () => invoke("scrub_timeline", { idx: 0 }).then(wakeLoop);
  $("tl-prev").onclick = () => invoke("step_timeline", { delta: -1 }).then(wakeLoop);
  $("tl-play").onclick = () => runTransport("tl_play_toggle");
  $("tl-slider").oninput = (e) => invoke("scrub_timeline", { idx: +e.target.value }).then(wakeLoop);
  $("tl-next").onclick = () => invoke("step_timeline", { delta: 1 }).then(wakeLoop);
  $("tl-last").onclick = () => invoke("scrub_timeline", { idx: Math.max(0, (lastMeta?.tl_len || 1) - 1) }).then(wakeLoop);
  $("tl-speeds").querySelectorAll("button").forEach((b) => (b.onclick = () => patchSettings({ tl_speed: +b.dataset.spd }, false)));
  $("tl-resume").onclick = () => runTransport("tl_resume");
  $("tl-gif").onclick = () => runTransport("replay_gif");
  $("tl-mp4").onclick = () => runTransport("export_mp4");

  // Main continuum viewport pointer / wheel controls (coalesced 1 pointermove per frame)
  simCv.addEventListener("contextmenu", (e) => e.preventDefault());
  simCv.addEventListener("wheel", (e) => {
    e.preventDefault();
    const r = simCv.getBoundingClientRect();
    invoke("wheel_zoom", { x: e.clientX - r.left, y: e.clientY - r.top, w: r.width, h: r.height, deltaY: e.deltaY }).then(wakeLoop);
  }, { passive: false });
  simCv.addEventListener("pointerdown", (e) => {
    simDragging = true;
    simCv.setPointerCapture(e.pointerId);
    const r = simCv.getBoundingClientRect();
    invoke("pointer_down", { x: e.clientX - r.left, y: e.clientY - r.top, w: r.width, h: r.height, button: e.button, shift: e.shiftKey, alt: e.altKey }).then(wakeLoop);
  });
  simCv.addEventListener("pointermove", (e) => {
    const r = simCv.getBoundingClientRect();
    pendingMove = { x: e.clientX - r.left, y: e.clientY - r.top, w: r.width, h: r.height, shift: e.shiftKey };
    wakeLoop();
  });
  simCv.addEventListener("pointerup", (e) => {
    simDragging = false;
    pendingMove = null;
    const r = simCv.getBoundingClientRect();
    invoke("pointer_up", { x: e.clientX - r.left, y: e.clientY - r.top, w: r.width, h: r.height }).then(wakeLoop);
  });
  simCv.addEventListener("pointercancel", () => { simDragging = false; pendingMove = null; });
  simCv.addEventListener("pointerleave", () => {
    pendingMove = null;
    invoke("pointer_leave").then(wakeLoop);
  });
  window.addEventListener("resize", () => { forceNextFrame = true; lastOvSig = ""; if (isInCad()) cad.render(); else wakeLoop(); });

  // Keyboard shortcuts matching rssim studio bindings
  window.addEventListener("keydown", (e) => {
    const tag = document.activeElement?.tagName;
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") {
      if (e.key === "Escape") document.activeElement.blur();
      return;
    }
    const cmd = e.ctrlKey || e.metaKey;
    if (e.key === "F1" || (e.key === "?" && e.shiftKey)) { e.preventDefault(); $("modal-help").classList.toggle("hidden"); return; }
    if (e.key === "F3") { e.preventDefault(); invoke("set_sim_dimension", { dim: state.sim_dim === "3d" ? "2d" : "3d" }).then(applyState); return; }
    if (e.key === "F12") { e.preventDefault(); runTransport("export_png"); return; }
    if (e.key === "Tab") { e.preventDefault(); $("btn-drawer").click(); return; }
    if (e.key === "Escape") {
      $("modal-scenarios").classList.add("hidden");
      $("modal-help").classList.add("hidden");
      if (lastMeta?.bake) runTransport("cancel_bake");
      return;
    }
    if (cmd && e.key.toLowerCase() === "z") { e.preventDefault(); runTransport(e.shiftKey ? "redo" : "undo"); return; }
    if (cmd && e.key.toLowerCase() === "y") { e.preventDefault(); runTransport("redo"); return; }
    if (cmd && e.key.toLowerCase() === "s") {
      e.preventDefault();
      if (isInCad()) {
        const k = activeCadKind();
        const info = k === "target" ? state.target_cad : state.proj_cad;
        invoke("cad_op", { kind: k, op: { op: "save", name: info.name } }).then(applyState);
      } else {
        invoke("save_scene", { name: sceneSaveName }).then(applyState);
      }
      return;
    }
    if (e.code === "Space") { e.preventDefault(); runTransport("play_toggle"); return; }
    if (isInCad()) return;
    const k = e.key.toLowerCase();
    if (k === "r") runTransport("edit");
    else if (k === "s") runTransport("step");
    else if (k === "c") runTransport("clear");
    else if (k === "f") runTransport("fit");
    else if (k === "d") runTransport(e.shiftKey ? "detonate_cursor" : "detonate");
    else if (k === "i") runTransport("pin_probe");
    else if (k === "m") patchSettings({ caliper_mode: !state.caliper_mode }, true);
    else if (k === "v") patchSettings({ show_vel_vectors: !state.show_vel_vectors }, true);
    else if (k === "q") patchSettings({ active_tool: "interact" }, false);
    else if (k === "b") patchSettings({ active_tool: "brush" }, false);
    else if (k === "e") patchSettings({ active_tool: "erase" }, false);
    else if (k === "l") patchSettings({ active_tool: "laser" }, false);
    else if (k === "g") patchSettings({ active_tool: "gravity" }, false);
    else if (k === "x") patchSettings({ active_tool: "blast" }, false);
    else if (e.key === "[") patchSettings({ tool_radius: Math.max(0.8, state.tool_radius - 0.6) }, false);
    else if (e.key === "]") patchSettings({ tool_radius: Math.min(22.0, state.tool_radius + 0.6) }, false);
    else if (e.key === "ArrowLeft") invoke("step_timeline", { delta: -1 }).then(wakeLoop);
    else if (e.key === "ArrowRight") invoke("step_timeline", { delta: 1 }).then(wakeLoop);
    else if (e.key === "Delete") runTransport("delete_selected");
    else if (e.key >= "1" && e.key <= "8") patchSettings({ vis_idx: +e.key - 1 }, true);
  });
}

async function boot() {
  cad = new CadViewport(cadCv, invoke, getMatColor, (st) => applyState(st, true), () => drawerOpen);
  cad.onPickMat = (m) => { cad.mat = m; cad.tool = "brush"; renderDrawer(); };

  catalog = await invoke("get_catalog");
  initStaticCatalog();
  bindGlobalControls();
  const initial = await invoke("get_state");
  applyState(initial, true);
  wakeLoop();
}

boot();
