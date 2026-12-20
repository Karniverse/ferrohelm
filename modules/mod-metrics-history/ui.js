export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let range = '24h';
  let lastData = null;
  let confirmReset = false;
  let busy = false;
  let chartCleanups = [];

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  function fmtTs(ts) {
    if (!ts) return '—';
    return new Date(Number(ts) * 1000).toLocaleString();
  }

  function fmtShortTime(ts) {
    if (!ts) return '';
    return new Date(Number(ts) * 1000).toLocaleTimeString([], { hour12: false, hour: '2-digit', minute: '2-digit' });
  }

  function fmtBytes(n) {
    const v = Number(n || 0);
    if (v < 1024) return `${v} B`;
    return `${(v / 1024).toFixed(1)} KB`;
  }

  function cssVar(name, fb) {
    return getComputedStyle(container).getPropertyValue(name).trim() || fb;
  }

  function niceCeil(val) {
    if (!Number.isFinite(val) || val <= 0) return 1;
    const exp = Math.floor(Math.log10(val));
    const base = 10 ** exp;
    const f = val / base;
    return (f <= 1 ? 1 : f <= 2 ? 2 : f <= 2.5 ? 2.5 : f <= 5 ? 5 : 10) * base;
  }

  function rgba(hex, a) {
    const c = hex.trim();
    if (c.startsWith('#')) {
      const r = c.slice(1);
      const full = r.length === 3 ? r.split('').map((x) => x + x).join('') : r;
      return `rgba(${parseInt(full.slice(0, 2), 16)},${parseInt(full.slice(2, 4), 16)},${parseInt(full.slice(4, 6), 16)},${a})`;
    }
    return `rgba(224,122,63,${a})`;
  }

  function drawMonotone(c, pts) {
    const n = pts.length;
    if (n === 1) { c.moveTo(pts[0].x, pts[0].y); return; }
    const dx = [], m = [];
    for (let i = 0; i < n - 1; i++) {
      dx.push(Math.max(pts[i + 1].x - pts[i].x, 0.001));
      m.push((pts[i + 1].y - pts[i].y) / dx[i]);
    }
    const t = new Array(n);
    t[0] = m[0]; t[n - 1] = m[n - 2];
    for (let i = 1; i < n - 1; i++) t[i] = m[i - 1] * m[i] <= 0 ? 0 : (m[i - 1] + m[i]) / 2;
    for (let i = 0; i < n - 1; i++) {
      if (Math.abs(m[i]) < 1e-6) { t[i] = 0; t[i + 1] = 0; }
      else {
        const h = Math.hypot(t[i] / m[i], t[i + 1] / m[i]);
        if (h > 3) { const s = 3 / h; t[i] *= s; t[i + 1] *= s; }
      }
    }
    c.moveTo(pts[0].x, pts[0].y);
    for (let i = 0; i < n - 1; i++) {
      const h = dx[i] / 3;
      c.bezierCurveTo(pts[i].x + h, pts[i].y + t[i] * h, pts[i + 1].x - h, pts[i + 1].y - t[i + 1] * h, pts[i + 1].x, pts[i + 1].y);
    }
  }

  function attachChart(el, samples, seriesList, maxFixed, suffix) {
    if (!el || !samples.length) return () => {};
    const canvas = document.createElement('canvas');
    canvas.style.cssText = 'width:100%;height:140px;display:block;cursor:crosshair;';
    const tip = document.createElement('div');
    tip.className = 'mono';
    tip.style.cssText = 'display:none;position:absolute;pointer-events:none;background:var(--surface-elev);border:1px solid var(--border-strong);border-radius:6px;padding:5px 8px;font-size:11px;box-shadow:0 6px 18px rgba(0,0,0,0.35);z-index:5;white-space:nowrap;';
    el.style.position = 'relative';
    el.appendChild(canvas);
    el.appendChild(tip);

    let hoverIdx = -1;
    let maxVal = maxFixed != null ? maxFixed : niceCeil(Math.max(0.1, ...samples.flatMap((s) => seriesList.map((sr) => Number(s[sr.key] ?? 0)))) * 1.15);

    const draw = () => {
      const w = Math.max(180, el.clientWidth || 360);
      const h = 140;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      canvas.width = Math.round(w * dpr);
      canvas.height = Math.round(h * dpr);
      const c = canvas.getContext('2d');
      c.setTransform(dpr, 0, 0, dpr, 0, 0);
      c.clearRect(0, 0, w, h);

      const padL = 50, padR = 12, padT = 10, padB = 22;
      const pw = w - padL - padR, ph = h - padT - padB;
      const border = cssVar('--border', '#252b35');
      const dim = cssVar('--text-dim', '#626c7c');
      c.font = '10.5px ui-monospace, monospace';
      c.textAlign = 'right'; c.textBaseline = 'middle';
      for (const frac of [0, 0.5, 1]) {
        const y = padT + ph * (1 - frac);
        c.beginPath(); c.strokeStyle = border; c.setLineDash(frac > 0 ? [3, 3] : []);
        c.moveTo(padL, Math.round(y) + 0.5); c.lineTo(w - padR, Math.round(y) + 0.5); c.stroke();
        c.setLineDash([]);
        c.fillStyle = dim;
        c.fillText(`${(maxVal * frac).toFixed(maxFixed ? 0 : 1)}${suffix}`, padL - 6, y);
      }
      if (samples.length >= 2) {
        c.textBaseline = 'top'; c.fillStyle = dim;
        c.textAlign = 'left'; c.fillText(fmtShortTime(samples[0].ts), padL, padT + ph + 6);
        c.textAlign = 'right'; c.fillText(fmtShortTime(samples[samples.length - 1].ts), w - padR, padT + ph + 6);
      }

      const xAt = (i) => (samples.length === 1 ? padL + pw / 2 : padL + (i / (samples.length - 1)) * pw);
      const yAt = (v) => padT + ph - (Math.max(0, Math.min(maxVal, v)) / maxVal) * ph;

      for (const sr of seriesList) {
        const col = sr.color.startsWith('var(') ? cssVar(sr.color.slice(4, -1), '#e07a3f') : sr.color;
        const pts = samples.map((s, i) => ({ x: xAt(i), y: yAt(Number(s[sr.key] ?? 0)) }));
        if (sr.fill && pts.length > 1) {
          c.beginPath(); drawMonotone(c, pts);
          c.lineTo(pts[pts.length - 1].x, padT + ph); c.lineTo(pts[0].x, padT + ph); c.closePath();
          const g = c.createLinearGradient(0, padT, 0, padT + ph);
          g.addColorStop(0, rgba(col, 0.24)); g.addColorStop(1, rgba(col, 0));
          c.fillStyle = g; c.fill();
        }
        c.beginPath(); drawMonotone(c, pts);
        c.strokeStyle = col; c.lineWidth = 2.1; c.lineCap = 'round';
        c.setLineDash(sr.dashed ? [5, 4] : []); c.stroke(); c.setLineDash([]);
        if (pts.length === 1) { c.beginPath(); c.fillStyle = col; c.arc(pts[0].x, pts[0].y, 4, 0, Math.PI * 2); c.fill(); }
      }
      if (hoverIdx >= 0 && hoverIdx < samples.length) {
        const hx = xAt(hoverIdx);
        c.beginPath(); c.strokeStyle = cssVar('--border-strong', '#343c4a'); c.setLineDash([3, 3]);
        c.moveTo(hx, padT); c.lineTo(hx, padT + ph); c.stroke(); c.setLineDash([]);
      }
    };

    const onMove = (ev) => {
      const r = canvas.getBoundingClientRect();
      const padL = 50, padR = 12;
      const rel = Math.max(0, Math.min(1, (ev.clientX - r.left - padL) / Math.max(20, r.width - padL - padR)));
      hoverIdx = samples.length === 1 ? 0 : Math.round(rel * (samples.length - 1));
      const s = samples[hoverIdx];
      tip.innerHTML = `<div style="color:var(--text-dim);">${esc(fmtShortTime(s.ts))}</div>` +
        seriesList.map((sr) => `<div><span style="color:${sr.color};">●</span> ${esc(sr.label)}: <strong>${esc(Number(s[sr.key] ?? 0).toFixed(1))}${esc(suffix)}</strong></div>`).join('');
      tip.style.display = 'block';
      tip.style.left = `${Math.max(54, Math.min(r.width - 130, ev.clientX - r.left + 12))}px`;
      tip.style.top = `${Math.max(4, ev.clientY - r.top - 10)}px`;
      draw();
    };
    const onLeave = () => { hoverIdx = -1; tip.style.display = 'none'; draw(); };

    const ro = new ResizeObserver(draw);
    ro.observe(el);
    canvas.addEventListener('pointermove', onMove);
    canvas.addEventListener('pointerleave', onLeave);
    draw();
    return () => { ro.disconnect(); canvas.removeEventListener('pointermove', onMove); canvas.removeEventListener('pointerleave', onLeave); };
  }

  function clearCharts() {
    chartCleanups.forEach((fn) => fn());
    chartCleanups = [];
  }

  function render() {
    if (disposed || !lastData) return;
    clearCharts();
    const stats = lastData.stats || {};
    const samples = lastData.samples || [];
    const latest = samples.length ? samples[samples.length - 1] : null;
    const recentRows = samples.slice(-15).reverse();
    const usedPct = Number(stats.used_pct ?? 0);

    container.innerHTML = `
      <div class="toolbar">
        <button class="btn primary sm" data-sample ${busy ? 'disabled' : ''}>Record Sample Now</button>
        <button class="btn sm" data-refresh ${busy ? 'disabled' : ''}>Refresh</button>
        <div style="display:inline-flex;gap:4px;">
          ${['24h', '7d', '30d'].map((r) => `<button class="btn sm ${range === r ? 'primary' : ''}" data-range="${r}">${r}</button>`).join('')}
        </div>
        ${confirmReset
          ? `<button class="btn danger sm" data-reset-confirm ${busy ? 'disabled' : ''}>Confirm Reset</button>
             <button class="btn ghost sm" data-reset-cancel>Cancel</button>`
          : `<button class="btn danger sm" data-reset-ask ${busy ? 'disabled' : ''}>Reset Ring</button>`}
        <span class="badge ok mono" style="margin-left:auto;">${esc(lastData.source)} · pid ${esc(lastData.pid)}</span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}

      <div class="grid grid-4" style="margin-bottom:14px;">
        <div class="card">
          <div class="card-head"><span class="card-label">Samples Stored</span></div>
          <div class="metric-val">${esc(stats.count ?? 0)}<span style="font-size:13px;color:var(--text-muted);font-weight:400;"> / ${esc(stats.capacity ?? 2880)}</span></div>
          <div class="metric-sub mono">${esc(samples.length)} shown in ${esc(range)}</div>
        </div>
        <div class="card">
          <div class="card-head"><span class="card-label">Ring Utilization</span></div>
          <div class="metric-val">${esc(usedPct.toFixed(1))}%</div>
          <div class="bar"><span class="${usedPct > 90 ? 'warn' : 'ok'}" style="width:${Math.min(100, usedPct)}%;"></span></div>
        </div>
        <div class="card">
          <div class="card-head"><span class="card-label">Binary File Size</span></div>
          <div class="metric-val">${esc(fmtBytes(stats.file_bytes))}</div>
          <div class="metric-sub mono">${esc(lastData.file || 'fh_hist.bin')} · ${esc(stats.record_bytes ?? 20)} B/rec</div>
        </div>
        <div class="card">
          <div class="card-head"><span class="card-label">Latest Sample</span></div>
          <div class="mono" style="font-size:13px;font-weight:600;margin-top:4px;">${esc(fmtTs(stats.newest_ts))}</div>
          <div class="metric-sub mono">cursor #${esc(stats.write_idx ?? 0)}</div>
        </div>
      </div>

      <div class="grid grid-2" style="margin-bottom:14px;">
        <div class="card">
          <div class="card-head"><span class="card-label">CPU %</span><span class="badge accent mono">${latest ? `${esc(Number(latest.cpu_pct).toFixed(1))}%` : '—'}</span></div>
          <div data-chart="cpu">${samples.length ? '' : '<div class="empty">No samples yet.</div>'}</div>
        </div>
        <div class="card">
          <div class="card-head"><span class="card-label">RAM % &amp; Swap %</span><span class="badge mono">${latest ? `${esc(Number(latest.mem_pct).toFixed(1))}% · swap ${esc(Number(latest.swap_pct).toFixed(1))}%` : '—'}</span></div>
          <div data-chart="mem">${samples.length ? '' : '<div class="empty">No samples yet.</div>'}</div>
        </div>
        <div class="card">
          <div class="card-head"><span class="card-label">Load (1m)</span><span class="badge mono">${latest ? esc(Number(latest.load_1m).toFixed(2)) : '—'}</span></div>
          <div data-chart="load">${samples.length ? '' : '<div class="empty">No samples yet.</div>'}</div>
        </div>
        <div class="card">
          <div class="card-head"><span class="card-label">Network RX / TX (KB/s)</span><span class="badge mono">${latest ? `RX ${esc(latest.net_rx_kb)} · TX ${esc(latest.net_tx_kb)}` : '—'}</span></div>
          <div data-chart="net">${samples.length ? '' : '<div class="empty">No samples yet.</div>'}</div>
        </div>
      </div>

      <div class="card">
        <div class="card-head"><span class="card-label">Recent Samples</span><span class="mono" style="font-size:11px;color:var(--text-muted);">Newest 15 in ${esc(range)}</span></div>
        <div class="table-wrap"><table>
          <thead><tr><th>Timestamp</th><th>CPU %</th><th>RAM %</th><th>Swap %</th><th>Load 1m</th><th>Net RX (KB/s)</th><th>Net TX (KB/s)</th></tr></thead>
          <tbody>
            ${recentRows.length ? recentRows.map((s) => `<tr>
              <td class="mono" style="font-size:11.5px;">${esc(fmtTs(s.ts))}</td>
              <td class="mono">${esc(Number(s.cpu_pct).toFixed(1))}%</td>
              <td class="mono">${esc(Number(s.mem_pct).toFixed(1))}%</td>
              <td class="mono">${esc(Number(s.swap_pct).toFixed(1))}%</td>
              <td class="mono">${esc(Number(s.load_1m).toFixed(2))}</td>
              <td class="mono">${esc(s.net_rx_kb)}</td>
              <td class="mono">${esc(s.net_tx_kb)}</td>
            </tr>`).join('') : '<tr><td colspan="7" class="empty">No metrics recorded yet.</td></tr>'}
          </tbody>
        </table></div>
      </div>
    `;

    if (samples.length) {
      chartCleanups.push(attachChart(container.querySelector('[data-chart="cpu"]'), samples, [{ key: 'cpu_pct', label: 'CPU', color: 'var(--accent)', fill: true }], 100, '%'));
      chartCleanups.push(attachChart(container.querySelector('[data-chart="mem"]'), samples, [{ key: 'mem_pct', label: 'RAM', color: 'var(--ok)', fill: true }, { key: 'swap_pct', label: 'Swap', color: 'var(--warn)', dashed: true }], 100, '%'));
      chartCleanups.push(attachChart(container.querySelector('[data-chart="load"]'), samples, [{ key: 'load_1m', label: 'Load', color: 'var(--accent)', fill: true }], null, ''));
      chartCleanups.push(attachChart(container.querySelector('[data-chart="net"]'), samples, [{ key: 'net_rx_kb', label: 'RX', color: 'var(--ok)', fill: true }, { key: 'net_tx_kb', label: 'TX', color: 'var(--accent)', dashed: true }], null, ' KB'));
    }

    container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; confirmReset = false; load(); });
    container.querySelector('[data-sample]')?.addEventListener('click', async () => {
      if (busy) return;
      err = ''; notice = ''; confirmReset = false; busy = true; render();
      try {
        const res = await ctx.apiFetch('/api/m/metrics-history/sample', { method: 'POST' });
        notice = `Recorded sample at ${fmtTs(res.sample?.ts)}.`;
      } catch (ex) { err = ex.message; }
      busy = false; load();
    });
    container.querySelectorAll('[data-range]').forEach((b) => {
      b.addEventListener('click', () => { err = ''; notice = ''; range = b.dataset.range; load(); });
    });
    container.querySelector('[data-reset-ask]')?.addEventListener('click', () => { confirmReset = true; render(); });
    container.querySelector('[data-reset-cancel]')?.addEventListener('click', () => { confirmReset = false; render(); });
    container.querySelector('[data-reset-confirm]')?.addEventListener('click', async () => {
      if (busy) return;
      err = ''; notice = ''; confirmReset = false; busy = true; render();
      try {
        await ctx.apiFetch('/api/m/metrics-history/reset', { method: 'POST' });
        notice = 'Ring buffer cleared.';
      } catch (ex) { err = ex.message; }
      busy = false; load();
    });
  }

  async function load() {
    try {
      const overview = await ctx.apiFetch(`/api/m/metrics-history/overview?range=${encodeURIComponent(range)}`);
      if (disposed) return;
      lastData = overview;
      render();
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }

  load();
  return () => { disposed = true; clearCharts(); container.innerHTML = ''; };
}
