export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  const esc = (s) => String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

  async function load() {
    try {
      const data = await ctx.apiFetch('/api/m/network/overview');
      if (disposed) return;
      const ifaces = data.interfaces || [];
      const dns = data.dns || [];
      const rows = ifaces.map((i) => {
        if (i.InterfaceAlias) {
          return `<tr><td class="mono">${esc(i.InterfaceAlias)}</td><td class="mono">${esc(i.family)}</td><td class="mono">${esc(i.IPAddress)}/${esc(i.PrefixLength)}</td></tr>`;
        }
        const addrs = (i.addr_info || []).map((a) => `${a.local}/${a.prefixlen}`).join(', ');
        return `<tr><td class="mono">${esc(i.ifname)}</td><td><span class="badge ${i.operstate === 'UP' ? 'ok' : ''}">${esc(i.operstate || '—')}</span></td><td class="mono">${esc(addrs || '—')}</td></tr>`;
      }).join('');
      container.innerHTML = `
        <div class="toolbar">
          <button class="btn sm" data-refresh>Refresh</button>
          <span class="badge ok mono" style="margin-left:auto;">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </div>
        ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
        ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}
        <div class="card" style="margin-bottom:12px;">
          <div class="card-head"><span class="card-label">Interfaces & Addresses</span><span class="badge mono">${ifaces.length}</span></div>
          <div class="table-wrap"><table><thead><tr><th>Interface</th><th>State / Family</th><th>Addresses</th></tr></thead><tbody>${rows || '<tr><td colspan="3" class="empty">No interfaces.</td></tr>'}</tbody></table></div>
        </div>
        <div class="grid grid-2">
          <div class="card"><div class="card-head"><span class="card-label">DNS Servers</span></div><div style="display:flex;gap:6px;flex-wrap:wrap;">${dns.length ? dns.map((d) => `<span class="badge mono">${esc(d)}</span>`).join('') : '<span style="color:var(--text-muted)">None reported</span>'}</div></div>
          <form class="card" data-wol>
            <div class="card-head"><span class="card-label">Wake-on-LAN</span></div>
            <div style="display:flex;gap:6px;"><input class="input mono" name="mac" placeholder="AA:BB:CC:DD:EE:FF" required /><button class="btn primary sm" type="submit">Send Magic Packet</button></div>
          </form>
        </div>
      `;
      container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; load(); });
      container.querySelector('[data-wol]')?.addEventListener('submit', async (e) => {
        e.preventDefault();
        const mac = new FormData(e.target).get('mac');
        err = ''; notice = '';
        try {
          await ctx.apiFetch('/api/m/network/wol', { method: 'POST', json: { mac } });
          notice = `Wake-on-LAN magic packet sent to ${mac}.`;
        } catch (ex) { err = ex.message; }
        load();
      });
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }
  load();
  return () => { disposed = true; container.innerHTML = ''; };
}
