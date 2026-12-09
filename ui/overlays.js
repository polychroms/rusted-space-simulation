export function drawViewportOverlays(ctx, w, h, meta, drawerOpen) {
  ctx.clearRect(0, 0, w, h);
  if (!meta) return;

  // Predicted staging orbital / ballistic trajectories
  if (meta.trajs && meta.trajs.length) {
    ctx.save();
    for (const tr of meta.trajs) {
      if (tr.pts.length < 2) continue;
      ctx.beginPath();
      ctx.moveTo(tr.pts[0][0], tr.pts[0][1]);
      for (let i = 1; i < tr.pts.length; i++) ctx.lineTo(tr.pts[i][0], tr.pts[i][1]);
      ctx.setLineDash([6, 5]);
      ctx.lineWidth = tr.is_proj ? 1.8 : 1.4;
      ctx.strokeStyle = tr.is_proj ? "rgba(251,191,73,0.72)" : "rgba(86,212,255,0.58)";
      ctx.stroke();
      ctx.setLineDash([]);
      if (tr.impact) {
        const [ix, iy] = tr.impact;
        ctx.strokeStyle = "rgba(251,113,133,0.92)";
        ctx.lineWidth = 1.8;
        ctx.beginPath();
        ctx.arc(ix, iy, 7, 0, Math.PI * 2);
        ctx.stroke();
        ctx.beginPath();
        ctx.moveTo(ix - 10, iy); ctx.lineTo(ix + 10, iy);
        ctx.moveTo(ix, iy - 10); ctx.lineTo(ix, iy + 10);
        ctx.stroke();
      }
    }
    ctx.restore();
  }

  // Staging body selection rings & draggable velocity handles
  if (meta.handles && meta.handles.length) {
    ctx.save();
    ctx.font = "600 10.5px 'SF Mono', ui-monospace, Menlo, monospace";
    for (const hd of meta.handles) {
      if (hd.selected) {
        ctx.strokeStyle = hd.is_proj ? "rgba(251,191,73,0.85)" : "rgba(86,212,255,0.85)";
        ctx.lineWidth = 1.5;
        ctx.setLineDash([5, 4]);
        ctx.beginPath();
        ctx.arc(hd.x, hd.y, hd.r_px, 0, Math.PI * 2);
        ctx.stroke();
        ctx.setLineDash([]);
      }
      if (hd.has_vel) {
        const col = hd.is_proj ? "#fbbf49" : "#56d4ff";
        ctx.strokeStyle = col;
        ctx.lineWidth = 2.2;
        ctx.beginPath();
        ctx.moveTo(hd.x, hd.y);
        ctx.lineTo(hd.tx, hd.ty);
        ctx.stroke();
        ctx.fillStyle = col;
        ctx.beginPath();
        ctx.arc(hd.tx, hd.ty, 4.5, 0, Math.PI * 2);
        ctx.fill();
        ctx.strokeStyle = "rgba(255,255,255,0.85)";
        ctx.lineWidth = 1;
        ctx.stroke();
        ctx.fillText(`${hd.speed_kms.toFixed(2)} km/s`, hd.tx + 9, hd.ty - 5);
      }
    }
    ctx.restore();
  }

  // Live drag preview (sling launcher / parametric target creation)
  if (meta.drag_preview) {
    const d = meta.drag_preview;
    ctx.save();
    ctx.strokeStyle = d.kind === "sling" ? "#fbbf49" : "#56d4ff";
    ctx.fillStyle = "rgba(86,212,255,0.12)";
    ctx.lineWidth = 2;
    if (d.kind === "sling") {
      ctx.beginPath();
      ctx.moveTo(d.x0, d.y0);
      ctx.lineTo(d.x1, d.y1);
      ctx.stroke();
      ctx.strokeStyle = "#56d4ff";
      ctx.beginPath();
      ctx.arc(d.x0, d.y0, 9, 0, Math.PI * 2);
      ctx.stroke();
    } else if (d.kind === "line") {
      ctx.beginPath();
      ctx.moveTo(d.x0, d.y0);
      ctx.lineTo(d.x1, d.y1);
      ctx.stroke();
    } else if (d.kind === "circle") {
      const r = Math.hypot(d.x1 - d.x0, d.y1 - d.y0);
      ctx.beginPath();
      ctx.arc(d.x0, d.y0, r, 0, Math.PI * 2);
      ctx.fill();
      ctx.stroke();
    } else if (d.kind === "ellipse") {
      const cx = 0.5 * (d.x0 + d.x1), cy = 0.5 * (d.y0 + d.y1);
      ctx.beginPath();
      ctx.ellipse(cx, cy, Math.abs(d.x1 - d.x0) * 0.5, Math.abs(d.y1 - d.y0) * 0.5, 0, 0, Math.PI * 2);
      ctx.fill();
      ctx.stroke();
    } else {
      const x = Math.min(d.x0, d.x1), y = Math.min(d.y0, d.y1);
      const rw = Math.abs(d.x1 - d.x0), rh = Math.abs(d.y1 - d.y0);
      ctx.fillRect(x, y, rw, rh);
      ctx.strokeRect(x, y, rw, rh);
    }
    ctx.font = "600 11px 'SF Mono', ui-monospace, Menlo, monospace";
    ctx.fillStyle = d.kind === "sling" ? "#fde68a" : "#bae6fd";
    ctx.fillText(d.label, d.x1 + 10, d.y1 - 8);
    ctx.restore();
  }

  // Velocity vector flow arrows
  if (meta.vectors && meta.vectors.length) {
    ctx.save();
    ctx.lineWidth = 1.25;
    for (const [x0, y0, x1, y1, spd] of meta.vectors) {
      const dx = x1 - x0, dy = y1 - y0;
      const len = Math.hypot(dx, dy) || 1;
      const ux = dx / len, uy = dy / len;
      ctx.strokeStyle = spd > 3.5 ? "rgba(255,230,110,0.82)" : "rgba(110,225,255,0.72)";
      ctx.beginPath();
      ctx.moveTo(x0, y0);
      ctx.lineTo(x1, y1);
      ctx.lineTo(x1 - ux * 3.8 - uy * 2.5, y1 - uy * 3.8 + ux * 2.5);
      ctx.moveTo(x1, y1);
      ctx.lineTo(x1 - ux * 3.8 + uy * 2.5, y1 - uy * 3.8 - ux * 2.5);
      ctx.stroke();
    }
    ctx.restore();
  }

  // Live thermal ablation laser beam
  if (meta.laser) {
    const [x0, y0, x1, y1] = meta.laser;
    ctx.save();
    ctx.lineCap = "round";
    ctx.strokeStyle = "rgba(255,80,30,0.38)";
    ctx.lineWidth = 8;
    ctx.beginPath(); ctx.moveTo(x0, y0); ctx.lineTo(x1, y1); ctx.stroke();
    ctx.strokeStyle = "rgba(255,220,120,0.92)";
    ctx.lineWidth = 2.6;
    ctx.beginPath(); ctx.moveTo(x0, y0); ctx.lineTo(x1, y1); ctx.stroke();
    ctx.fillStyle = "#fff";
    ctx.beginPath(); ctx.arc(x1, y1, 5.5, 0, Math.PI * 2); ctx.fill();
    ctx.restore();
  }

  // Live gravity vortex concentric rings
  if (meta.grav_well) {
    const [gx, gy, repel] = meta.grav_well;
    ctx.save();
    ctx.strokeStyle = repel ? "rgba(120,235,255,0.78)" : "rgba(196,132,252,0.78)";
    ctx.lineWidth = 1.6;
    for (const r of [16, 30, 46]) {
      ctx.beginPath(); ctx.arc(gx, gy, r, 0, Math.PI * 2); ctx.stroke();
    }
    ctx.restore();
  }

  // Witness gauge markers
  if (meta.gauges && meta.gauges.markers.length) {
    ctx.save();
    ctx.font = "700 10.5px 'SF Mono', ui-monospace, Menlo, monospace";
    for (const m of meta.gauges.markers) {
      const col = `rgb(${m.color[0]},${m.color[1]},${m.color[2]})`;
      const r = 6;
      ctx.strokeStyle = col;
      ctx.lineWidth = 1.8;
      ctx.beginPath();
      ctx.moveTo(m.x, m.y - r); ctx.lineTo(m.x + r, m.y);
      ctx.lineTo(m.x, m.y + r); ctx.lineTo(m.x - r, m.y);
      ctx.closePath(); ctx.stroke();
      ctx.fillStyle = "#fff";
      ctx.beginPath(); ctx.arc(m.x, m.y, 1.8, 0, Math.PI * 2); ctx.fill();
      ctx.fillStyle = col;
      ctx.fillText(`G${m.id}`, m.x + 8, m.y - 6);
    }
    ctx.restore();
  }

  // Ballistic Caliper & RHAe line overlay
  if (meta.caliper) {
    const c = meta.caliper;
    ctx.save();
    const col = "#6ee7b7";
    ctx.strokeStyle = col;
    ctx.lineWidth = 2;
    ctx.beginPath(); ctx.moveTo(c.x0, c.y0); ctx.lineTo(c.x1, c.y1); ctx.stroke();
    const dx = c.x1 - c.x0, dy = c.y1 - c.y0, len = Math.hypot(dx, dy);
    if (len > 2) {
      const px = (-dy / len) * 7, py = (dx / len) * 7;
      ctx.beginPath();
      ctx.moveTo(c.x0 - px, c.y0 - py); ctx.lineTo(c.x0 + px, c.y0 + py);
      ctx.moveTo(c.x1 - px, c.y1 - py); ctx.lineTo(c.x1 + px, c.y1 + py);
      ctx.stroke();
    }
    ctx.fillStyle = "#fff";
    ctx.beginPath(); ctx.arc(c.x0, c.y0, 3.2, 0, Math.PI * 2); ctx.fill();
    ctx.beginPath(); ctx.arc(c.x1, c.y1, 3.2, 0, Math.PI * 2); ctx.fill();

    const cw = 342, ch = 58;
    const mx = Math.max(12, Math.min(w - cw - 12, 0.5 * (c.x0 + c.x1) - cw * 0.5));
    const my = Math.max(70, Math.min(h - ch - 56, 0.5 * (c.y0 + c.y1) - ch - 12));
    ctx.fillStyle = "rgba(10, 18, 32, 0.80)";
    ctx.strokeStyle = "rgba(110, 231, 183, 0.60)";
    ctx.lineWidth = 1;
    roundRect(ctx, mx, my, cw, ch, 12);
    ctx.fill(); ctx.stroke();
    ctx.font = "500 10.2px 'SF Mono', ui-monospace, Menlo, monospace";
    ctx.fillStyle = "#d1fae5";
    ctx.fillText(`CALIPER ${c.span_cm.toFixed(2)} cm (${fmtS(c.dx_cm)}, ${fmtS(c.dy_cm)}) · ∠${c.angle_deg.toFixed(1)}° (Obl ${c.obliquity_deg.toFixed(1)}°)`, mx + 10, my + 18);
    ctx.fillText(`Solid LOS: ${c.solid_mm.toFixed(1)} mm  |  Areal: ${c.areal_kg_m2.toFixed(0)} kg/m²`, mx + 10, my + 34);
    ctx.fillText(`Mass RHAe: ${c.mass_rhae.toFixed(1)} mm  |  KE RHAe: ${c.ke_rhae.toFixed(1)} mm`, mx + 10, my + 49);
    ctx.restore();
  }

  // 3D Glass Orientation Triad (bottom-left of visible viewport)
  if (meta.triad) {
    const cx = (drawerOpen ? 366 : 14) + 34;
    const cy = h - (meta.phase === "baked" ? 148 : 90);
    ctx.save();
    const grad = ctx.createRadialGradient(cx - 9, cy - 10, 2, cx, cy, 31);
    grad.addColorStop(0, "rgba(255,255,255,0.20)");
    grad.addColorStop(1, "rgba(10,16,30,0.68)");
    ctx.fillStyle = grad;
    ctx.strokeStyle = "rgba(255,255,255,0.28)";
    ctx.lineWidth = 1;
    ctx.beginPath(); ctx.arc(cx, cy, 30, 0, Math.PI * 2); ctx.fill(); ctx.stroke();
    const labels = ["X", "Y", "Z"];
    const colors = ["#fb7185", "#4ade9f", "#56d4ff"];
    const items = [0, 1, 2].map((i) => ({ x: meta.triad[i][0], y: meta.triad[i][1], z: meta.triad[i][2], lbl: labels[i], col: colors[i] }));
    items.sort((a, b) => b.z - a.z);
    ctx.font = "700 9.5px 'SF Mono', ui-monospace, Menlo, monospace";
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    for (const it of items) {
      ctx.strokeStyle = it.col;
      ctx.lineWidth = 2;
      ctx.beginPath(); ctx.moveTo(cx, cy); ctx.lineTo(cx + it.x * 20, cy + it.y * 20); ctx.stroke();
      ctx.fillStyle = it.col;
      ctx.fillText(it.lbl, cx + it.x * 25.5, cy + it.y * 25.5);
    }
    ctx.restore();
  }
}

export function drawGaugeOscilloscope(canvas, gauges) {
  const ctx = canvas.getContext("2d");
  const w = canvas.width, h = canvas.height;
  ctx.clearRect(0, 0, w, h);
  const dt = Math.max(0.5, gauges.t_max - gauges.t_min);
  const dv = Math.max(0.2, gauges.v_max - gauges.v_min);
  if (gauges.v_min < -0.01 && gauges.v_max > 0.01) {
    const y0 = h - ((0 - gauges.v_min) / dv) * (h - 8) - 4;
    ctx.strokeStyle = "rgba(255,255,255,0.16)";
    ctx.lineWidth = 1;
    ctx.beginPath(); ctx.moveTo(0, y0); ctx.lineTo(w, y0); ctx.stroke();
  }
  ctx.lineWidth = 1.6;
  for (const s of gauges.series) {
    if (s.pts.length < 2) continue;
    ctx.strokeStyle = `rgb(${s.color[0]},${s.color[1]},${s.color[2]})`;
    ctx.beginPath();
    s.pts.forEach(([t, v], idx) => {
      const px = ((t - gauges.t_min) / dt) * w;
      const py = h - 4 - ((v - gauges.v_min) / dv) * (h - 8);
      if (idx === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py);
    });
    ctx.stroke();
  }
}

export function drawTelemetrySparkline(canvas, hist) {
  const ctx = canvas.getContext("2d");
  const w = canvas.width, h = canvas.height;
  ctx.clearRect(0, 0, w, h);
  const plot = (arr, maxV, col) => {
    if (arr.length < 2) return;
    ctx.strokeStyle = col;
    ctx.lineWidth = 1.6;
    ctx.beginPath();
    arr.forEach((v, i) => {
      const px = (i / (arr.length - 1)) * w;
      const py = h - 4 - Math.min(1, v / maxV) * (h - 8);
      if (i === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py);
    });
    ctx.stroke();
  };
  plot(hist.ke, hist.max_e, "#5eead4");
  plot(hist.ie, hist.max_e, "#fbbf24");
  plot(hist.p, hist.max_p, "#f472b6");
}

function fmtS(n) {
  return (n >= 0 ? "+" : "") + n.toFixed(1);
}

function roundRect(ctx, x, y, w, h, r) {
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.arcTo(x + w, y, x + w, y + h, r);
  ctx.arcTo(x + w, y + h, x, y + h, r);
  ctx.arcTo(x, y + h, x, y, r);
  ctx.arcTo(x, y, x + w, y, r);
  ctx.closePath();
}
