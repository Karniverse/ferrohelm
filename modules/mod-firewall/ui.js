// Zero-build native ES module UI chunk for FerroHelm `mod-firewall`.
// Manages UFW rules & default policies via ferrohelm-helper (read-only on Windows / nftables-only hosts).

export function mount(container, ctx) {
  let disposed = false;
  let busy = false;
  let tab = 'rules'; // 'rules' | 'raw'
  let lastData = null;
  let notice = null; // { kind: 'ok'|'err', text }
  let pendingToggle = null; // true (enable) | false (disable) | null
  let pendingDelete = null; // rule object | null
  let selectedRule = null; // rule object | null
  let portInfo = null; // response from /port-info
  let portLoading = false;
  let portErr = '';
  let draftIncoming = 'deny';
  let draftOutgoing = 'allow';
  let form = {
    port: '',
    proto: 'tcp',
    action: 'allow',
    from: '',
    comment: '',
  };

  const isAdmin = (ctx.role || 'viewer') === 'admin';
  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');

  const PRESETS = [
    { label: 'SSH 22/tcp', port: '22', proto: 'tcp', action: 'allow', comment: 'SSH access' },
    { label: 'HTTP 80/tcp', port: '80', proto: 'tcp', action: 'allow', comment: 'HTTP web' },
    { label: 'HTTPS 443/tcp', port: '443', proto: 'tcp', action: 'allow', comment: 'HTTPS web' },
    { label: 'FerroHelm 9090/tcp', port: '9090', proto: 'tcp', action: 'allow', comment: 'FerroHelm UI' },
    { label: 'Samba 445/tcp', port: '445', proto: 'tcp', action: 'allow', comment: 'Samba SMB' },
  ];

  function actionBadgeClass(action) {
    const a = String(action || '').toUpperCase();
    if (a.startsWith('ALLOW')) return 'ok';
    if (a.startsWith('LIMIT')) return 'warn';
    if (a.startsWith('DENY') || a.startsWith('REJECT')) return 'err';
    return '';
  }

  function stateBadge(data) {
    if (data.source === 'windows-firewall') {
      return data.active
        ? { cls: 'ok', text: 'Windows Firewall: Active' }
        : { cls: 'warn', text: 'Windows Firewall: Off' };
    }
    if (data.ufw_installed) {
      return data.active
        ? { cls: 'ok', text: 'UFW: Active' }
        : { cls: 'warn', text: 'UFW: Inactive' };
    }
    if (data.nft_ruleset || String(data.source || '').includes('nftables')) {
      return { cls: 'info', text: 'nftables only' };
    }
    if (data.source === 'iptables') {
      return { cls: 'info', text: 'iptables only' };
    }
    return { cls: 'err', text: 'Unavailable' };
  }

  function fail2banBadge(data) {
    const jails = Array.isArray(data.fail2ban_jails)
      ? data.fail2ban_jails
      : Array.isArray(data.fail2ban?.jails)
        ? data.fail2ban.jails
        : [];
    const active = Boolean(data.fail2ban?.active || jails.length > 0);
    if (!active) {
      return { cls: '', text: 'Fail2ban: inactive', title: 'fail2ban service not detected or inactive' };
    }
    const label = jails.length
      ? `Fail2ban: ${jails.length} jail${jails.length === 1 ? '' : 's'}`
      : 'Fail2ban: active';
    const title = jails.length ? `Active jails: ${jails.join(', ')}` : 'fail2ban running (0 active jails)';
    return { cls: 'ok', text: label, title };
  }

  function mutationLockReason(data) {
    if (!isAdmin) return 'Admin required';
    if (data.source === 'windows-firewall') return 'Read-only on Windows (netsh)';
    if (!data.helper_available) return data.helper_detail || 'ferrohelm-helper unavailable';
    if (!data.ufw_installed) return 'UFW not installed (nftables read-only)';
    if (!data.can_manage) return data.helper_detail || 'Read-only helper mode';
    return '';
  }

  function isSshRule(rule) {
    const to = String(rule?.to || '').toLowerCase();
    return to === '22' || to.startsWith('22/') || to.includes('openssh');
  }

  function policyChanged(data) {
    const curIn = data.default_incoming || '';
    const curOut = data.default_outgoing || '';
    return draftIncoming !== curIn || draftOutgoing !== curOut;
  }

  function render() {
    if (disposed || !lastData) return;
    const data = lastData;
    const isWin = data.source === 'windows-firewall';
    const rules = Array.isArray(data.rules) ? data.rules : [];
    const profiles = Array.isArray(data.profiles) ? data.profiles : [];
    const st = stateBadge(data);
    const f2b = fail2banBadge(data);
    const lockReason = mutationLockReason(data);
    const canMutate = lockReason === '' && !busy;
    const rawLabel = data.ruleset_label === 'iptables' ? 'iptables' : isWin ? 'netsh' : 'nftables';
    const curIn = data.default_incoming || '';
    const curOut = data.default_outgoing || '';
    const hasPolicyChange = policyChanged(data);
    const rawText = data.nft_ruleset || '';

    const defaultOptions = (selected) =>
      ['allow', 'deny', 'reject']
        .map(
          (v) => `<option value="${v}" ${selected === v ? 'selected' : ''}>${v}</option>`,
        )
        .join('');

    const prevTable = container.querySelector('[data-rules-scroll]');
    const prevTableTop = prevTable ? prevTable.scrollTop : 0;
    const prevTableLeft = prevTable ? prevTable.scrollLeft : 0;
    const prevAside = container.querySelector('[data-rule-aside]');
    const prevAsideNum = prevAside ? prevAside.getAttribute('data-rule-aside') : '';
    const prevAsideTop = prevAside && prevAsideNum === String(selectedRule?.num ?? '') ? prevAside.scrollTop : 0;
    const scrollHost = container.closest('main.content') || document.scrollingElement || document.documentElement;
    const prevHostTop = scrollHost ? scrollHost.scrollTop : 0;

    container.innerHTML = `
      <div class="card" style="margin-bottom:12px;padding:12px 14px;">
        <div style="display:flex;align-items:center;gap:10px;flex-wrap:wrap;">
          <span class="badge ${st.cls}" style="font-size:11.5px;padding:3px 8px;">${esc(st.text)}</span>
          ${
            !isWin && data.ufw_installed
              ? `<button type="button" class="btn sm ${data.active ? 'danger' : 'primary'}" data-toggle-req ${!canMutate ? 'disabled' : ''} title="${esc(lockReason || (data.active ? 'Disable UFW firewall' : 'Enable UFW firewall'))}">
                  ${busy ? 'Working…' : data.active ? 'Disable UFW' : 'Enable UFW'}
                </button>`
              : ''
          }
          ${
            !isWin && data.ufw_installed
              ? `<div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap;padding-left:6px;border-left:1px solid var(--border);">
                  <label style="font-size:11.5px;color:var(--text-muted);display:inline-flex;align-items:center;gap:5px;">
                    In
                    <select class="select" data-def-in style="width:auto;padding:3px 7px;font-size:12px;" ${!canMutate ? 'disabled' : ''} title="${esc(lockReason || 'Default incoming policy')}">
                      ${defaultOptions(draftIncoming)}
                    </select>
                  </label>
                  <label style="font-size:11.5px;color:var(--text-muted);display:inline-flex;align-items:center;gap:5px;">
                    Out
                    <select class="select" data-def-out style="width:auto;padding:3px 7px;font-size:12px;" ${!canMutate ? 'disabled' : ''} title="${esc(lockReason || 'Default outgoing policy')}">
                      ${defaultOptions(draftOutgoing)}
                    </select>
                  </label>
                  <button type="button" class="btn sm" data-apply-default ${(!canMutate || (!hasPolicyChange && curIn && curOut)) ? 'disabled' : ''} title="${esc(lockReason || 'Apply default UFW policies')}">Apply</button>
                </div>`
              : ''
          }
          <span class="badge ${f2b.cls}" title="${esc(f2b.title)}">${esc(f2b.text)}</span>
          ${!isAdmin ? '<span class="badge warn">Admin required</span>' : ''}
          <div style="display:flex;align-items:center;gap:8px;margin-left:auto;">
            <button type="button" class="btn sm" data-refresh ${busy ? 'disabled' : ''}>Refresh</button>
            <span class="badge mono">${esc(data.source)} · pid ${esc(data.pid)}</span>
          </div>
        </div>
        ${
          lockReason && isAdmin
            ? `<div style="margin-top:8px;font-size:11.5px;color:var(--text-muted);">Read-only: ${esc(lockReason)}</div>`
            : ''
        }
      </div>

      ${notice ? `<div class="alert ${notice.kind}">${esc(notice.text)}</div>` : ''}

      ${
        pendingToggle !== null
          ? `<div class="alert" style="display:flex;align-items:center;gap:10px;flex-wrap:wrap;border-color:var(--warn);background:var(--warn-soft);">
              <span style="flex:1;min-width:240px;">
                ${
                  pendingToggle
                    ? '<strong>Enable UFW?</strong> Make sure SSH port <code class="mono">22/tcp</code> (and your management port) is allowed first so you are not locked out.'
                    : '<strong>Disable UFW?</strong> Host firewall filtering will be turned off until re-enabled (ensure SSH port <code class="mono">22/tcp</code> stays protected if re-enabling later).'
                }
              </span>
              <button type="button" class="btn sm ${pendingToggle ? 'primary' : 'danger'}" data-confirm-toggle ${busy ? 'disabled' : ''}>
                ${pendingToggle ? 'Confirm Enable' : 'Confirm Disable'}
              </button>
              <button type="button" class="btn sm" data-cancel-toggle ${busy ? 'disabled' : ''}>Cancel</button>
            </div>`
          : ''
      }

      ${
        pendingDelete
          ? `<div class="alert" style="display:flex;align-items:center;gap:10px;flex-wrap:wrap;border-color:var(--err);background:var(--err-soft);">
              <span style="flex:1;min-width:240px;">
                Delete rule <code class="mono">#${esc(pendingDelete.num)}</code>
                (<code class="mono">${esc(pendingDelete.to)} ${esc(pendingDelete.action)} ${esc(pendingDelete.from)}</code>)?
                ${isSshRule(pendingDelete) ? ' <strong>Warning: this looks like an SSH rule — deleting it may lock you out!</strong>' : ''}
              </span>
              <button type="button" class="btn sm danger" data-confirm-del ${busy ? 'disabled' : ''}>Confirm Delete</button>
              <button type="button" class="btn sm" data-cancel-del ${busy ? 'disabled' : ''}>Cancel</button>
            </div>`
          : ''
      }

      <div class="toolbar" role="tablist" aria-label="Firewall views" style="margin-bottom:10px;">
        <button type="button" role="tab" aria-selected="${tab === 'rules'}" class="pill ${tab === 'rules' ? 'active' : ''}" data-tab="rules">
          Rules (${rules.length})
        </button>
        ${
          !isWin
            ? `<button type="button" role="tab" aria-selected="${tab === 'raw'}" class="pill ${tab === 'raw' ? 'active' : ''}" data-tab="raw">
                Raw Ruleset (${esc(rawLabel)})
              </button>`
            : ''
        }
      </div>

      ${
        tab === 'raw' && !isWin
          ? `<div class="card">
              <div class="card-head">
                <span class="card-label">Raw Ruleset (${esc(rawLabel)})</span>
                <button type="button" class="btn sm" data-copy-raw ${rawText ? '' : 'disabled'}>Copy</button>
              </div>
              ${
                rawText
                  ? `<pre class="mono" style="margin:0;max-height:calc(100vh - 280px);overflow:auto;font-size:11.5px;line-height:1.5;color:var(--text-muted);background:var(--surface-elev);border:1px solid var(--border);border-radius:var(--radius-sm);padding:10px;white-space:pre;">${esc(rawText)}</pre>`
                  : '<div class="empty mono">No raw ruleset output available.</div>'
              }
            </div>`
          : isWin
            ? `${
                profiles.length
                  ? `<div class="grid grid-3" style="margin-bottom:12px;">${profiles
                      .map(
                        (p) => `
                      <div class="card">
                        <div class="card-head">
                          <span class="card-label">${esc(p.Name)}</span>
                          <span class="badge ${p.Enabled ? 'ok' : 'err'}">${p.Enabled ? 'enabled' : 'disabled'}</span>
                        </div>
                        <div class="mono" style="font-size:12px;color:var(--text-muted);">In: ${esc(p.DefaultInboundAction)} · Out: ${esc(p.DefaultOutboundAction)}</div>
                      </div>`,
                      )
                      .join('')}</div>`
                  : ''
              }
              <div class="card">
                <div class="card-head">
                  <span class="card-label">Enabled Inbound Rules (top 80)</span>
                  <span class="badge mono">${rules.length}</span>
                </div>
                <div class="table-wrap" style="max-height:calc(100vh - 300px);overflow-y:auto;">
                  <table>
                    <thead>
                      <tr>
                        <th>Rule</th>
                        <th style="width:84px;">Action</th>
                        <th style="width:90px;">Proto</th>
                        <th style="width:96px;">Local Port</th>
                        <th style="width:140px;">Remote IP</th>
                        <th style="width:170px;">Profile</th>
                      </tr>
                    </thead>
                    <tbody>
                      ${
                        rules.length
                          ? rules
                              .map(
                                (r) => `<tr>
                                  <td class="mono">${esc(r.DisplayName)}</td>
                                  <td><span class="badge ${actionBadgeClass(r.Action)}">${esc(r.Action)}</span></td>
                                  <td class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(r.Protocol || 'Any')}</td>
                                  <td class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(r.LocalPort || 'Any')}</td>
                                  <td class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(r.RemoteIP || 'Any')}</td>
                                  <td class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(r.Profile)}</td>
                                </tr>`,
                              )
                              .join('')
                          : '<tr><td colspan="6" class="empty">No enabled inbound rules returned by netsh.</td></tr>'
                      }
                    </tbody>
                  </table>
                </div>
              </div>`
            : `
              <div class="card" style="margin-bottom:12px;">
                <div class="card-head">
                  <span class="card-label">Add Rule</span>
                  ${!isAdmin ? '<span class="badge warn">Admin required</span>' : lockReason ? `<span class="badge">${esc(lockReason)}</span>` : '<span class="badge ok">UFW via helper</span>'}
                </div>
                <div class="pill-row" style="margin-bottom:10px;">
                  <span style="font-size:11px;color:var(--text-muted);text-transform:uppercase;letter-spacing:0.05em;">Quick Presets:</span>
                  ${PRESETS.map(
                    (p, idx) =>
                      `<button type="button" class="pill" data-preset="${idx}" ${!canMutate ? 'disabled' : ''} title="Fill ${esc(p.port)}/${esc(p.proto)} (${esc(p.comment)})">${esc(p.label)}</button>`,
                  ).join('')}
                </div>
                <form data-add-form style="display:flex;flex-wrap:wrap;gap:8px;align-items:flex-end;">
                  <div style="flex:0 0 118px;">
                    <label for="fh-fw-port" style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:4px;">Port / Range</label>
                    <input id="fh-fw-port" class="input mono" data-f-port maxlength="11" placeholder="22 or 8000:8010" value="${esc(form.port)}" ${!canMutate ? 'disabled' : ''} required />
                  </div>
                  <div style="flex:0 0 88px;">
                    <label for="fh-fw-proto" style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:4px;">Proto</label>
                    <select id="fh-fw-proto" class="select" data-f-proto ${!canMutate ? 'disabled' : ''}>
                      <option value="tcp" ${form.proto === 'tcp' ? 'selected' : ''}>tcp</option>
                      <option value="udp" ${form.proto === 'udp' ? 'selected' : ''}>udp</option>
                      <option value="any" ${form.proto === 'any' ? 'selected' : ''}>any</option>
                    </select>
                  </div>
                  <div style="flex:0 0 96px;">
                    <label for="fh-fw-action" style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:4px;">Action</label>
                    <select id="fh-fw-action" class="select" data-f-action ${!canMutate ? 'disabled' : ''}>
                      <option value="allow" ${form.action === 'allow' ? 'selected' : ''}>allow</option>
                      <option value="deny" ${form.action === 'deny' ? 'selected' : ''}>deny</option>
                      <option value="reject" ${form.action === 'reject' ? 'selected' : ''}>reject</option>
                      <option value="limit" ${form.action === 'limit' ? 'selected' : ''}>limit</option>
                    </select>
                  </div>
                  <div style="flex:1 1 150px;">
                    <label for="fh-fw-from" style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:4px;">Source IP / CIDR</label>
                    <input id="fh-fw-from" class="input mono" data-f-from placeholder="Any" value="${esc(form.from)}" ${!canMutate ? 'disabled' : ''} />
                  </div>
                  <div style="flex:1 1 150px;">
                    <label for="fh-fw-comment" style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:4px;">Comment</label>
                    <input id="fh-fw-comment" class="input" data-f-comment maxlength="64" placeholder="Optional note" value="${esc(form.comment)}" ${!canMutate ? 'disabled' : ''} />
                  </div>
                  <button type="submit" class="btn primary sm" style="height:33px;" ${!canMutate ? 'disabled' : ''}>
                    ${busy ? 'Working…' : 'Add Rule'}
                  </button>
                </form>
              </div>

              <style>
                @media (max-width: 980px) {
                  .fh-fw-split {
                    grid-template-columns: minmax(0, 1fr) !important;
                  }
                }
              </style>
              <div class="fh-fw-split" style="display:grid;gap:12px;grid-template-columns:${selectedRule ? 'minmax(0,1fr) 360px' : 'minmax(0,1fr)'};align-items:start;">
                <div class="card" style="min-width:0;">
                  <div class="card-head">
                    <span class="card-label">UFW Rules</span>
                    <span class="badge mono">${rules.length}</span>
                  </div>
                  <div class="table-wrap" data-rules-scroll style="max-height:calc(100vh - 300px);overflow:auto;">
                    <table>
                      <thead>
                        <tr>
                          <th style="width:46px;">#</th>
                          <th>To / Port</th>
                          <th style="width:102px;">Action</th>
                          <th>From</th>
                          <th style="width:48px;">v6</th>
                          <th>Comment</th>
                          <th style="width:74px;">Delete</th>
                        </tr>
                      </thead>
                      <tbody>
                        ${
                          rules.length
                            ? rules
                                .map(
                                  (r) => `<tr data-rule-row="${esc(r.num)}" style="cursor:pointer;${selectedRule?.num === r.num ? 'background:var(--accent-soft, rgba(224,122,63,0.12));' : ''}" title="Click to inspect which process is listening on this port">
                                    <td class="mono" style="color:var(--text-muted);">${esc(r.num)}</td>
                                    <td class="mono">${esc(r.to)}</td>
                                    <td><span class="badge ${actionBadgeClass(r.action)}">${esc(r.action || '—')}</span></td>
                                    <td class="mono">${esc(r.from || 'Anywhere')}</td>
                                    <td>${r.v6 ? '<span class="badge info">v6</span>' : '<span style="color:var(--text-dim);">—</span>'}</td>
                                    <td style="font-size:12px;color:var(--text-muted);">${esc(r.comment || '')}</td>
                                    <td>
                                      <button type="button" class="btn danger sm" data-del-num="${esc(r.num)}" ${!canMutate ? 'disabled' : ''} title="${esc(lockReason || `Delete rule #${r.num}`)}">Delete</button>
                                    </td>
                                  </tr>`,
                                )
                                .join('')
                            : `<tr><td colspan="7" class="empty">${
                                !data.ufw_installed
                                  ? 'UFW is not installed on this host. Switch to the Raw Ruleset tab to inspect nftables.'
                                  : data.active
                                    ? 'No numbered UFW rules configured.'
                                    : 'UFW is inactive or has no numbered rules.'
                              }</td></tr>`
                        }
                      </tbody>
                    </table>
                  </div>
                </div>
                ${
                  selectedRule
                    ? `<aside class="card" data-rule-aside="${esc(selectedRule.num)}" style="max-height:calc(100vh - 200px);overflow-y:auto;position:sticky;top:0;padding:12px 14px;" aria-label="Firewall rule details">
                        <div class="card-head" style="margin-bottom:8px;">
                          <span class="card-label">Rule Inspector · #${esc(selectedRule.num)}</span>
                          <div style="display:flex;gap:4px;">
                            <button type="button" class="btn ghost sm" data-refresh-port ${portLoading ? 'disabled' : ''} title="Refresh port owners">↻</button>
                            <button type="button" class="btn ghost sm" data-close-port aria-label="Close rule inspector">×</button>
                          </div>
                        </div>
                        <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:10px;">
                          <strong class="mono" style="font-size:14px;word-break:break-all;">${esc(selectedRule.to)}</strong>
                          <span class="badge ${actionBadgeClass(selectedRule.action)}">${esc(selectedRule.action || '—')}</span>
                        </div>
                        <div style="display:grid;grid-template-columns:76px minmax(0,1fr);gap:5px 8px;font-size:11.5px;margin-bottom:12px;" class="mono">
                          <span style="color:var(--text-muted);">From</span>
                          <span style="word-break:break-all;">${esc(selectedRule.from || 'Anywhere')}</span>
                          <span style="color:var(--text-muted);">IPv6</span>
                          <span>${selectedRule.v6 ? 'yes (v6)' : 'no (v4)'}</span>
                          ${selectedRule.comment ? `<span style="color:var(--text-muted);">Comment</span><span style="word-break:break-word;">${esc(selectedRule.comment)}</span>` : ''}
                        </div>
                        <div style="font-size:11px;text-transform:uppercase;letter-spacing:0.05em;color:var(--text-muted);margin-bottom:6px;">Owning Processes</div>
                        ${
                          portLoading && !portInfo
                            ? '<div class="mono" style="font-size:12px;color:var(--text-muted);">Looking up active listening processes…</div>'
                            : portErr
                              ? `<div class="alert err">${esc(portErr)}</div>`
                              : portInfo?.note
                                ? `<div style="font-size:12.5px;color:var(--text-muted);line-height:1.45;">${esc(portInfo.note)}</div>`
                                : portInfo?.warning
                                  ? `<div class="alert warn">${esc(portInfo.warning)}</div>`
                                  : (portInfo?.owners || []).length
                                    ? `<div style="display:flex;flex-direction:column;gap:8px;">
                                        ${portInfo.owners.map((o) => `
                                          <div style="background:var(--surface-elev);border:1px solid var(--border);border-radius:var(--radius-sm);padding:8px 10px;">
                                            <div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap;margin-bottom:4px;">
                                              <span class="badge ok mono">${esc(o.proto)} ${esc(o.addr)}:${esc(o.port)}</span>
                                              <strong class="mono">${esc(o.process || 'unknown')}</strong>
                                            </div>
                                            <div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap;">
                                              ${o.pid ? `<span class="badge mono">PID ${esc(o.pid)}</span>` : ''}
                                              ${o.user ? `<span class="badge mono">${esc(o.user)}</span>` : ''}
                                              ${o.socket_unit ? `<span class="badge mono" title="systemd socket activation">${esc(o.socket_unit)} →</span>` : ''}
                                              ${o.systemd_unit ? `<span class="badge accent mono">${esc(o.systemd_unit)}</span><a class="btn ghost sm" href="#/logs?unit=${encodeURIComponent(o.systemd_unit)}" style="padding:1px 6px;font-size:11px;text-decoration:none;display:inline-flex;align-items:center;height:22px;box-sizing:border-box;" title="Open journald logs for ${esc(o.systemd_unit)}">Logs ↗</a>` : ''}
                                            </div>
                                            ${o.cmdline ? `<pre class="mono" style="margin:6px 0 0;padding:6px 7px;background:var(--bg);border:1px solid var(--border);border-radius:var(--radius-sm);font-size:10.5px;color:var(--text-muted);white-space:pre-wrap;word-break:break-all;max-height:110px;overflow-y:auto;">${esc(o.cmdline)}</pre>` : ''}
                                          </div>
                                        `).join('')}
                                      </div>`
                                    : `<div style="font-size:12.5px;color:var(--text-muted);line-height:1.45;">
                                        No process is currently listening on <code class="mono">${esc(selectedRule.to)}</code>.
                                        ${String(selectedRule.action || '').toUpperCase().startsWith('ALLOW') ? '<br><strong style="color:var(--warn, var(--text));">This allow rule may be unused or the service is stopped.</strong>' : ''}
                                      </div>`
                        }
                      </aside>`
                    : ''
                }
              </div>
            `
      }
    `;

    // Restore scroll positions so inspecting rules near the bottom never jumps back to top.
    const nextTable = container.querySelector('[data-rules-scroll]');
    if (nextTable) {
      nextTable.scrollTop = prevTableTop;
      nextTable.scrollLeft = prevTableLeft;
    }
    const nextAside = container.querySelector('[data-rule-aside]');
    if (nextAside) nextAside.scrollTop = prevAsideTop;
    if (scrollHost && prevHostTop > 0) scrollHost.scrollTop = prevHostTop;

    // Wire controls
    container.querySelector('[data-refresh]')?.addEventListener('click', () => {
      if (!busy) load(false);
    });

    container.querySelectorAll('[data-tab]').forEach((btn) => {
      btn.addEventListener('click', () => {
        tab = btn.getAttribute('data-tab') || 'rules';
        render();
      });
    });

    container.querySelector('[data-toggle-req]')?.addEventListener('click', () => {
      if (!canMutate) return;
      pendingDelete = null;
      pendingToggle = !data.active;
      render();
    });

    container.querySelector('[data-cancel-toggle]')?.addEventListener('click', () => {
      pendingToggle = null;
      render();
    });

    container.querySelector('[data-confirm-toggle]')?.addEventListener('click', runToggle);

    container.querySelector('[data-def-in]')?.addEventListener('change', (e) => {
      draftIncoming = e.target.value;
      render();
    });
    container.querySelector('[data-def-out]')?.addEventListener('change', (e) => {
      draftOutgoing = e.target.value;
      render();
    });
    container.querySelector('[data-apply-default]')?.addEventListener('click', runApplyDefault);

    container.querySelectorAll('[data-preset]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const idx = Number(btn.getAttribute('data-preset'));
        const p = PRESETS[idx];
        if (!p) return;
        form = { port: p.port, proto: p.proto, action: p.action, from: '', comment: p.comment };
        render();
      });
    });

    container.querySelector('[data-f-port]')?.addEventListener('input', (e) => {
      form.port = e.target.value;
    });
    container.querySelector('[data-f-proto]')?.addEventListener('change', (e) => {
      form.proto = e.target.value;
    });
    container.querySelector('[data-f-action]')?.addEventListener('change', (e) => {
      form.action = e.target.value;
    });
    container.querySelector('[data-f-from]')?.addEventListener('input', (e) => {
      form.from = e.target.value;
    });
    container.querySelector('[data-f-comment]')?.addEventListener('input', (e) => {
      form.comment = e.target.value;
    });

    container.querySelector('[data-add-form]')?.addEventListener('submit', (e) => {
      e.preventDefault();
      runAddRule();
    });

    container.querySelectorAll('[data-rule-row]').forEach((row) => {
      row.addEventListener('click', (e) => {
        if (e.target.closest('button')) return;
        const num = Number(row.getAttribute('data-rule-row'));
        const target = rules.find((r) => Number(r.num) === num);
        if (target) inspectRulePort(target);
      });
    });
    container.querySelector('[data-refresh-port]')?.addEventListener('click', () => {
      if (selectedRule && !portLoading) inspectRulePort(selectedRule);
    });
    container.querySelector('[data-close-port]')?.addEventListener('click', () => {
      selectedRule = null;
      portInfo = null;
      portErr = '';
      render();
    });

    container.querySelectorAll('[data-del-num]').forEach((btn) => {
      btn.addEventListener('click', (e) => {
        e.stopPropagation();
        if (!canMutate) return;
        const num = Number(btn.getAttribute('data-del-num'));
        const target = rules.find((r) => Number(r.num) === num);
        if (!target) return;
        pendingToggle = null;
        pendingDelete = target;
        render();
      });
    });

    container.querySelector('[data-cancel-del]')?.addEventListener('click', () => {
      pendingDelete = null;
      render();
    });

    container.querySelector('[data-confirm-del]')?.addEventListener('click', runDeleteRule);

    container.querySelector('[data-copy-raw]')?.addEventListener('click', async () => {
      try {
        await navigator.clipboard.writeText(rawText);
        if (disposed) return;
        notice = { kind: 'ok', text: `Copied ${rawLabel} ruleset to clipboard.` };
      } catch {
        if (disposed) return;
        notice = { kind: 'err', text: 'Clipboard write denied by browser.' };
      }
      render();
    });
  }

  async function inspectRulePort(rule) {
    selectedRule = rule;
    portInfo = null;
    portErr = '';
    portLoading = true;
    render();
    try {
      const to = String(rule.to || '').trim();
      const [pPart, prPart] = to.includes('/') ? to.split('/') : [to, 'any'];
      const res = await ctx.apiFetch(
        `/api/m/firewall/port-info?port=${encodeURIComponent(pPart)}&proto=${encodeURIComponent(prPart || 'any')}`,
      );
      if (disposed || selectedRule?.num !== rule.num) return;
      portInfo = res;
    } catch (e) {
      if (!disposed) portErr = e.message;
    } finally {
      if (!disposed) {
        portLoading = false;
        render();
      }
    }
  }

  async function runToggle() {
    if (busy || pendingToggle === null || !isAdmin) return;
    const enabled = pendingToggle;
    pendingToggle = null;
    busy = true;
    notice = null;
    render();
    try {
      await ctx.apiFetch('/api/m/firewall/toggle', {
        method: 'POST',
        json: { enabled },
      });
      if (disposed) return;
      notice = { kind: 'ok', text: `UFW ${enabled ? 'enabled' : 'disabled'}.` };
      await load(true);
    } catch (e) {
      if (disposed) return;
      notice = { kind: 'err', text: `Failed to ${enabled ? 'enable' : 'disable'} UFW: ${e.message}` };
    } finally {
      busy = false;
      if (!disposed) render();
    }
  }

  async function runApplyDefault() {
    if (busy || !isAdmin || !lastData) return;
    const curIn = lastData.default_incoming || '';
    const curOut = lastData.default_outgoing || '';
    const jobs = [];
    if (draftIncoming !== curIn || !curIn) {
      jobs.push({ direction: 'incoming', action: draftIncoming });
    }
    if (draftOutgoing !== curOut || !curOut) {
      jobs.push({ direction: 'outgoing', action: draftOutgoing });
    }
    if (!jobs.length) return;
    busy = true;
    notice = null;
    render();
    try {
      for (const job of jobs) {
        await ctx.apiFetch('/api/m/firewall/default', {
          method: 'POST',
          json: job,
        });
        if (disposed) return;
      }
      notice = {
        kind: 'ok',
        text: `Updated default polic${jobs.length === 1 ? 'y' : 'ies'}: ${jobs.map((j) => `${j.direction}=${j.action}`).join(', ')}.`,
      };
      await load(true);
    } catch (e) {
      if (disposed) return;
      notice = { kind: 'err', text: `Failed to update default policy: ${e.message}` };
    } finally {
      busy = false;
      if (!disposed) render();
    }
  }

  async function runAddRule() {
    if (busy || !isAdmin) return;
    const port = form.port.trim();
    if (!port) {
      notice = { kind: 'err', text: 'Port or range is required (e.g. 22 or 8000:8010).' };
      render();
      return;
    }
    busy = true;
    notice = null;
    const payload = {
      port,
      proto: form.proto,
      action: form.action,
      from: form.from.trim() || null,
      comment: form.comment.trim() || null,
    };
    render();
    try {
      await ctx.apiFetch('/api/m/firewall/rule', {
        method: 'POST',
        json: payload,
      });
      if (disposed) return;
      notice = {
        kind: 'ok',
        text: `Added rule: ${payload.action.toUpperCase()} ${payload.port}/${payload.proto}${payload.from ? ` from ${payload.from}` : ''}.`,
      };
      form = { port: '', proto: 'tcp', action: 'allow', from: '', comment: '' };
      await load(true);
    } catch (e) {
      if (disposed) return;
      notice = { kind: 'err', text: `Failed to add rule: ${e.message}` };
    } finally {
      busy = false;
      if (!disposed) render();
    }
  }

  async function runDeleteRule() {
    if (busy || !pendingDelete || !isAdmin) return;
    const target = pendingDelete;
    pendingDelete = null;
    busy = true;
    notice = null;
    render();
    try {
      await ctx.apiFetch('/api/m/firewall/rule/delete', {
        method: 'POST',
        json: { rule_num: Number(target.num) },
      });
      if (disposed) return;
      notice = { kind: 'ok', text: `Deleted rule #${target.num} (${target.to}).` };
      await load(true);
    } catch (e) {
      if (disposed) return;
      notice = { kind: 'err', text: `Failed to delete rule #${target.num}: ${e.message}` };
    } finally {
      busy = false;
      if (!disposed) render();
    }
  }

  async function load(keepNotice = false) {
    if (!keepNotice) {
      container.innerHTML = '<div class="empty mono">Inspecting firewall…</div>';
    }
    try {
      const data = await ctx.apiFetch('/api/m/firewall/status');
      if (disposed) return;
      lastData = data;
      draftIncoming = data.default_incoming || 'deny';
      draftOutgoing = data.default_outgoing || 'allow';
      if (!keepNotice) notice = null;
      render();
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) {
        container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
      }
    }
  }

  const onKeyDown = (e) => {
    if (e.key === 'Escape' && selectedRule && !disposed) {
      selectedRule = null;
      portInfo = null;
      portErr = '';
      render();
    }
  };
  window.addEventListener('keydown', onKeyDown);

  load(false);
  return () => {
    disposed = true;
    window.removeEventListener('keydown', onKeyDown);
    container.innerHTML = '';
  };
}
