export class CadViewport {
  constructor(canvas, invoke, getMatColor, onStateUpdate, isDrawerOpen) {
    this.cv = canvas;
    this.ctx = canvas.getContext("2d");
    this.invoke = invoke;
    this.getMatColor = getMatColor;
    this.onStateUpdate = onStateUpdate;
    this.isDrawerOpen = isDrawerOpen;

    this.kind = "projectile";
    this.gw = 0;
    this.gh = 0;
    this.cells = new Uint8Array(0);
    this.cellPx = 8;
    this.panX = 0;
    this.panY = 0;
    this.fittedKey = "";

    this.tool = "brush"; // brush | eraser | line | rect | ellipse | wedge | fill | pick
    this.mat = 1; // RHA Steel
    this.radius = 2;
    this.filled = true;
    this.sym = 1; // Horiz axis by default for warheads

    this.drag = null;
    this.hover = null;
    this.onPickMat = null;

    this.bindEvents();
  }

  async sync(kind, forceFit = false) {
    this.kind = kind;
    const buf = await this.invoke("cad_grid", { kind });
    const dv = new DataView(buf);
    this.gw = dv.getUint32(0, true);
    this.gh = dv.getUint32(4, true);
    this.cells = new Uint8Array(buf, 8);
    const key = `${kind}:${this.gw}x${this.gh}`;
    if (forceFit || this.fittedKey !== key) {
      this.fit();
      this.fittedKey = key;
    }
    this.render();
  }

  fit() {
    const left = this.isDrawerOpen() ? 364 : 16;
    const top = 74;
    const bottom = 52;
    const availW = Math.max(120, this.cv.clientWidth - left - 24);
    const availH = Math.max(120, this.cv.clientHeight - top - bottom);
    if (!this.gw || !this.gh) return;
    this.cellPx = Math.max(2, Math.min(34, Math.min(availW / this.gw, availH / this.gh) * 0.90));
    this.panX = left + (availW - this.gw * this.cellPx) * 0.5;
    this.panY = top + (availH - this.gh * this.cellPx) * 0.5;
  }

  screenToCell(e) {
    const r = this.cv.getBoundingClientRect();
    const sx = e.clientX - r.left;
    const sy = e.clientY - r.top;
    return {
      sx,
      sy,
      gx: Math.floor((sx - this.panX) / this.cellPx),
      gy: Math.floor((sy - this.panY) / this.cellPx),
    };
  }

  bindEvents() {
    this.cv.addEventListener("contextmenu", (e) => e.preventDefault());
    this.cv.addEventListener("wheel", (e) => {
      e.preventDefault();
      const r = this.cv.getBoundingClientRect();
      const mx = e.clientX - r.left;
      const my = e.clientY - r.top;
      const oldPx = this.cellPx;
      const nextPx = Math.max(2, Math.min(44, oldPx * Math.exp(-e.deltaY * 0.0018)));
      this.panX = mx - (mx - this.panX) * (nextPx / oldPx);
      this.panY = my - (my - this.panY) * (nextPx / oldPx);
      this.cellPx = nextPx;
      this.render();
    }, { passive: false });

    this.cv.addEventListener("pointerdown", async (e) => {
      this.cv.setPointerCapture(e.pointerId);
      const p = this.screenToCell(e);
      this.hover = p;
      if (e.button === 1 || (e.button === 0 && e.shiftKey)) {
        this.drag = { mode: "pan", lx: p.sx, ly: p.sy };
        return;
      }
      if (e.altKey || this.tool === "pick") {
        const picked = await this.invoke("cad_pick", { kind: this.kind, x: p.gx, y: p.gy });
        if (picked !== null && picked !== undefined && this.onPickMat) this.onPickMat(picked);
        return;
      }
      const erase = e.button === 2 || this.tool === "eraser";
      const mat = erase ? null : this.mat;
      if (this.tool === "fill") {
        const st = await this.invoke("cad_op", { kind: this.kind, op: { op: "fill", x: p.gx, y: p.gy, mat } });
        this.onStateUpdate(st);
        await this.sync(this.kind);
        return;
      }
      if (erase || this.tool === "brush") {
        await this.invoke("cad_op", { kind: this.kind, op: { op: "begin_undo" } });
        this.drag = { mode: "stroke", mat, lx: p.gx, ly: p.gy };
        this.paintDiskLocal(p.gx, p.gy, this.radius, mat);
        this.render();
        this.invoke("cad_op", { kind: this.kind, op: { op: "disk", x: p.gx, y: p.gy, radius: this.radius, mat, sym: this.sym } });
        return;
      }
      this.drag = { mode: "shape", tool: this.tool, mat, x0: p.gx, y0: p.gy, x1: p.gx, y1: p.gy };
      this.render();
    });

    this.cv.addEventListener("pointermove", (e) => {
      const p = this.screenToCell(e);
      this.hover = p;
      if (!this.drag) {
        this.render();
        return;
      }
      if (this.drag.mode === "pan") {
        this.panX += p.sx - this.drag.lx;
        this.panY += p.sy - this.drag.ly;
        this.drag.lx = p.sx;
        this.drag.ly = p.sy;
      } else if (this.drag.mode === "stroke") {
        const steps = Math.max(1, Math.abs(p.gx - this.drag.lx), Math.abs(p.gy - this.drag.ly));
        for (let s = 1; s <= steps; s++) {
          const ix = Math.round(this.drag.lx + ((p.gx - this.drag.lx) * s) / steps);
          const iy = Math.round(this.drag.ly + ((p.gy - this.drag.ly) * s) / steps);
          this.paintDiskLocal(ix, iy, this.radius, this.drag.mat);
          this.invoke("cad_op", { kind: this.kind, op: { op: "disk", x: ix, y: iy, radius: this.radius, mat: this.drag.mat, sym: this.sym } });
        }
        this.drag.lx = p.gx;
        this.drag.ly = p.gy;
      } else if (this.drag.mode === "shape") {
        this.drag.x1 = p.gx;
        this.drag.y1 = p.gy;
      }
      this.render();
    });

    this.cv.addEventListener("pointerup", async () => {
      const d = this.drag;
      this.drag = null;
      if (!d) return;
      if (d.mode === "stroke") {
        const st = await this.invoke("get_state");
        this.onStateUpdate(st);
        await this.sync(this.kind);
      } else if (d.mode === "shape") {
        const op = d.tool === "line"
          ? { op: "line", x0: d.x0, y0: d.y0, x1: d.x1, y1: d.y1, radius: this.radius, mat: d.mat, sym: this.sym }
          : { op: d.tool, x0: d.x0, y0: d.y0, x1: d.x1, y1: d.y1, filled: this.filled, thickness: this.radius + 1, mat: d.mat, sym: this.sym };
        const st = await this.invoke("cad_op", { kind: this.kind, op });
        this.onStateUpdate(st);
        await this.sync(this.kind);
      }
    });

    this.cv.addEventListener("pointerleave", () => {
      this.hover = null;
      this.render();
    });
  }

  setSymLocal(x, y, val) {
    const put = (px, py) => {
      if (px >= 0 && py >= 0 && px < this.gw && py < this.gh) {
        this.cells[py * this.gw + px] = val;
      }
    };
    const mx = this.gw - 1 - x;
    const my = this.gh - 1 - y;
    put(x, y);
    if (this.sym === 1 || this.sym === 3) put(x, my);
    if (this.sym === 2 || this.sym === 3) put(mx, y);
    if (this.sym === 3) put(mx, my);
  }

  paintDiskLocal(cx, cy, r, mat) {
    const val = mat === null ? 255 : mat;
    const r2 = r * r;
    for (let dy = -r; dy <= r; dy++) {
      for (let dx = -r; dx <= r; dx++) {
        if (dx * dx + dy * dy <= r2) this.setSymLocal(cx + dx, cy + dy, val);
      }
    }
  }

  render() {
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const w = this.cv.clientWidth || 1280;
    const h = this.cv.clientHeight || 720;
    if (this.cv.width !== Math.round(w * dpr) || this.cv.height !== Math.round(h * dpr)) {
      this.cv.width = Math.round(w * dpr);
      this.cv.height = Math.round(h * dpr);
    }
    const ctx = this.ctx;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);
    if (!this.gw || !this.gh) return;

    const cs = this.cellPx;
    const bw = this.gw * cs;
    const bh = this.gh * cs;

    // Frosted board frame
    ctx.fillStyle = "rgba(8, 13, 24, 0.92)";
    ctx.fillRect(this.panX, this.panY, bw, bh);

    // Subtle dark checkerboard tiles (4x4 cell groups)
    ctx.fillStyle = "rgba(255, 255, 255, 0.028)";
    for (let y = 0; y < this.gh; y += 4) {
      for (let x = 0; x < this.gw; x += 4) {
        if (((x >> 2) + (y >> 2)) & 1) {
          ctx.fillRect(this.panX + x * cs, this.panY + y * cs, Math.min(4, this.gw - x) * cs, Math.min(4, this.gh - y) * cs);
        }
      }
    }

    // Occupied material cells
    for (let y = 0; y < this.gh; y++) {
      const row = y * this.gw;
      const py = this.panY + y * cs;
      if (py + cs < 0 || py > h) continue;
      for (let x = 0; x < this.gw; x++) {
        const m = this.cells[row + x];
        if (m === 255) continue;
        const px = this.panX + x * cs;
        if (px + cs < 0 || px > w) continue;
        ctx.fillStyle = this.getMatColor(m);
        ctx.fillRect(px, py, cs + 0.35, cs + 0.35);
      }
    }

    // Pixel grid lines when zoomed close
    if (cs >= 6) {
      ctx.strokeStyle = "rgba(255, 255, 255, 0.065)";
      ctx.lineWidth = 0.6;
      ctx.beginPath();
      for (let x = 0; x <= this.gw; x++) {
        const px = this.panX + x * cs;
        ctx.moveTo(px, this.panY); ctx.lineTo(px, this.panY + bh);
      }
      for (let y = 0; y <= this.gh; y++) {
        const py = this.panY + y * cs;
        ctx.moveTo(this.panX, py); ctx.lineTo(this.panX + bw, py);
      }
      ctx.stroke();
    }

    // Symmetry guides
    ctx.save();
    ctx.setLineDash([6, 5]);
    ctx.strokeStyle = "rgba(86, 212, 255, 0.55)";
    ctx.lineWidth = 1.2;
    if (this.sym === 1 || this.sym === 3) {
      const cy = this.panY + bh * 0.5;
      ctx.beginPath(); ctx.moveTo(this.panX, cy); ctx.lineTo(this.panX + bw, cy); ctx.stroke();
    }
    if (this.sym === 2 || this.sym === 3) {
      const cx = this.panX + bw * 0.5;
      ctx.beginPath(); ctx.moveTo(cx, this.panY); ctx.lineTo(cx, this.panY + bh); ctx.stroke();
    }
    ctx.restore();

    // Outer crystalline rim
    ctx.strokeStyle = "rgba(255, 255, 255, 0.34)";
    ctx.lineWidth = 1.4;
    ctx.strokeRect(this.panX - 0.5, this.panY - 0.5, bw + 1, bh + 1);

    // Direction hint for projectiles (nose points right ->)
    if (this.kind === "projectile") {
      ctx.font = "600 10.5px 'SF Mono', ui-monospace, Menlo, monospace";
      ctx.fillStyle = "rgba(251, 191, 73, 0.78)";
      ctx.fillText("FLIGHT DIRECTION →", this.panX + bw - 134, this.panY - 8);
    }

    // Shape drag preview
    if (this.drag && this.drag.mode === "shape") {
      const d = this.drag;
      const sx0 = this.panX + (d.x0 + 0.5) * cs;
      const sy0 = this.panY + (d.y0 + 0.5) * cs;
      const sx1 = this.panX + (d.x1 + 0.5) * cs;
      const sy1 = this.panY + (d.y1 + 0.5) * cs;
      ctx.save();
      ctx.strokeStyle = "#56d4ff";
      ctx.lineWidth = 1.8;
      if (d.tool === "line") {
        ctx.beginPath(); ctx.moveTo(sx0, sy0); ctx.lineTo(sx1, sy1); ctx.stroke();
      } else if (d.tool === "ellipse") {
        ctx.beginPath();
        ctx.ellipse(0.5 * (sx0 + sx1), 0.5 * (sy0 + sy1), Math.abs(sx1 - sx0) * 0.5, Math.abs(sy1 - sy0) * 0.5, 0, 0, Math.PI * 2);
        ctx.stroke();
      } else if (d.tool === "wedge") {
        ctx.beginPath(); ctx.moveTo(sx0, sy0); ctx.lineTo(sx1, sy1); ctx.lineTo(sx0, sy1); ctx.closePath(); ctx.stroke();
      } else {
        ctx.strokeRect(Math.min(sx0, sx1), Math.min(sy0, sy1), Math.abs(sx1 - sx0), Math.abs(sy1 - sy0));
      }
      ctx.restore();
    }

    // Brush ghost ring
    if (this.hover && this.hover.gx >= 0 && this.hover.gy >= 0 && this.hover.gx < this.gw && this.hover.gy < this.gh) {
      const hx = this.panX + (this.hover.gx + 0.5) * cs;
      const hy = this.panY + (this.hover.gy + 0.5) * cs;
      ctx.strokeStyle = this.tool === "eraser" ? "rgba(251,113,133,0.9)" : "rgba(255,255,255,0.85)";
      ctx.lineWidth = 1.2;
      ctx.beginPath();
      ctx.arc(hx, hy, (this.radius + 0.5) * cs, 0, Math.PI * 2);
      ctx.stroke();
    }
  }
}
