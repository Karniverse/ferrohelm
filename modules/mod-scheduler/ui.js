export function mount(container, ctx) {
  let disposed = false;
  let lastData = null;
  let notice = '';
  let err = '';
  let saving = false;
  let tab = 'timers'; // 'timers' | 'cron'
  let timerEditor = null; // { name, fragment_path, editable_direct, dropin_path, content, dropin_content, mode, read_only }
  let cronEditor = null; // { kind, name, label, has_user_col, content }
  let logPanel = null; // { unit, output }
  let confirmRun = null; // service unit name
  let newCronName = '';
  let openUserCron = '';

  const isAdmin = (ctx?.role || 'viewer') === 'admin';
  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  const fmtTs = (v) => {
    if (!v || typeof v !== 'number') return String(v || '—');
    return new Date(v / 1000).toLocaleString([], { hour12: false });
  };

  const CRON_PRESETS = [
    { label: 'Every 5m', expr: '*/5 * * * *' },
    { label: 'Hourly', expr: '0 * * * *' },
    { label: 'Daily 03:00', expr: '0 3 * * *' },
    { label: 'Weekly Sun', expr: '0 4 * * 0' },
    { label: '@reboot', expr: '@reboot' },
  ];

  function render() {
    if (disposed || !lastData) return;
    const data = lastData;
    const timers = data.timers || [];
    const cronFiles = data.cron_files || [];
    const cronEntries = data.cron || [];
    const isLinux = data.source !== 'windows-task-scheduler';
    const helperOk = Boolean(data.helper_available);

    container.innerHTML = `
      <div class="toolbar">
        <div class="pill-row" role="tablist">
          <button class="pill ${tab === 'timers' ? 'active' : ''}" data-tab="timers">Timers (${timers.length})</button>
          ${isLinux ? `<button class="pill ${tab === 'cron' ? 'active' : ''}" data-tab="cron">Crontabs (${cronFiles.length})</button>` : ''}
        </div>
        <button class="btn sm" data-refresh>Refresh</button>
        <span style="margin-left:auto;display:flex;gap:6px;align-items:center;">
          ${isLinux ? `<span class="badge ${helperOk ? 'ok' : ''}">${helperOk ? 'helper connected' : 'read-only'}</span>` : ''}
          <span class="badge ok mono">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}
      ${confirmRun ? `
        <div class="alert" style="display:flex;align-items:center;gap:10px;flex-wrap:wrap;border-color:var(--warn);background:var(--warn-soft);">
          <span style="flex:1;">Run <code class="mono">${esc(confirmRun)}</code> now via <code class="mono">systemctl start</code>?</span>
          <button class="btn primary sm" data-confirm-run>Confirm Run</button>
          <button class="btn sm" data-cancel-run>Cancel</button>
        </div>` : ''}

      ${tab === 'timers' ? `
        ${timerEditor ? `
          <div class="card" style="margin-bottom:12px;padding:12px;">
            <div class="toolbar" style="margin-bottom:8px;">
              <span class="mono" style="font-size:12px;"><strong>${esc(timerEditor.name)}</strong> · ${esc(timerEditor.mode === 'direct' ? timerEditor.fragment_path : timerEditor.dropin_path)}</span>
              <div class="pill-row">
                <button class="pill ${timerEditor.mode === 'dropin' ? 'active' : ''}" data-ted-mode="dropin">Drop-in Override</button>
                <button class="pill ${timerEditor.mode === 'direct' ? 'active' : ''}" data-ted-mode="direct">${timerEditor.editable_direct ? 'Timer File' : 'View Timer'}</button>
              </div>
              <span style="margin-left:auto;display:flex;gap:6px;">
                ${!timerEditor.read_only && isAdmin && (timerEditor.mode === 'dropin' || timerEditor.editable_direct)
                  ? `<button class="btn primary sm" data-ted-save ${saving ? 'disabled' : ''}>${saving ? 'Saving…' : 'Save & Daemon-Reload'}</button>`
                  : '<span class="badge">read-only</span>'}
                <button class="btn sm" data-ted-close>Close</button>
              </span>
            </div>
            <textarea data-ted-text class="mono" spellcheck="false" ${!timerEditor.read_only && isAdmin && (timerEditor.mode === 'dropin' || timerEditor.editable_direct) ? '' : 'readonly'} style="width:100%;min-height:190px;resize:vertical;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:6px;padding:10px;font-size:12px;line-height:1.45;"></textarea>
            <div style="font-size:11px;color:var(--text-muted);margin-top:6px;">
              Drop-in example: <code>[Timer]</code> → clear <code>OnCalendar=</code> → set new <code>OnCalendar=daily</code>. Writes atomically with <code>.bak</code> &amp; <code>systemd-analyze verify</code> rollback.
            </div>
          </div>` : ''}
        ${logPanel ? `
          <div class="card" style="margin-bottom:12px;padding:12px;">
            <div class="card-head" style="margin-bottom:6px;">
              <span class="card-label">Last Log · ${esc(logPanel.unit)}</span>
              <span style="display:flex;gap:6px;align-items:center;">
                <a class="btn sm" href="/api/logs/download?unit=${encodeURIComponent(logPanel.unit)}&format=txt&limit=1000" download style="text-decoration:none;">Download</a>
                <a class="btn sm" href="#/logs?unit=${encodeURIComponent(logPanel.unit)}" style="text-decoration:none;">Full Logs ↗</a>
                <button class="btn ghost sm" data-log-close>Close</button>
              </span>
            </div>
            <pre class="mono" style="margin:0;max-height:200px;overflow:auto;font-size:11.5px;white-space:pre-wrap;background:var(--bg);border:1px solid var(--border);border-radius:6px;padding:8px;">${esc(logPanel.output || '(no log lines found)')}</pre>
          </div>` : ''}
        <div class="card">
          <div class="card-head"><span class="card-label">Timers / Scheduled Tasks</span><span class="badge mono">${timers.length}</span></div>
          <div class="table-wrap" style="max-height:460px;overflow-y:auto;">
            <table>
              <thead><tr><th>Unit / Task</th><th>Activates / Path</th><th>Next</th>${isLinux ? '<th>Last</th><th style="width:230px;white-space:nowrap;">Actions</th>' : ''}</tr></thead>
              <tbody>
                ${timers.length ? timers.map((t) => `
                  <tr>
                    <td class="mono">${esc(t.unit)}</td>
                    <td class="mono" style="font-size:12px;color:var(--text-muted);">${esc(t.activates || '—')}</td>
                    <td class="mono" style="font-size:11.5px;">${esc(fmtTs(t.next))}</td>
                    ${isLinux ? `
                      <td class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(fmtTs(t.last))}</td>
                      <td style="white-space:nowrap;">
                        <div style="display:flex;gap:4px;flex-wrap:nowrap;align-items:center;">
                          ${t.unit ? `<button class="btn sm" data-ted-open="${esc(t.unit)}">Edit</button>` : ''}
                          ${t.activates && isAdmin && helperOk ? `<button class="btn sm primary" data-run="${esc(t.activates)}">Run Now</button>` : ''}
                          ${t.activates ? `<button class="btn sm" data-log="${esc(t.activates)}">Last Log</button>` : ''}
                        </div>
                      </td>` : ''}
                  </tr>`).join('') : `<tr><td colspan="${isLinux ? 5 : 3}" class="empty">No timers reported.</td></tr>`}
              </tbody>
            </table>
          </div>
        </div>
      ` : `
        <div class="card" style="margin-bottom:12px;padding:12px;">
          <div class="card-head"><span class="card-label">Crontab Files (System, /etc/cron.d/, &amp; Per-User)</span></div>
          <div style="display:flex;gap:8px;flex-wrap:wrap;margin-bottom:10px;align-items:center;">
            <input class="input mono" data-new-crond style="max-width:190px;" placeholder="new-job-name" value="${esc(newCronName)}" />
            <button class="btn sm primary" data-create-crond ${isAdmin && helperOk ? '' : 'disabled title="Requires Admin + ferrohelm-helper"'}>+ New /etc/cron.d/</button>
            <input class="input mono" data-open-user style="max-width:160px;margin-left:auto;" placeholder="username (e.g. root)" value="${esc(openUserCron)}" />
            <button class="btn sm" data-btn-user-cron ${helperOk ? '' : 'disabled'}>Open User Crontab</button>
          </div>
          <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(285px,1fr));gap:8px;">
            ${cronFiles.length ? cronFiles.map((f) => `
              <button class="btn sm" style="justify-content:space-between;text-align:left;padding:8px 10px;gap:8px;" data-cron-open="${esc(f.kind)}::${esc(f.name)}">
                <span class="mono" style="font-size:11.5px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${esc(f.label)}</span>
                <span class="badge mono" style="flex-shrink:0;">${esc(f.entry_count)} job(s)</span>
              </button>`).join('') : '<div style="font-size:12px;color:var(--text-muted);">No crontab files found yet.</div>'}
          </div>
        </div>

        ${cronEditor ? `
          <div class="card" style="margin-bottom:12px;padding:12px;">
            <div class="toolbar" style="margin-bottom:8px;">
              <span class="mono" style="font-size:12px;"><strong>${esc(cronEditor.label)}</strong></span>
              <span class="badge">${cronEditor.has_user_col ? '6 cols + user' : '5 cols (no user)'}</span>
              <span style="margin-left:auto;display:flex;gap:6px;">
                <button class="btn primary sm" data-ced-save ${isAdmin && helperOk && !saving ? '' : 'disabled'}>${saving ? 'Saving…' : 'Save Crontab'}</button>
                <button class="btn sm" data-ced-close>Close</button>
              </span>
            </div>
            <div class="pill-row" style="margin-bottom:8px;">
              <span style="font-size:11px;color:var(--text-muted);">Insert preset:</span>
              ${CRON_PRESETS.map((p, idx) => `<button class="pill" data-cron-preset="${idx}">${esc(p.label)}</button>`).join('')}
            </div>
            <textarea data-ced-text class="mono" spellcheck="false" ${isAdmin && helperOk ? '' : 'readonly'} style="width:100%;min-height:220px;resize:vertical;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:6px;padding:10px;font-size:12px;line-height:1.45;"></textarea>
            <div style="font-size:11px;color:var(--text-muted);margin-top:6px;">
              Format: <code>${cronEditor.has_user_col ? 'min hour dom mon dow user command' : 'min hour dom mon dow command'}</code>. Trailing newline is ensured automatically. User crontabs are validated by <code>crontab -u</code> before applying.
            </div>
          </div>` : ''}

        <div class="card">
          <div class="card-head"><span class="card-label">All Active Cron Entries</span><span class="badge mono">${cronEntries.length}</span></div>
          <div class="table-wrap" style="max-height:300px;overflow-y:auto;">
            <table>
              <thead><tr><th>Source</th><th>Entry</th></tr></thead>
              <tbody>
                ${cronEntries.length ? cronEntries.map((c) => `
                  <tr style="cursor:pointer;" data-cron-open="${esc(c.kind)}::${esc(c.name)}" title="Click to edit this crontab">
                    <td class="mono" style="font-size:11.5px;color:var(--text-muted);white-space:nowrap;">${esc(c.source)}</td>
                    <td class="mono" style="font-size:12px;word-break:break-all;">${esc(c.entry)}</td>
                  </tr>`).join('') : '<tr><td colspan="2" class="empty">No active cron entries.</td></tr>'}
              </tbody>
            </table>
          </div>
        </div>
      `}
    `;

    const tta = container.querySelector('[data-ted-text]');
    if (tta && timerEditor) {
      tta.value = timerEditor.mode === 'dropin' ? timerEditor.dropin_content : timerEditor.content;
      tta.addEventListener('input', () => {
        if (timerEditor.mode === 'dropin') timerEditor.dropin_content = tta.value;
        else timerEditor.content = tta.value;
      });
    }
    const cta = container.querySelector('[data-ced-text]');
    if (cta && cronEditor) {
      cta.value = cronEditor.content;
      cta.addEventListener('input', () => { cronEditor.content = cta.value; });
    }

    container.querySelectorAll('[data-tab]').forEach((b) => {
      b.addEventListener('click', () => { tab = b.dataset.tab; render(); });
    });
    container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; load(); });
    container.querySelectorAll('[data-ted-open]').forEach((b) => {
      b.addEventListener('click', () => openTimer(b.dataset.tedOpen));
    });
    container.querySelectorAll('[data-ted-mode]').forEach((b) => {
      b.addEventListener('click', () => { if (timerEditor) { timerEditor.mode = b.dataset.tedMode; render(); } });
    });
    container.querySelector('[data-ted-close]')?.addEventListener('click', () => { timerEditor = null; render(); });
    container.querySelector('[data-ted-save]')?.addEventListener('click', saveTimer);
    container.querySelectorAll('[data-run]').forEach((b) => {
      b.addEventListener('click', () => { confirmRun = b.dataset.run; render(); });
    });
    container.querySelector('[data-cancel-run]')?.addEventListener('click', () => { confirmRun = null; render(); });
    container.querySelector('[data-confirm-run]')?.addEventListener('click', async () => {
      const unit = confirmRun;
      confirmRun = null;
      err = ''; notice = '';
      try {
        await ctx.apiFetch('/api/m/scheduler/timer/run', { method: 'POST', json: { unit } });
        notice = `Triggered ${unit}.`;
        load();
      } catch (ex) { err = ex.message; render(); }
    });
    container.querySelectorAll('[data-log]').forEach((b) => {
      b.addEventListener('click', async () => {
        err = '';
        try {
          logPanel = await ctx.apiFetch(`/api/m/scheduler/timer/logs?unit=${encodeURIComponent(b.dataset.log)}`);
        } catch (ex) { err = ex.message; }
        render();
      });
    });
    container.querySelector('[data-log-close]')?.addEventListener('click', () => { logPanel = null; render(); });

    container.querySelector('[data-new-crond]')?.addEventListener('input', (e) => { newCronName = e.target.value; });
    container.querySelector('[data-create-crond]')?.addEventListener('click', () => {
      const name = newCronName.trim();
      if (!name) { err = 'Enter a filename for /etc/cron.d/ (letters, digits, _, -).'; render(); return; }
      err = ''; notice = '';
      cronEditor = {
        kind: 'crond',
        name,
        label: `/etc/cron.d/${name}`,
        has_user_col: true,
        content: `# Scheduled job: ${name}\n0 3 * * * root /usr/local/bin/my-job\n`,
      };
      render();
    });
    container.querySelector('[data-open-user]')?.addEventListener('input', (e) => { openUserCron = e.target.value; });
    container.querySelector('[data-btn-user-cron]')?.addEventListener('click', () => {
      const u = openUserCron.trim();
      if (!u) { err = 'Enter a Linux username (e.g. root or ubuntu).'; render(); return; }
      openCron('user', u);
    });
    container.querySelectorAll('[data-cron-open]').forEach((el) => {
      el.addEventListener('click', () => {
        const [kind, name] = el.dataset.cronOpen.split('::');
        if (kind && name) openCron(kind, name);
      });
    });
    container.querySelectorAll('[data-cron-preset]').forEach((b) => {
      b.addEventListener('click', () => {
        if (!cronEditor) return;
        const p = CRON_PRESETS[Number(b.dataset.cronPreset)];
        if (!p) return;
        const sample = cronEditor.has_user_col ? `${p.expr} root /path/to/command` : `${p.expr} /path/to/command`;
        cronEditor.content = `${cronEditor.content.trimEnd()}${cronEditor.content.trim() ? '\n' : ''}${sample}\n`;
        render();
      });
    });
    container.querySelector('[data-ced-close]')?.addEventListener('click', () => { cronEditor = null; render(); });
    container.querySelector('[data-ced-save]')?.addEventListener('click', saveCron);
  }

  async function openTimer(name) {
    err = ''; notice = '';
    try {
      const res = await ctx.apiFetch(`/api/m/scheduler/timer/unit?name=${encodeURIComponent(name)}`);
      if (disposed) return;
      timerEditor = {
        name,
        fragment_path: res.fragment_path || '',
        editable_direct: Boolean(res.editable_direct),
        dropin_path: res.dropin_path || `/etc/systemd/system/${name}.d/override.conf`,
        content: res.content || '',
        dropin_content: res.dropin_content || `# Override for ${name}\n[Timer]\n# OnCalendar=\n# OnCalendar=daily\n`,
        mode: res.editable_direct ? 'direct' : 'dropin',
        read_only: Boolean(res.read_only),
      };
      render();
    } catch (ex) { err = ex.message; render(); }
  }

  async function saveTimer() {
    if (!timerEditor || saving) return;
    saving = true; err = ''; notice = ''; render();
    try {
      const as_dropin = timerEditor.mode === 'dropin';
      const content = as_dropin ? timerEditor.dropin_content : timerEditor.content;
      const res = await ctx.apiFetch('/api/m/scheduler/timer/unit', {
        method: 'POST',
        json: { name: timerEditor.name, content, as_dropin },
      });
      notice = `Saved ${res.path}${res.backup ? ` (backup: ${res.backup})` : ''} and reloaded systemd.`;
      load();
    } catch (ex) { err = ex.message; } finally { saving = false; if (!disposed) render(); }
  }

  async function openCron(kind, name) {
    err = ''; notice = '';
    try {
      const res = await ctx.apiFetch(`/api/m/scheduler/cron/file?kind=${encodeURIComponent(kind)}&name=${encodeURIComponent(name)}`);
      if (disposed) return;
      cronEditor = {
        kind: res.kind,
        name: res.name,
        label: res.label,
        has_user_col: Boolean(res.has_user_col),
        content: res.content || '',
      };
      tab = 'cron';
      render();
    } catch (ex) { err = ex.message; render(); }
  }

  async function saveCron() {
    if (!cronEditor || saving) return;
    saving = true; err = ''; notice = ''; render();
    try {
      const res = await ctx.apiFetch('/api/m/scheduler/cron/file', {
        method: 'POST',
        json: { kind: cronEditor.kind, name: cronEditor.name, content: cronEditor.content },
      });
      notice = `Saved ${res.label || res.path}${res.backup ? ` (backup: ${res.backup})` : ''}.`;
      load();
    } catch (ex) { err = ex.message; } finally { saving = false; if (!disposed) render(); }
  }

  async function load() {
    try {
      lastData = await ctx.apiFetch('/api/m/scheduler/overview');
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
