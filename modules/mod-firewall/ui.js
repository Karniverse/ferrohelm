export function mount(container, ctx) {
  let disposed = false;
  const esc = (s) => String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

  async function load() {
    container.innerHTML = '<div class="empty mono">Inspecting firewall…</div>';
    try {
      const data = await ctx.apiFetch('/api/m/firewall/status');
      if (disposed) return;
      const profiles = data.profiles || [];
      const rules = data.rules || [];
      container.innerHTML = `
        <div class="toolbar">
          <button class="btn sm" data-refresh>Refresh</button>
          <span class="badge ok mono" style="margin-left:auto;">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </div>
        ${profiles.length ? `<div class="grid grid-3" style="margin-bottom:12px;">${profiles.map((p) => `
          <div class="card">
            <div class="card-head"><span class="card-label">${esc(p.Name)}</span><span class="badge ${p.Enabled ? 'ok' : 'err'}">${p.Enabled ? 'enabled' : 'disabled'}</span></div>
            <div class="mono" style="font-size:12px;color:var(--text-muted);">In: ${esc(p.DefaultInboundAction)} · Out: ${esc(p.DefaultOutboundAction)}</div>
          </div>`).join('')}</div>` : ''}
        ${rules.length ? `<div class="card"><div class="card-head"><span class="card-label">Enabled Inbound Rules (top 80)</span></div>
          <div class="table-wrap" style="max-height:calc(100vh - 280px);overflow-y:auto;"><table><thead><tr><th>Rule</th><th>Action</th><th>Profile</th></tr></thead><tbody>
          ${rules.map((r) => `<tr><td class="mono">${esc(r.DisplayName)}</td><td><span class="badge ${r.Action === 'Allow' ? 'ok' : 'err'}">${esc(r.Action)}</span></td><td class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(r.Profile)}</td></tr>`).join('')}
          </tbody></table></div></div>` : ''}
        ${data.rules_text ? `<div class="card" style="margin-bottom:12px;"><div class="card-head"><span class="card-label">Ruleset</span></div><pre class="mono" style="margin:0;font-size:12px;overflow-x:auto;color:var(--text-muted);">${esc(data.rules_text)}</pre></div>` : ''}
        ${data.fail2ban ? `<div class="card"><div class="card-head"><span class="card-label">Fail2Ban Status</span></div><pre class="mono" style="margin:0;font-size:12px;overflow-x:auto;color:var(--text-muted);">${esc(data.fail2ban)}</pre></div>` : ''}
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
