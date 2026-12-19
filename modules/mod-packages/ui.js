export function mount(container, ctx) {
  let disposed = false;
  let query = '';
  const esc = (s) => String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

  async function load() {
    try {
      const qs = query.trim() ? `?q=${encodeURIComponent(query.trim())}` : '';
      const data = await ctx.apiFetch(`/api/m/packages/overview${qs}`);
      if (disposed) return;
      const pkgs = data.packages || [];
      const upg = data.upgradable || [];
      container.innerHTML = `
        <div class="toolbar">
          <input class="input" data-q placeholder="Search installed packages…" value="${esc(query)}" style="max-width:280px;" />
          <button class="btn sm primary" data-go>Search</button>
          <span class="badge ok mono" style="margin-left:auto;">${esc(data.source)} · ${esc(data.total_matched)} matched · pid ${esc(data.pid)}</span>
        </div>
        ${upg.length ? `<div class="card" style="margin-bottom:12px;">
          <div class="card-head"><span class="card-label">Upgradable Packages</span><span class="badge warn mono">${upg.length}</span></div>
          <div class="table-wrap" style="max-height:220px;overflow-y:auto;"><table><thead><tr><th>Package</th><th>Available</th><th>Detail</th></tr></thead><tbody>
          ${upg.map((u) => `<tr><td class="mono">${esc(u.name)}</td><td class="mono">${esc(u.available)}</td><td class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(u.detail)}</td></tr>`).join('')}
          </tbody></table></div></div>` : ''}
        <div class="card">
          <div class="card-head"><span class="card-label">Installed Packages (first 200)</span></div>
          <div class="table-wrap" style="max-height:calc(100vh - 240px);overflow-y:auto;"><table><thead><tr><th>Name</th><th>Version</th><th>Arch</th></tr></thead><tbody>
            ${pkgs.length ? pkgs.map((p) => `<tr><td class="mono">${esc(p.name)}</td><td class="mono" style="font-size:12px;color:var(--text-muted);">${esc(p.version)}</td><td class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(p.arch)}</td></tr>`).join('') : '<tr><td colspan="3" class="empty">No packages matched.</td></tr>'}
          </tbody></table></div>
        </div>
      `;
      container.querySelector('[data-go]')?.addEventListener('click', () => { query = container.querySelector('[data-q]').value; load(); });
      container.querySelector('[data-q]')?.addEventListener('keydown', (e) => { if (e.key === 'Enter') { query = e.target.value; load(); } });
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }
  load();
  return () => { disposed = true; container.innerHTML = ''; };
}
