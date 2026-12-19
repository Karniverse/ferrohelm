export function mount(container, ctx) {
  let disposed = false;
  const esc = (s) => String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

  async function load() {
    container.innerHTML = '<div class="empty mono">Querying storage…</div>';
    try {
      const data = await ctx.apiFetch('/api/m/storage/overview');
      if (disposed) return;
      const vols = data.volumes || [];
      const devs = data.devices || [];
      container.innerHTML = `
        <div class="toolbar">
          <button class="btn sm" data-refresh>Refresh</button>
          <span class="badge ok mono" style="margin-left: auto;">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </div>
        <div class="card" style="margin-bottom: 12px;">
          <div class="card-head"><span class="card-label">Volumes & Mounts</span><span class="badge mono">${vols.length}</span></div>
          <div style="display:flex;flex-direction:column;gap:10px;">
            ${vols.length ? vols.map((v) => {
              const total = Number(v.total_bytes || 0);
              const used = Number(v.used_bytes || 0);
              const pct = total > 0 ? Math.min(100, (used / total) * 100) : 0;
              const tone = pct >= 88 ? 'err' : pct >= 70 ? 'warn' : 'ok';
              return `<div>
                <div style="display:flex;justify-content:space-between;font-size:12px;" class="mono">
                  <span>${esc(v.mount)} <span class="badge">${esc(v.fs_type || '')}</span> ${v.health ? `<span class="badge ${v.health === 'Healthy' ? 'ok' : 'warn'}">${esc(v.health)}</span>` : ''}</span>
                  <span style="color:var(--text-muted);">${ctx.fmtBytes(used)} / ${ctx.fmtBytes(total)} (${pct.toFixed(1)}%)</span>
                </div>
                <div class="bar" style="margin-top:4px;"><span class="${tone}" style="width:${pct.toFixed(1)}%"></span></div>
              </div>`;
            }).join('') : '<div class="empty">No volumes reported.</div>'}
          </div>
        </div>
        <div class="card" style="margin-bottom: 12px;">
          <div class="card-head"><span class="card-label">Physical / Block Devices</span><span class="badge mono">${devs.length}</span></div>
          <div class="table-wrap"><table><thead><tr><th>Name / Model</th><th>Type</th><th>Size</th><th>Status</th></tr></thead><tbody>
            ${devs.length ? devs.map((d) => `<tr>
              <td class="mono">${esc(d.FriendlyName || d.model || d.name || 'disk')}</td>
              <td class="mono">${esc(d.MediaType || d.type || d.fstype || '—')}</td>
              <td class="mono">${ctx.fmtBytes(Number(d.Size ?? d.size ?? 0))}</td>
              <td><span class="badge ${(d.HealthStatus === 'Healthy' || d.state === 'running') ? 'ok' : ''}">${esc(d.HealthStatus || d.state || 'ok')}</span></td>
            </tr>`).join('') : '<tr><td colspan="4" class="empty">No physical disks reported.</td></tr>'}
          </tbody></table></div>
        </div>
        ${data.fstab ? `<div class="card"><div class="card-head"><span class="card-label">/etc/fstab</span></div><pre class="mono" style="margin:0;font-size:12px;overflow-x:auto;color:var(--text-muted);">${esc(data.fstab)}</pre></div>` : ''}
      `;
      container.querySelector('[data-refresh]')?.addEventListener('click', load);
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }
  load();
  return () => { disposed = true; container.innerHTML = ''; };
}
