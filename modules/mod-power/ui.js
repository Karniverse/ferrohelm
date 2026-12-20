export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let lastData = null;
  let confirmText = '';

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  const GOV_DESC = {
    performance: 'Locks cores to highest frequency for lowest latency.',
    powersave: 'Prefers lowest frequency / energy-efficient P-states.',
    schedutil: 'Kernel scheduler-driven dynamic frequency scaling.',
    ondemand: 'Ramps clock up quickly on load spikes.',
    conservative: 'Steps frequency up and down gradually.',
    userspace: 'Allows explicit userspace frequency control.',
  };

  function fmtUptime(secs) {
    if (secs === null || secs === undefined) return '';
    const s = Math.floor(Number(secs));
    const d = Math.floor(s / 86400);
    const h = Math.floor((s % 86400) / 3600);
    const m = Math.floor((s % 3600) / 60);
    return `${d}d ${h}h ${m}m`;
  }

  function renderWindows(data) {
    container.innerHTML = `
      <div class="toolbar">
        <button class="btn sm" data-refresh>Refresh</button>
        <span style="margin-left:auto;display:flex;gap:6px;align-items:center;">
          <span class="badge">read-only</span>
          <span class="badge ok mono">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${data.note ? `<div class="alert" style="color:var(--text-muted);">${esc(data.note)}</div>` : ''}
      <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(260px,1fr));gap:12px;">
        <div class="card" style="padding:12px;">
          <div style="font-size:11.5px;color:var(--text-muted);margin-bottom:4px;">Hostname</div>
          <div class="mono" style="font-weight:600;">${esc(data.hostname || 'unknown')}</div>
        </div>
        <div class="card" style="padding:12px;">
          <div style="font-size:11.5px;color:var(--text-muted);margin-bottom:4px;">Active Power Scheme</div>
          <div class="mono" style="font-size:12px;">${esc(data.active_scheme || 'unavailable')}</div>
        </div>
        <div class="card" style="padding:12px;">
          <div style="font-size:11.5px;color:var(--text-muted);margin-bottom:4px;">Last Boot Time</div>
          <div class="mono" style="font-size:12px;">${esc(data.last_boot_time || 'unavailable')}</div>
        </div>
      </div>
    `;
    container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; load(); });
  }

  function render() {
    if (disposed || !lastData) return;
    const data = lastData;
    if (data.source === 'windows-power') {
      renderWindows(data);
      return;
    }

    const gov = data.governor || {};
    const availGovs = gov.available || [];
    const sysctls = data.sysctl || [];
    const watchdogs = data.watchdogs || [];
    const rebootPkgs = data.reboot_packages || [];
    const hostname = data.hostname || '';
    const helperBadge = data.helper_available
      ? '<span class="badge ok">helper connected</span>'
      : '<span class="badge">helper read-only</span>';
    const powerUnlocked = Boolean(data.helper_available && hostname && confirmText.trim() === hostname);

    container.innerHTML = `
      <div class="toolbar">
        <button class="btn sm" data-refresh>Refresh</button>
        ${data.uptime_secs !== undefined && data.uptime_secs !== null
          ? `<span class="badge mono">up ${esc(fmtUptime(data.uptime_secs))}</span>`
          : ''}
        <span style="margin-left:auto;display:flex;gap:6px;align-items:center;">
          ${helperBadge}
          <span class="badge ok mono">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}

      <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(260px,1fr));gap:12px;margin-bottom:14px;">
        <div class="card" style="padding:12px;">
          <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;">
            <strong>Pending Reboot</strong>
            <span class="badge ${data.reboot_required ? '' : 'ok'}">${data.reboot_required ? 'reboot required' : 'clear'}</span>
          </div>
          ${data.reboot_required
            ? `<div style="font-size:11.5px;color:var(--text-muted);">
                ${rebootPkgs.length ? `Triggered by: <span class="mono">${esc(rebootPkgs.join(', '))}</span>` : '/var/run/reboot-required is present.'}
              </div>`
            : '<div style="font-size:11.5px;color:var(--text-muted);">No reboot marker detected at /var/run/reboot-required.</div>'}
        </div>

        <div class="card" style="padding:12px;">
          <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;">
            <strong>Watchdog Devices</strong>
            <span class="badge ${watchdogs.length ? 'ok' : ''}">${esc(watchdogs.length)}</span>
          </div>
          ${watchdogs.length
            ? `<div class="mono" style="font-size:11.5px;">${esc(watchdogs.join(', '))}</div>`
            : '<div style="font-size:11.5px;color:var(--text-muted);">No /dev/watchdog* devices detected.</div>'}
        </div>
      </div>

      <div class="card" style="padding:12px;margin-bottom:14px;">
        <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px;">
          <strong>CPU Scaling Governor</strong>
          <span class="badge ok mono">${esc(gov.current || 'n/a')}${gov.cpu_count ? ` · ${esc(gov.cpu_count)} CPUs` : ''}</span>
        </div>
        ${availGovs.length ? `
          <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(180px,1fr));gap:8px;">
            ${availGovs.map((policy) => {
              const active = policy === gov.current;
              return `
                <div class="card" style="padding:10px;border-color:${active ? 'var(--accent, var(--border))' : 'var(--border)'};display:flex;flex-direction:column;gap:6px;">
                  <div style="display:flex;justify-content:space-between;align-items:center;">
                    <strong class="mono" style="font-size:12px;">${esc(policy)}</strong>
                    ${active ? '<span class="badge ok">active</span>' : ''}
                  </div>
                  <div style="font-size:11px;color:var(--text-muted);flex:1;">${esc(GOV_DESC[policy] || 'CPU frequency scaling policy.')}</div>
                  <button class="btn sm ${active ? '' : 'primary'}" data-gov="${esc(policy)}" ${active || !data.helper_available ? 'disabled' : ''}>${active ? 'Selected' : 'Apply'}</button>
                </div>
              `;
            }).join('')}
          </div>
        ` : '<div class="empty">CPU frequency scaling governors not exposed on this host.</div>'}
      </div>

      <div class="card" style="padding:12px;margin-bottom:14px;">
        <div style="font-weight:600;margin-bottom:8px;">Allowlisted Sysctl Parameters</div>
        <div class="table-wrap"><table>
          <thead><tr><th>Parameter</th><th>Current Value</th><th>New Value</th><th>Action</th></tr></thead>
          <tbody>
            ${sysctls.length ? sysctls.map((row, idx) => `<tr>
              <td class="mono" style="font-size:11.5px;">${esc(row.key)}</td>
              <td class="mono" style="font-size:11.5px;">${row.readable ? esc(row.value) : '<span style="color:var(--text-muted);">n/a</span>'}</td>
              <td>
                <input type="text" class="mono" data-sysctl-input="${esc(idx)}" data-sysctl-key="${esc(row.key)}"
                  style="width:140px;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:4px;padding:3px 6px;font-size:11.5px;"
                  ${row.readable && data.helper_available ? '' : 'disabled'} />
              </td>
              <td>
                <button class="btn sm" data-sysctl-apply="${esc(idx)}" data-sysctl-key="${esc(row.key)}"
                  ${row.readable && data.helper_available ? '' : 'disabled title="Requires ferrohelm-helper"'}>Apply</button>
              </td>
            </tr>`).join('') : '<tr><td colspan="4" class="empty">No sysctl parameters available.</td></tr>'}
          </tbody>
        </table></div>
      </div>

      <div class="card" style="padding:12px;">
        <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;">
          <strong>Guarded Power Actions</strong>
          <span class="badge mono">${esc(hostname || 'unknown host')}</span>
        </div>
        <div style="font-size:12px;color:var(--text-muted);margin-bottom:8px;">
          Type the exact hostname <code class="mono">${esc(hostname || '(unavailable)')}</code> to unlock Reboot and Power Off.
          ${data.helper_available ? '' : ' Requires <code>ferrohelm-helper</code>.'}
        </div>
        <div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center;">
          <input type="text" data-confirm-host class="mono" placeholder="${esc(hostname || 'hostname')}" autocomplete="off" spellcheck="false"
            style="min-width:220px;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:6px;padding:6px 8px;font-size:12px;"
            ${data.helper_available ? '' : 'disabled'} />
          <button class="btn sm" data-power-action="reboot" ${powerUnlocked ? '' : 'disabled'}>Reboot</button>
          <button class="btn sm" data-power-action="poweroff" ${powerUnlocked ? '' : 'disabled'}>Power Off</button>
        </div>
      </div>
    `;

    sysctls.forEach((row, idx) => {
      const inp = container.querySelector(`[data-sysctl-input="${idx}"]`);
      if (inp) inp.value = row.value || '';
    });

    const confirmInput = container.querySelector('[data-confirm-host]');
    const powerBtns = container.querySelectorAll('[data-power-action]');
    const syncPowerBtns = () => {
      const unlocked = Boolean(data.helper_available && hostname && confirmText.trim() === hostname);
      powerBtns.forEach((b) => { b.disabled = !unlocked; });
    };
    if (confirmInput) {
      confirmInput.value = confirmText;
      confirmInput.addEventListener('input', () => {
        confirmText = confirmInput.value;
        syncPowerBtns();
      });
    }

    container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; load(); });
    container.querySelectorAll('[data-gov]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          await ctx.apiFetch('/api/m/power/governor', {
            method: 'POST',
            json: { policy: btn.dataset.gov },
          });
          if (disposed) return;
          notice = `CPU governor set to '${btn.dataset.gov}'.`;
          load();
        } catch (ex) { err = ex.message; render(); }
      });
    });
    container.querySelectorAll('[data-sysctl-apply]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const idx = btn.dataset.sysctlApply;
        const key = btn.dataset.sysctlKey;
        const inp = container.querySelector(`[data-sysctl-input="${idx}"]`);
        const value = inp ? inp.value.trim() : '';
        err = ''; notice = '';
        try {
          await ctx.apiFetch('/api/m/power/sysctl', {
            method: 'POST',
            json: { key, value },
          });
          if (disposed) return;
          notice = `Updated ${key} = ${value}.`;
          load();
        } catch (ex) { err = ex.message; render(); }
      });
    });
    powerBtns.forEach((btn) => {
      btn.addEventListener('click', async () => {
        const action = btn.dataset.powerAction;
        err = ''; notice = '';
        try {
          await ctx.apiFetch('/api/m/power/action', {
            method: 'POST',
            json: { action, confirm_hostname: confirmText.trim() },
          });
          if (disposed) return;
          confirmText = '';
          notice = `Power action '${action}' dispatched to ferrohelm-helper.`;
          render();
        } catch (ex) { err = ex.message; render(); }
      });
    });
  }

  async function load() {
    try {
      lastData = await ctx.apiFetch('/api/m/power/overview');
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
