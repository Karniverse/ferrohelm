export function mount(container, ctx) {
  let disposed = false;
  let showSystem = false;
  let data = null;
  const esc = (s) => String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

  function render() {
    if (disposed || !data) return;
    const all = data.users || [];
    const shown = showSystem ? all : all.filter((u) => !u.system);
    const pgroups = data.privileged_groups || [];
    const keys = data.ssh_keys || [];
    container.innerHTML = `
      <div class="toolbar">
        <label style="display:inline-flex;align-items:center;gap:6px;font-size:12px;color:var(--text-muted);cursor:pointer;">
          <input type="checkbox" data-sys ${showSystem ? 'checked' : ''} /> Show system accounts (${all.length})
        </label>
        <button class="btn sm" data-refresh>Refresh</button>
        <span class="badge ok mono" style="margin-left:auto;">${esc(data.source)} · ${esc(data.groups_count)} groups · pid ${esc(data.pid)}</span>
      </div>
      ${pgroups.length ? `<div class="grid grid-3" style="margin-bottom:12px;">${pgroups.map((g) => `
        <div class="card"><div class="card-head"><span class="card-label">${esc(g.group)}</span><span class="badge warn mono">${g.members.length}</span></div>
        <div class="mono" style="font-size:12px;">${g.members.map(esc).join(', ')}</div></div>`).join('')}</div>` : ''}
      <div class="card" style="margin-bottom:12px;">
        <div class="card-head"><span class="card-label">Accounts</span><span class="badge mono">${shown.length}</span></div>
        <div class="table-wrap" style="max-height:calc(100vh - 300px);overflow-y:auto;"><table><thead><tr><th>User</th><th>UID</th><th>Home</th><th>Shell / Status</th></tr></thead><tbody>
          ${shown.map((u) => `<tr><td class="mono">${esc(u.name)}</td><td class="mono" style="color:var(--text-muted);">${esc(u.uid)}</td><td class="mono" style="font-size:12px;color:var(--text-muted);">${esc(u.home || '—')}</td><td class="mono" style="font-size:12px;">${esc(u.shell)}</td></tr>`).join('')}
        </tbody></table></div>
      </div>
      <div class="card"><div class="card-head"><span class="card-label">Authorized SSH Keys (current user)</span><span class="badge mono">${keys.length}</span></div>
        ${keys.length ? keys.map((k) => `<div class="mono" style="font-size:12px;color:var(--text-muted);">${esc(k.type)} ${esc(k.comment)}</div>`).join('') : '<div style="font-size:12px;color:var(--text-muted);">No keys in ~/.ssh/authorized_keys.</div>'}
      </div>
    `;
    container.querySelector('[data-sys]')?.addEventListener('change', (e) => { showSystem = e.target.checked; render(); });
    container.querySelector('[data-refresh]')?.addEventListener('click', load);
  }

  async function load() {
    try {
      data = await ctx.apiFetch('/api/m/users/overview');
      render();
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }
  load();
  return () => { disposed = true; container.innerHTML = ''; };
}
