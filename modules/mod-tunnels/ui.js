export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let lastData = null;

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

  function fmtHandshake(ts) {
    const n = Number(ts || 0);
    if (!n) return 'never';
    return new Date(n * 1000).toLocaleString();
  }

  function render() {
    if (disposed || !lastData) return;
    const data = lastData;
    const providers = data.providers || [];
    const services = data.services || [];
    const wgIfaces = data.wireguard?.interfaces || [];
    const wgPeers = data.wireguard?.peers || [];
    const ts = data.tailscale;
    const ssh = data.ssh_tunnels || [];
    const helperBadge = data.helper_available
      ? '<span class="badge ok">helper connected</span>'
      : '<span class="badge">helper read-only</span>';

    container.innerHTML = `
      <div class="toolbar">
        <button class="btn sm" data-refresh>Refresh</button>
        <span style="margin-left:auto;display:flex;gap:6px;align-items:center;">
          ${helperBadge}
          <span class="badge ok mono">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}
      ${data.note ? `<div class="alert" style="color:var(--text-muted);">${esc(data.note)}</div>` : ''}

      <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(230px,1fr));gap:12px;margin-bottom:14px;">
        ${providers.map((p) => `
          <div class="card" style="padding:12px;">
            <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;">
              <strong>${esc(p.name)}</strong>
              <span class="badge ${p.installed ? 'ok' : ''}">${p.installed ? 'detected' : 'missing'}</span>
            </div>
            <div class="mono" style="font-size:11px;color:var(--text-muted);word-break:break-all;">
              ${p.binary ? esc(p.binary) : 'Not detected'}
              ${p.version ? `<br/>${esc(p.version)}` : ''}
            </div>
            ${p.detail ? `<div style="font-size:11.5px;color:var(--text-muted);margin-top:6px;">${esc(p.detail)}</div>` : ''}
          </div>
        `).join('')}
      </div>

      ${services.length ? `
        <div class="card" style="padding:12px;margin-bottom:14px;">
          <strong style="display:block;margin-bottom:8px;">Allowlisted Tunnel Services</strong>
          <div class="table-wrap"><table>
            <thead><tr><th>Label</th><th>Unit</th><th>State</th><th>Control</th></tr></thead>
            <tbody>
              ${services.map((s) => `<tr>
                <td>${esc(s.label)}</td>
                <td class="mono" style="font-size:12px;">${esc(s.unit)}</td>
                <td><span class="badge ${s.active_state === 'active' ? 'ok' : ''}">${esc(s.active_state)}</span></td>
                <td style="display:flex;gap:5px;">
                  <button class="btn sm" data-svc="${esc(s.unit)}" data-act="start" ${data.helper_available ? '' : 'disabled title="Requires ferrohelm-helper"'}>Start</button>
                  <button class="btn sm" data-svc="${esc(s.unit)}" data-act="restart" ${data.helper_available ? '' : 'disabled title="Requires ferrohelm-helper"'}>Restart</button>
                  <button class="btn danger sm" data-svc="${esc(s.unit)}" data-act="stop" ${data.helper_available ? '' : 'disabled title="Requires ferrohelm-helper"'}>Stop</button>
                </td>
              </tr>`).join('')}
            </tbody>
          </table></div>
        </div>
      ` : ''}

      <div class="card" style="padding:12px;margin-bottom:14px;">
        <strong style="display:block;margin-bottom:8px;">WireGuard Interfaces &amp; Peers (Keys Redacted)</strong>
        ${wgIfaces.length ? `
          <div class="table-wrap" style="margin-bottom:10px;"><table>
            <thead><tr><th>Interface</th><th>Public Key</th><th>Listen Port</th><th>FWMark</th></tr></thead>
            <tbody>
              ${wgIfaces.map((i) => `<tr>
                <td class="mono">${esc(i.interface)}</td>
                <td class="mono" style="font-size:11px;word-break:break-all;">${esc(i.public_key)}</td>
                <td class="mono">${esc(i.listen_port)}</td>
                <td class="mono">${esc(i.fwmark)}</td>
              </tr>`).join('')}
            </tbody>
          </table></div>
          <div class="table-wrap"><table>
            <thead><tr><th>Interface</th><th>Peer PubKey</th><th>Endpoint</th><th>Allowed IPs</th><th>Handshake</th><th>RX / TX</th></tr></thead>
            <tbody>
              ${wgPeers.length ? wgPeers.map((p) => `<tr>
                <td class="mono">${esc(p.interface)}</td>
                <td class="mono" style="font-size:11px;max-width:180px;overflow:hidden;text-overflow:ellipsis;">${esc(p.public_key)}</td>
                <td class="mono" style="font-size:11.5px;">${esc(p.endpoint || '—')}</td>
                <td class="mono" style="font-size:11px;">${esc(p.allowed_ips)}</td>
                <td style="font-size:11.5px;color:var(--text-muted);">${esc(fmtHandshake(p.latest_handshake))}</td>
                <td class="mono" style="font-size:11px;">${esc(fmtBytes(p.transfer_rx))} / ${esc(fmtBytes(p.transfer_tx))}</td>
              </tr>`).join('') : '<tr><td colspan="6" class="empty">No WireGuard peers reported.</td></tr>'}
            </tbody>
          </table></div>
        ` : '<div class="empty">No active WireGuard interfaces reported. Private and preshared keys are never exported.</div>'}
      </div>

      <div class="card" style="padding:12px;margin-bottom:14px;">
        <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px;">
          <strong>Tailscale Status</strong>
          ${ts ? `<span class="badge ${ts.backend_state === 'Running' ? 'ok' : ''}">${esc(ts.backend_state)}</span>` : ''}
        </div>
        ${ts ? `
          <div class="mono" style="font-size:11.5px;color:var(--text-muted);margin-bottom:8px;">
            Self: ${esc(ts.self_dns || ts.self_host || '—')} · IPs: ${esc((ts.self_ips || []).join(', ') || '—')}${ts.tailnet ? ` · Tailnet: ${esc(ts.tailnet)}` : ''}
          </div>
          <div class="table-wrap"><table>
            <thead><tr><th>Host</th><th>DNS</th><th>IPs</th><th>OS</th><th>State</th><th>RX / TX</th></tr></thead>
            <tbody>
              ${(ts.peers || []).length ? ts.peers.map((p) => `<tr>
                <td class="mono">${esc(p.host_name)}</td>
                <td class="mono" style="font-size:11px;">${esc(p.dns_name)}</td>
                <td class="mono" style="font-size:11px;">${esc((p.ips || []).join(', '))}</td>
                <td class="mono" style="font-size:11px;">${esc(p.os)}</td>
                <td><span class="badge ${p.online ? 'ok' : ''}">${p.online ? (p.active ? 'active' : 'online') : 'offline'}</span></td>
                <td class="mono" style="font-size:11px;">${esc(fmtBytes(p.rx_bytes))} / ${esc(fmtBytes(p.tx_bytes))}</td>
              </tr>`).join('') : '<tr><td colspan="6" class="empty">No Tailscale peers found.</td></tr>'}
            </tbody>
          </table></div>
        ` : '<div class="empty">Tailscale status unavailable.</div>'}
      </div>

      <div class="card" style="padding:12px;">
        <strong style="display:block;margin-bottom:8px;">Active SSH / autossh Tunnels (read-only)</strong>
        <div class="table-wrap"><table>
          <thead><tr><th>PID</th><th>Program</th><th>Forwards</th><th>Destination</th></tr></thead>
          <tbody>
            ${ssh.length ? ssh.map((t) => `<tr>
              <td class="mono">${esc(t.pid)}</td>
              <td class="mono">${esc(t.program)}</td>
              <td class="mono" style="font-size:11.5px;">${esc((t.forwards || []).join(', '))}</td>
              <td class="mono" style="font-size:11.5px;">${esc(t.destination || '—')}</td>
            </tr>`).join('') : '<tr><td colspan="4" class="empty">No active SSH port-forwarding processes found.</td></tr>'}
          </tbody>
        </table></div>
      </div>
    `;

    container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; load(); });
    container.querySelectorAll('[data-svc]').forEach((b) => {
      b.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          await ctx.apiFetch('/api/m/tunnels/service-action', {
            method: 'POST',
            json: { unit: b.dataset.svc, action: b.dataset.act },
          });
          notice = `Sent "${b.dataset.act}" to ${b.dataset.svc}.`;
        } catch (ex) { err = ex.message; }
        load();
      });
    });
  }

  async function load() {
    try {
      lastData = await ctx.apiFetch('/api/m/tunnels/overview');
      if (disposed) return;
      render();
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }

  load();
  return () => { disposed = true; container.innerHTML = ''; };
}
