<script>
  import { onDestroy, onMount } from 'svelte';

  let {
    series = [], // [{ label, color, data: number[], fill?: boolean, dashed?: boolean }]
    timestamps = [], // number[] (unix ms)
    height = 160,
    fixedMax = null, // e.g. 100 for percentages, null for damped nice auto-scale
    minMax = 1024, // floor for auto-scale
    unit = '%', // '%' | 'bps' | 'raw'
    ariaLabel = 'Live metric chart',
  } = $props();

  let wrapEl = $state(null);
  let canvasEl = $state(null);
  let width = $state(480);
  let hoverIdx = $state(-1);
  let hoverX = $state(0);
  let hoverY = $state(0);

  let displaySeries = [];
  let displayMax = 100;
  let targetMax = 100;
  let lastPadL = 62;
  let rafId = 0;
  let ro;
  let themeObs;

  function cssVar(name, fallback) {
    if (!wrapEl) return fallback;
    const v = getComputedStyle(wrapEl).getPropertyValue(name).trim();
    return v || fallback;
  }

  function niceCeil(val) {
    if (!Number.isFinite(val) || val <= 0) return minMax;
    const v = Math.max(val, minMax);
    const exp = Math.floor(Math.log10(v));
    const base = 10 ** exp;
    const frac = v / base;
    let nice = 10;
    if (frac <= 1) nice = 1;
    else if (frac <= 2) nice = 2;
    else if (frac <= 2.5) nice = 2.5;
    else if (frac <= 5) nice = 5;
    return nice * base;
  }

  function fmtVal(v) {
    const n = Number.isFinite(v) ? Math.max(0, v) : 0;
    if (unit === '%') return `${n.toFixed(n >= 100 ? 0 : 1)}%`;
    if (unit === 'bps') {
      if (n >= 1024 ** 3) return `${(n / 1024 ** 3).toFixed(2)} GiB/s`;
      if (n >= 1024 ** 2) return `${(n / 1024 ** 2).toFixed(1)} MiB/s`;
      if (n >= 1024) return `${(n / 1024).toFixed(1)} KiB/s`;
      return `${n.toFixed(0)} B/s`;
    }
    if (unit === 'kb') {
      if (n >= 1024) return `${(n / 1024).toFixed(1)} MB/s`;
      return `${n.toFixed(0)} KB/s`;
    }
    return n.toFixed(2);
  }

  function fmtAxisTime(ts) {
    if (!ts) return '';
    return new Date(ts).toLocaleTimeString([], {
      hour12: false,
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
    });
  }

  // Fritsch-Carlson monotone cubic Hermite spline (zero overshoot above 100% or below 0%).
  function buildMonotonePath(ctx, pts) {
    const n = pts.length;
    if (n === 0) return;
    if (n === 1) {
      ctx.moveTo(pts[0].x, pts[0].y);
      ctx.lineTo(pts[0].x + 0.5, pts[0].y);
      return;
    }
    const dx = new Array(n - 1);
    const dy = new Array(n - 1);
    const m = new Array(n - 1);
    for (let i = 0; i < n - 1; i++) {
      dx[i] = Math.max(pts[i + 1].x - pts[i].x, 0.001);
      dy[i] = pts[i + 1].y - pts[i].y;
      m[i] = dy[i] / dx[i];
    }
    const tangents = new Array(n);
    tangents[0] = m[0];
    tangents[n - 1] = m[n - 2];
    for (let i = 1; i < n - 1; i++) {
      if (m[i - 1] * m[i] <= 0) {
        tangents[i] = 0;
      } else {
        tangents[i] = (m[i - 1] + m[i]) / 2;
      }
    }
    for (let i = 0; i < n - 1; i++) {
      if (Math.abs(m[i]) < 1e-6) {
        tangents[i] = 0;
        tangents[i + 1] = 0;
      } else {
        const a = tangents[i] / m[i];
        const b = tangents[i + 1] / m[i];
        const h = Math.hypot(a, b);
        if (h > 3) {
          const t = 3 / h;
          tangents[i] = t * a * m[i];
          tangents[i + 1] = t * b * m[i];
        }
      }
    }
    ctx.moveTo(pts[0].x, pts[0].y);
    for (let i = 0; i < n - 1; i++) {
      const h = dx[i] / 3;
      ctx.bezierCurveTo(
        pts[i].x + h,
        pts[i].y + tangents[i] * h,
        pts[i + 1].x - h,
        pts[i + 1].y - tangents[i + 1] * h,
        pts[i + 1].x,
        pts[i + 1].y,
      );
    }
  }

  function hexOrVarToRgba(color, alpha) {
    const c = color.trim();
    if (c.startsWith('#')) {
      const raw = c.slice(1);
      const full = raw.length === 3 ? raw.split('').map((x) => x + x).join('') : raw;
      const r = parseInt(full.slice(0, 2), 16);
      const g = parseInt(full.slice(2, 4), 16);
      const b = parseInt(full.slice(4, 6), 16);
      if (Number.isFinite(r) && Number.isFinite(g) && Number.isFinite(b)) {
        return `rgba(${r},${g},${b},${alpha})`;
      }
    }
    if (c.startsWith('rgb(')) {
      return c.replace('rgb(', 'rgba(').replace(')', `,${alpha})`);
    }
    return `rgba(224,122,63,${alpha})`;
  }

  function draw() {
    if (!canvasEl || !wrapEl) return;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const w = Math.max(180, Math.round(width));
    const h = Math.max(80, Math.round(height));
    if (canvasEl.width !== Math.round(w * dpr) || canvasEl.height !== Math.round(h * dpr)) {
      canvasEl.width = Math.round(w * dpr);
      canvasEl.height = Math.round(h * dpr);
    }
    const ctx = canvasEl.getContext('2d');
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);

    const borderCol = cssVar('--border', '#252b35');
    const textDim = cssVar('--text-dim', '#626c7c');
    const fontMono = "10.5px ui-monospace, 'JetBrains Mono', SFMono-Regular, Menlo, Consolas, monospace";

    const maxV = Math.max(displayMax, 0.001);
    const ticks = [0, 0.5, 1];

    // Dynamically measure widest Y-axis label so units like "102.4 KiB/s" never clip.
    ctx.font = fontMono;
    let maxLabelW = 0;
    for (const t of ticks) {
      maxLabelW = Math.max(maxLabelW, ctx.measureText(fmtVal(maxV * t)).width);
    }
    const padL = Math.max(52, Math.ceil(maxLabelW) + 14);
    lastPadL = padL;
    const padR = 12;
    const padT = 10;
    const padB = 22;
    const plotW = Math.max(20, w - padL - padR);
    const plotH = Math.max(20, h - padT - padB);

    // Subtle horizontal gridlines + crisp non-stretched Y labels
    ctx.textBaseline = 'middle';
    ctx.textAlign = 'right';
    for (const t of ticks) {
      const y = padT + plotH * (1 - t);
      ctx.beginPath();
      ctx.strokeStyle = borderCol;
      ctx.lineWidth = 1;
      if (t > 0) ctx.setLineDash([3, 3]);
      else ctx.setLineDash([]);
      ctx.moveTo(padL, Math.round(y) + 0.5);
      ctx.lineTo(w - padR, Math.round(y) + 0.5);
      ctx.stroke();
      ctx.setLineDash([]);
      ctx.fillStyle = textDim;
      ctx.fillText(fmtVal(maxV * t), padL - 8, y);
    }

    // X-axis first / last timestamps
    if (timestamps.length >= 2) {
      ctx.textBaseline = 'top';
      ctx.textAlign = 'left';
      ctx.fillStyle = textDim;
      ctx.fillText(fmtAxisTime(timestamps[0]), padL, padT + plotH + 6);
      ctx.textAlign = 'right';
      ctx.fillText(fmtAxisTime(timestamps[timestamps.length - 1]), w - padR, padT + plotH + 6);
    }

    const ptCount = Math.max(0, ...displaySeries.map((s) => s.length));
    if (ptCount === 0) return;

    const xAt = (i) =>
      ptCount === 1 ? padL + plotW : padL + (i / (ptCount - 1)) * plotW;
    const yAt = (v) =>
      padT + plotH - (Math.max(0, Math.min(maxV, v)) / maxV) * plotH;

    // Draw each series
    for (let sIdx = 0; sIdx < series.length; sIdx++) {
      const meta = series[sIdx];
      const vals = displaySeries[sIdx] || [];
      if (!vals.length) continue;
      const color = meta.color.startsWith('var(')
        ? cssVar(meta.color.slice(4, -1).trim(), '#e07a3f')
        : meta.color;
      const pts = vals.map((v, i) => ({ x: xAt(i), y: yAt(v) }));

      if (meta.fill !== false && pts.length > 1) {
        ctx.beginPath();
        buildMonotonePath(ctx, pts);
        ctx.lineTo(pts[pts.length - 1].x, padT + plotH);
        ctx.lineTo(pts[0].x, padT + plotH);
        ctx.closePath();
        const grad = ctx.createLinearGradient(0, padT, 0, padT + plotH);
        grad.addColorStop(0, hexOrVarToRgba(color, 0.24));
        grad.addColorStop(1, hexOrVarToRgba(color, 0.0));
        ctx.fillStyle = grad;
        ctx.fill();
      }

      ctx.beginPath();
      buildMonotonePath(ctx, pts);
      ctx.strokeStyle = color;
      ctx.lineWidth = meta.dashed ? 1.7 : 2.1;
      ctx.lineCap = 'round';
      ctx.lineJoin = 'round';
      ctx.setLineDash(meta.dashed ? [5, 4] : []);
      ctx.stroke();
      ctx.setLineDash([]);

      // Subtle live endpoint dot
      const last = pts[pts.length - 1];
      ctx.beginPath();
      ctx.fillStyle = color;
      ctx.arc(last.x, last.y, 3, 0, Math.PI * 2);
      ctx.fill();
    }

    // Hover crosshair & highlighted dots
    if (hoverIdx >= 0 && hoverIdx < ptCount) {
      const hx = xAt(hoverIdx);
      ctx.beginPath();
      ctx.strokeStyle = cssVar('--border-strong', '#343c4a');
      ctx.lineWidth = 1;
      ctx.setLineDash([3, 3]);
      ctx.moveTo(hx, padT);
      ctx.lineTo(hx, padT + plotH);
      ctx.stroke();
      ctx.setLineDash([]);

      for (let sIdx = 0; sIdx < series.length; sIdx++) {
        const vals = displaySeries[sIdx] || [];
        if (hoverIdx >= vals.length) continue;
        const color = series[sIdx].color.startsWith('var(')
          ? cssVar(series[sIdx].color.slice(4, -1).trim(), '#e07a3f')
          : series[sIdx].color;
        const hy = yAt(vals[hoverIdx]);
        ctx.beginPath();
        ctx.fillStyle = cssVar('--surface', '#13161b');
        ctx.strokeStyle = color;
        ctx.lineWidth = 2;
        ctx.arc(hx, hy, 4, 0, Math.PI * 2);
        ctx.fill();
        ctx.stroke();
      }
    }
  }

  function stepAnimation() {
    rafId = 0;
    if (document.hidden || document.documentElement.getAttribute('data-motion') === 'reduced') {
      displaySeries = series.map((s) => (s.data || []).map((v) => (Number.isFinite(Number(v)) ? Number(v) : 0)));
      displayMax = targetMax;
      if (!document.hidden) draw();
      return;
    }

    let moving = false;
    const maxDiff = Math.abs(targetMax - displayMax);
    if (maxDiff > Math.max(0.05, targetMax * 0.002)) {
      displayMax += (targetMax - displayMax) * 0.14;
      moving = true;
    } else {
      displayMax = targetMax;
    }

    const nextDisplay = [];
    for (let sIdx = 0; sIdx < series.length; sIdx++) {
      const tgt = (series[sIdx].data || []).map((v) => (Number.isFinite(Number(v)) ? Number(v) : 0));
      const cur = displaySeries[sIdx] || [];
      if (cur.length !== tgt.length) {
        // Seed new point from previous endpoint so new ticks glide in smoothly instead of snapping.
        const seeded = tgt.map((v, i) => (i < cur.length ? cur[i] : cur.length ? cur[cur.length - 1] : v));
        nextDisplay.push(seeded);
        moving = true;
      } else {
        const out = new Array(tgt.length);
        for (let i = 0; i < tgt.length; i++) {
          const d = tgt[i] - cur[i];
          if (Math.abs(d) > Math.max(0.02, Math.abs(tgt[i]) * 0.002)) {
            out[i] = cur[i] + d * 0.22;
            moving = true;
          } else {
            out[i] = tgt[i];
          }
        }
        nextDisplay.push(out);
      }
    }
    displaySeries = nextDisplay;
    draw();

    if (moving) {
      rafId = requestAnimationFrame(stepAnimation);
    }
  }

  function schedule() {
    if (!rafId) {
      rafId = requestAnimationFrame(stepAnimation);
    }
  }

  $effect(() => {
    // Recompute target Y max reactively without twitching.
    if (fixedMax != null) {
      targetMax = fixedMax;
    } else {
      let peak = 0;
      for (const s of series) {
        for (const v of s.data || []) {
          const n = Number(v);
          if (Number.isFinite(n) && n > peak) peak = n;
        }
      }
      targetMax = niceCeil(peak * 1.15);
    }
    // Touch series arrays so Svelte tracks updates.
    void series.map((s) => (s.data ? s.data.length : 0));
    void timestamps.length;
    schedule();
  });

  function onPointerMove(ev) {
    if (!canvasEl) return;
    const rect = canvasEl.getBoundingClientRect();
    const x = ev.clientX - rect.left;
    const padL = lastPadL;
    const padR = 12;
    const plotW = Math.max(20, width - padL - padR);
    const ptCount = Math.max(0, ...series.map((s) => (s.data || []).length));
    if (ptCount < 1) {
      hoverIdx = -1;
      return;
    }
    const rel = Math.max(0, Math.min(1, (x - padL) / plotW));
    const idx = ptCount === 1 ? 0 : Math.round(rel * (ptCount - 1));
    if (idx !== hoverIdx) {
      hoverIdx = idx;
      draw();
    }
    hoverX = Math.max(lastPadL, Math.min(rect.width - 140, x + 12));
    hoverY = Math.max(8, ev.clientY - rect.top - 10);
  }

  function onPointerLeave() {
    if (hoverIdx !== -1) {
      hoverIdx = -1;
      draw();
    }
  }

  onMount(() => {
    if (wrapEl) {
      width = wrapEl.clientWidth || 480;
      ro = new ResizeObserver((entries) => {
        const w = entries[0]?.contentRect?.width;
        if (w && Math.abs(w - width) > 0.5) {
          width = w;
          draw();
        }
      });
      ro.observe(wrapEl);
    }
    themeObs = new MutationObserver(() => draw());
    themeObs.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['data-theme', 'data-accent', 'data-motion'],
    });
    displayMax = fixedMax != null ? fixedMax : minMax;
    targetMax = displayMax;
    schedule();
  });

  onDestroy(() => {
    if (rafId) cancelAnimationFrame(rafId);
    ro?.disconnect();
    themeObs?.disconnect();
  });
</script>

<div
  bind:this={wrapEl}
  style={`position:relative;width:100%;height:${height}px;`}
  role="img"
  aria-label={ariaLabel}
>
  <canvas
    bind:this={canvasEl}
    style="width:100%;height:100%;display:block;cursor:crosshair;"
    onpointermove={onPointerMove}
    onpointerleave={onPointerLeave}
  ></canvas>
  {#if hoverIdx >= 0}
    <div
      class="mono"
      style={`position:absolute;left:${hoverX}px;top:${hoverY}px;pointer-events:none;background:var(--surface-elev);border:1px solid var(--border-strong);border-radius:6px;padding:5px 8px;font-size:11px;box-shadow:0 6px 18px rgba(0,0,0,0.35);z-index:5;white-space:nowrap;`}
    >
      {#if timestamps[hoverIdx]}
        <div style="color:var(--text-dim);margin-bottom:2px;">{fmtAxisTime(timestamps[hoverIdx])}</div>
      {/if}
      {#each series as s}
        {#if s.data && hoverIdx < s.data.length}
          <div style="display:flex;align-items:center;gap:6px;">
            <span style={`width:7px;height:7px;border-radius:50%;background:${s.color};display:inline-block;`}></span>
            <span style="color:var(--text-muted);">{s.label}:</span>
            <strong>{fmtVal(s.data[hoverIdx])}</strong>
          </div>
        {/if}
      {/each}
    </div>
  {/if}
</div>
