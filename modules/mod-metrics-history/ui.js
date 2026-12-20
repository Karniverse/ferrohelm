export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let range = '24h';
  let lastData = null;
  let confirmReset = false;
  let busy = false;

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
    return new Date(Number(ts) * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  }

  function fmtBytes(n) {
    const v = Number(n || 0);
    if (v < 1024) return `${v} B`;
    return `${(v / 1024).toFixed(1)} KB`;
  }

  function buildSparkline(samples, seriesList, maxFixed) {
    const w = 360;
    const h = 88;
    const padX = 6;
    const padY = 8;
    if (!samples.length) {
      return `<div class="empty" style="padding:26px 8px;">No samples in selected range. Click "Record Sample Now".</div>`;
    }
    let maxVal = maxFixed ?? 0;
    if (maxFixed == null) {
      for (const s of samples) {
        for (const sr of seriesList) {
          const val = Number(s[sr.key] ?? 0);
          if (val > maxVal) maxVal = val;
        }
      }
      if (maxVal <= 0) maxVal = 1;
      else maxVal *= 1.1;
    }

    const innerW = w - padX * 2;
    const innerH = h - padY * 2;
    const xAt = (i) =>
      samples.length === 1 ? w / 2 : padX + (i / (samples.length - 1)) * innerW;
    const yAt = (v) => padY + innerH - (Math.max(0, Math.min(maxVal, v)) / maxVal) * innerH;

    const lines = seriesList
      .map((sr) => {
        if (samples.length === 1) {
          const cy = yAt(Number(samples[0][sr.key] ?? 0)).toFixed(1);
          return `<circle cx="${(w / 2).toFixed(1)}" cy="${cy}" r="3.5" fill="${sr.color}" />`;
        }
        const pts = samples
          .map((s, i) => `${xAt(i).toFixed(1)},${yAt(Number(s[sr.key] ?? 0)).toFixed(1)}`)
          .join(' ');
        const areaPts = `${padX},${padY + innerH} ${pts} ${xAt(samples.length - 1).toFixed(1)},${padY + innerH}`;
        return `
          ${sr.fill ? `<polygon points="${areaPts}" fill="${sr.fill}" />` : ''}
          <polyline fill="none" stroke="${sr.color}" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" points="${pts}" />
        `;
      })
      .join('');

    const firstLabel = fmtShortTime(samples[0].ts);
    const lastLabel = fmtShortTime(samples[samples.length - 1].ts);
    return `
      <svg viewBox="0 0 ${w} ${h}" style="width:100%;height:96px;display:block;" preserveAspectRatio="none" aria-hidden="true">
        <line x1="${padX}" y1="${padY}" x2="${w - padX}" y2="${padY}" stroke="var(--border)" stroke-dasharray="3 3" stroke-width="1" />
        <line x1="${padX}" y1="${padY + innerH / 2}" x2="${w - padX}" y2="${padY + innerH / 2}" stroke="var(--border)" stroke-dasharray="3 3" stroke-width="1" />
        <line x1="${padX}" y1="${padY + innerH}" x2="${w - padX}" y2="${padY + innerH}" stroke="var(--border)" stroke-width="1" />
        ${lines}
      </svg>
      <div style="display:flex;justify-content:space-between;font-size:10.5px;color:var(--text-dim);" class="mono">
        <span>${esc(firstLabel)}</span>
        <span>max ${esc(maxVal.toFixed(maxFixed ? 0 : 1))}</span>
        <span>${esc(lastLabel)}</span>
      </div>
    `;
  }

  function render() {
    if (disposed || !lastData) return;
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
          ${['24h', '7d', '30d'].map((r) => `
            <button class="btn sm ${range === r ? 'primary' : ''}" data-range="${r}">${r}</button>
          `).join('')}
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
          <div class="card-head">
            <span class="card-label">CPU %</span>
            <span class="badge mono">${latest ? `${esc(Number(latest.cpu_pct).toFixed(1))}%` : '—'}</span>
          </div>
          ${buildSparkline(samples, [{ key: 'cpu_pct', color: 'var(--accent)', fill: 'var(--accent-soft)' }], 100)}
        </div>
        <div class="card">
          <div class="card-head">
            <span class="card-label">RAM % &amp; Swap %</span>
            <span class="badge mono">${latest ? `${esc(Number(latest.mem_pct).toFixed(1))}% · swap ${esc(Number(latest.swap_pct).toFixed(1))}%` : '—'}</span>
          </div>
          ${buildSparkline(samples, [
            { key: 'mem_pct', color: 'var(--ok)', fill: 'var(--ok-soft)' },
            { key: 'swap_pct', color: 'var(--warn)', fill: null },
          ], 100)}
        </div>
        <div class="card">
          <div class="card-head">
            <span class="card-label">Load (1m)</span>
            <span class="badge mono">${latest ? esc(Number(latest.load_1m).toFixed(2)) : '—'}</span>
          </div>
          ${buildSparkline(samples, [{ key: 'load_1m', color: 'var(--accent)', fill: 'var(--accent-soft)' }], null)}
        </div>
        <div class="card">
          <div class="card-head">
            <span class="card-label">Network RX / TX (KB/s)</span>
            <span class="badge mono">${latest ? `RX ${esc(latest.net_rx_kb)} · TX ${esc(latest.net_tx_kb)}` : '—'}</span>
          </div>
          ${buildSparkline(samples, [
            { key: 'net_rx_kb', color: 'var(--ok)', fill: 'var(--ok-soft)' },
            { key: 'net_tx_kb', color: 'var(--accent)', fill: null },
          ], null)}
        </div>
      </div>

      <div class="card">
        <div class="card-head">
          <span class="card-label">Recent Samples</span>
          <span class="mono" style="font-size:11px;color:var(--text-muted);">Newest 15 in ${esc(range)}</span>
        </div>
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

    container.querySelector('[data-refresh]')?.addEventListener('click', () => {
      err = ''; notice = ''; confirmReset = false; load();
    });
    container.querySelector('[data-sample]')?.addEventListener('click', async () => {
      if (busy) return;
      err = ''; notice = ''; confirmReset = false; busy = true; render();
      try {
        const res = await ctx.apiFetch('/api/m/metrics-history/sample', { method: 'POST' });
        notice = `Recorded sample at ${fmtTs(res.sample?.ts)}.`;
      } catch (ex) { err = ex.message; }
      busy = false;
      load();
    });
    container.querySelectorAll('[data-range]').forEach((b) => {
      b.addEventListener('click', () => {
        err = ''; notice = ''; range = b.dataset.range; load();
      });
    });
    container.querySelector('[data-reset-ask]')?.addEventListener('click', () => {
      confirmReset = true; render();
    });
    container.querySelector('[data-reset-cancel]')?.addEventListener('click', () => {
      confirmReset = false; render();
    });
    container.querySelector('[data-reset-confirm]')?.addEventListener('click', async () => {
      if (busy) return;
      err = ''; notice = ''; confirmReset = false; busy = true; render();
      try {
        await ctx.apiFetch('/api/m/metrics-history/reset', { method: 'POST' });
        notice = 'Ring buffer cleared.';
      } catch (ex) { err = ex.message; }
      busy = false;
      load();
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
  return () => { disposed = true; container.innerHTML = ''; };
}
