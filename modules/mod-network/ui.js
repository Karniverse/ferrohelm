export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  function fmtBytes(n) {
    const v = Number(n || 0);
    if (v >= 1024 ** 3) return `${(v / 1024 ** 3).toFixed(2)} GiB`;
    if (v >= 1024 ** 2) return `${(v / 1024 ** 2).toFixed(1)} MiB`;
    if (v >= 1024) return `${(v / 1024).toFixed(1)} KiB`;
    return `${v} B`;
  }

  function fmtSpeed(i) {
    if (i.speed_text) return i.speed_text;
    if (i.speed_mbps) {
      return i.speed_mbps >= 1000
        ? `${(i.speed_mbps / 1000).toFixed(i.speed_mbps % 1000 === 0 ? 0 : 1)} Gbps`
        : `${i.speed_mbps} Mbps`;
    }
    if (i.ifname === 'lo') return 'loopback';
    return 'virtual / n/a';
  }

  async function load() {
    try {
      const data = await ctx.apiFetch('/api/m/network/overview');
      if (disposed) return;
      const ifaces = data.interfaces || [];
      const dns = data.dns || [];
      const upstreamDns = data.upstream_dns || [];
      const dnsDomains = data.dns_domains || [];
      const gw = data.default_gateway;
      const warnings = data.warnings || [];

      const rows = ifaces.map((i) => {
        const addrs = Array.isArray(i.addr_info)
          ? i.addr_info
              .map((a) => (typeof a === 'string' ? a : `${a.local}/${a.prefixlen}`))
              .filter(Boolean)
              .join(', ')
          : '';
        const speed = fmtSpeed(i);
        const duplex = i.duplex && i.duplex !== 'unknown' ? ` · ${i.duplex}` : '';
        const mac = i.mac && i.mac !== '00:00:00:00:00:00' ? i.mac : '—';
        const mtu = i.mtu ? `MTU ${i.mtu}` : '';
        const mfg = i.manufacturer || '—';
        const drv = i.driver ? `<div style="font-size:10.5px;color:var(--text-dim);">${esc(i.driver)}</div>` : '';
        const traffic =
          i.rx_bytes || i.tx_bytes
            ? `↓ ${fmtBytes(i.rx_bytes)}<br/>↑ ${fmtBytes(i.tx_bytes)}`
            : '—';
        const state = String(i.operstate || '—').toUpperCase();
        return `
          <tr>
            <td class="mono">
              <strong>${esc(i.ifname)}</strong>
              ${i.wireless ? '<span class="badge accent" style="margin-left:4px;font-size:9.5px;">Wi-Fi</span>' : ''}
            </td>
            <td><span class="badge ${state === 'UP' ? 'ok' : ''}">${esc(state)}</span></td>
            <td class="mono" style="font-size:11.5px;word-break:break-word;">${esc(addrs || '—')}</td>
            <td class="mono" style="font-size:11.5px;white-space:nowrap;">${esc(speed)}${esc(duplex)}</td>
            <td class="mono" style="font-size:11px;">
              <div>${esc(mac)}</div>
              ${mtu ? `<div style="color:var(--text-dim);">${esc(mtu)}</div>` : ''}
            </td>
            <td style="font-size:11.5px;">
              <div>${esc(mfg)}</div>
              ${drv}
            </td>
            <td class="mono" style="font-size:11px;white-space:nowrap;color:var(--text-muted);">${traffic}</td>
          </tr>
        `;
      }).join('');

      container.innerHTML = `
        <div class="toolbar">
          <button class="btn sm" data-refresh>Refresh</button>
          ${gw?.gateway ? `<span class="badge mono">GW ${esc(gw.gateway)}${gw.dev ? ` (${esc(gw.dev)})` : ''}</span>` : ''}
          <span class="badge ok mono" style="margin-left:auto;">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </div>
        ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
        ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}
        ${warnings.map((w) => `<div class="alert warn">${esc(w)}</div>`).join('')}
        <div class="card" style="margin-bottom:12px;">
          <div class="card-head">
            <span class="card-label">Interfaces &amp; Link Details</span>
            <span class="badge mono">${ifaces.length}</span>
          </div>
          <div class="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>Interface</th>
                  <th>State</th>
                  <th>Addresses</th>
                  <th>Speed / Duplex</th>
                  <th>MAC / MTU</th>
                  <th>Manufacturer / Driver</th>
                  <th>RX / TX</th>
                </tr>
              </thead>
              <tbody>${rows || '<tr><td colspan="7" class="empty">No interfaces reported.</td></tr>'}</tbody>
            </table>
          </div>
        </div>
        <div class="grid grid-2">
          <div class="card">
            <div class="card-head"><span class="card-label">DNS Servers &amp; Resolver</span></div>
            <div style="display:flex;gap:6px;flex-wrap:wrap;margin-bottom:8px;">
              ${dns.length ? dns.map((d) => `<span class="badge mono">${esc(d)}</span>`).join('') : '<span style="color:var(--text-muted)">None reported</span>'}
            </div>
            ${upstreamDns.length ? `
              <div style="font-size:11px;color:var(--text-muted);margin-bottom:4px;">Upstream DNS (resolvectl):</div>
              <div style="display:flex;gap:6px;flex-wrap:wrap;margin-bottom:8px;">
                ${upstreamDns.map((d) => `<span class="badge ok mono">${esc(d)}</span>`).join('')}
              </div>` : ''}
            ${dnsDomains.length ? `
              <div style="font-size:11px;color:var(--text-muted);">
                Search domains: <span class="mono">${esc(dnsDomains.join(', '))}</span>
              </div>` : ''}
          </div>
          <form class="card" data-wol>
            <div class="card-head"><span class="card-label">Wake-on-LAN</span></div>
            <div style="display:flex;gap:6px;flex-wrap:wrap;">
              <input class="input mono" name="mac" placeholder="AA:BB:CC:DD:EE:FF" style="flex:1;min-width:170px;" required />
              <button class="btn primary sm" type="submit">Send Magic Packet</button>
            </div>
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
