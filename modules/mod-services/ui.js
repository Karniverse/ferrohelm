// Zero-build native ES module UI chunk for FerroHelm `mod-services`.
// Loaded lazily via dynamic import('/m/services/ui.js') only when opened.

export function mount(container, ctx) {
  let services = [];
  let source = '';
  let pid = null;
  let query = '';
  let stateFilter = 'all';
  let sortKey = 'name'; // 'name' | 'state'
  let sortDir = 1; // 1 = asc, -1 = desc
  let error = '';
  let notice = '';
  let pendingAction = null; // { name, action }
  let editor = null; // { name, fragment_path, editable_direct, dropin_path, content, dropin_content, mode: 'dropin'|'direct', read_only }
  let selectedSvc = null; // service row object
  let inspInfo = null; // { fragment_path, editable_direct, dropin_path, has_dropin, read_only, logs, logs_err }
  let inspLoading = false;
  let saving = false;
  let disposed = false;

  const isAdmin = (ctx?.role || 'viewer') === 'admin';
  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  function tone(state) {
    if (state === 'active') return 'ok';
    if (state === 'failed') return 'err';
    return '';
  }

  function stateRank(s) {
    const sub = (s.sub_state || s.state || '').toLowerCase();
    const st = (s.state || '').toLowerCase();
    if (st === 'failed' || sub === 'failed') return 0;
    if (sub === 'running') return 1;
    if (st === 'active' && sub !== 'exited') return 2;
    if (st === 'activating' || st === 'reloading' || st === 'deactivating') return 3;
    if (sub === 'exited') return 4;
    if (st === 'inactive' || sub === 'dead' || sub === 'stopped') return 5;
    return 6;
  }

  function filtered() {
    const q = query.trim().toLowerCase();
    const list = services.filter((s) => {
      if (stateFilter === 'active' && s.state !== 'active') return false;
      if (stateFilter === 'inactive' && s.state === 'active') return false;
      if (!q) return true;
      return (
        s.name.toLowerCase().includes(q) ||
        (s.display_name || '').toLowerCase().includes(q)
      );
    });
    list.sort((a, b) => {
      if (sortKey === 'state') {
        const ra = stateRank(a);
        const rb = stateRank(b);
        if (ra !== rb) return (ra - rb) * sortDir;
        const sa = (a.sub_state || a.state || '').toLowerCase();
        const sb = (b.sub_state || b.state || '').toLowerCase();
        if (sa !== sb) return sa.localeCompare(sb) * sortDir;
      }
      return (a.name || '').toLowerCase().localeCompare((b.name || '').toLowerCase()) * (sortKey === 'name' ? sortDir : 1);
    });
    return list;
  }

  function sortGlyph(key) {
    if (sortKey !== key) return ' <span style="opacity:0.35;font-size:10px;">⇅</span>';
    return sortDir === 1 ? ' <span style="color:var(--accent);font-size:10px;">▲</span>' : ' <span style="color:var(--accent);font-size:10px;">▼</span>';
  }

  function ariaSort(key) {
    if (sortKey !== key) return 'none';
    return sortDir === 1 ? 'ascending' : 'descending';
  }

  function render() {
    if (disposed) return;
    const prevTable = container.querySelector('[data-svc-scroll]');
    const prevTableTop = prevTable ? prevTable.scrollTop : 0;
    const prevTableLeft = prevTable ? prevTable.scrollLeft : 0;
    const prevAside = container.querySelector('[data-svc-aside]');
    const prevAsideName = prevAside ? prevAside.getAttribute('data-svc-aside') : '';
    const prevAsideTop = prevAside && prevAsideName === String(selectedSvc?.name ?? '') ? prevAside.scrollTop : 0;
    const scrollHost = container.closest('main.content') || document.scrollingElement || document.documentElement;
    const prevHostTop = scrollHost ? scrollHost.scrollTop : 0;

    const rows = filtered();
    const isSystemd = source === 'systemd';
    if (selectedSvc) {
      const fresh = services.find((x) => x.name === selectedSvc.name);
      if (fresh) selectedSvc = fresh;
    }
    container.innerHTML = `
      <div class="toolbar">
        <input class="input" data-q placeholder="Filter services…" value="${esc(query)}" style="max-width: 260px;" />
        <select class="select" data-f style="width: auto;">
          <option value="all" ${stateFilter === 'all' ? 'selected' : ''}>All (${services.length})</option>
          <option value="active" ${stateFilter === 'active' ? 'selected' : ''}>Active (${services.filter((s) => s.state === 'active').length})</option>
          <option value="inactive" ${stateFilter === 'inactive' ? 'selected' : ''}>Inactive</option>
        </select>
        <button class="btn sm" data-refresh>Refresh</button>
        <span class="badge ok mono" style="margin-left: auto;">${esc(source || 'external')}${pid ? ` · pid ${pid}` : ''}</span>
      </div>
      ${error ? `<div class="alert err">${esc(error)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}
      ${
        pendingAction
          ? `<div class="alert" style="display:flex;align-items:center;gap:10px;flex-wrap:wrap;border-color:var(--warn);background:var(--warn-soft);">
              <span style="flex:1;"><strong>${esc(pendingAction.action.toUpperCase())}</strong> service <code class="mono">${esc(pendingAction.name)}</code>?</span>
              <button class="btn ${pendingAction.action === 'stop' ? 'danger' : 'primary'} sm" data-confirm-act>Confirm</button>
              <button class="btn sm" data-cancel-act>Cancel</button>
            </div>`
          : ''
      }
      ${
        editor
          ? `<div class="card" style="margin-bottom:12px;padding:12px;">
              <div class="toolbar" style="margin-bottom:8px;">
                <span class="mono" style="font-size:12px;"><strong>${esc(editor.name)}</strong> · ${esc(editor.mode === 'direct' ? editor.fragment_path : editor.dropin_path)}</span>
                <div class="pill-row" role="group" aria-label="Unit edit mode">
                  <button class="pill ${editor.mode === 'dropin' ? 'active' : ''}" data-ed-mode="dropin" title="Safe override.conf (survives OS package updates)">Drop-in Override</button>
                  <button class="pill ${editor.mode === 'direct' ? 'active' : ''}" data-ed-mode="direct" title="${editor.editable_direct ? 'Edit local unit file under /etc/systemd/system/' : 'View vendor unit file (read-only)'}">${editor.editable_direct ? 'Unit File' : 'View Unit'}</button>
                </div>
                <span style="margin-left:auto;display:flex;gap:6px;flex-wrap:wrap;">
                  ${
                    !editor.read_only && isAdmin && (editor.mode === 'dropin' || editor.editable_direct)
                      ? `<button class="btn primary sm" data-ed-save="0" ${saving ? 'disabled' : ''}>${saving ? 'Saving…' : 'Save & Daemon-Reload'}</button>
                         <button class="btn sm" data-ed-save="1" ${saving ? 'disabled' : ''}>Save &amp; Restart</button>`
                      : '<span class="badge">read-only</span>'
                  }
                  <button class="btn sm" data-ed-close>Close</button>
                </span>
              </div>
              <textarea
                data-ed-text
                class="mono"
                spellcheck="false"
                ${!editor.read_only && isAdmin && (editor.mode === 'dropin' || editor.editable_direct) ? '' : 'readonly'}
                style="width:100%;min-height:220px;resize:vertical;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:6px;padding:10px;font-size:12px;line-height:1.45;"
              ></textarea>
              <div style="font-size:11px;color:var(--text-muted);margin-top:6px;">
                ${
                  editor.mode === 'dropin'
                    ? 'Tip: Drop-in overrides live in <code>/etc/systemd/system/&lt;unit&gt;.d/override.conf</code> and survive package upgrades. Example: <code>[Service]</code> then <code>ExecStart=</code> followed by your new <code>ExecStart=...</code>.'
                    : editor.editable_direct
                      ? 'Edits write atomically via <code>ferrohelm-helper</code> (.bak backup + <code>systemd-analyze verify</code> rollback + <code>daemon-reload</code>).'
                      : 'Vendor unit files under <code>/lib</code> or <code>/usr/lib</code> are read-only here — switch to <strong>Drop-in Override</strong> to customize safely.'
                }
              </div>
            </div>`
          : ''
      }
      <style>
        @media (max-width: 980px) {
          .fh-svc-split {
            grid-template-columns: minmax(0, 1fr) !important;
          }
        }
      </style>
      <div class="fh-svc-split" style="display:grid;gap:12px;grid-template-columns:${selectedSvc ? 'minmax(0,1fr) 360px' : 'minmax(0,1fr)'};align-items:start;">
        <div class="table-wrap" data-svc-scroll style="max-height: calc(100vh - 170px); overflow: auto; min-width: 0;">
          <table>
            <thead>
              <tr>
                <th class="sortable" data-sort="name" aria-sort="${ariaSort('name')}" style="cursor: pointer; user-select: none; white-space: nowrap;" title="Sort by service name">Service${sortGlyph('name')}</th>
                <th class="sortable" data-sort="state" aria-sort="${ariaSort('state')}" style="width: 102px; cursor: pointer; user-select: none; white-space: nowrap;" title="Sort by state (failed → running → exited → dead)">State${sortGlyph('state')}</th>
                <th style="width: 82px;">Start</th>
                <th style="width: ${selectedSvc ? '160px' : '240px'}; white-space: nowrap;">Control</th>
              </tr>
            </thead>
            <tbody>
              ${
                rows.length === 0
                  ? '<tr><td colspan="4" class="empty">No matching services.</td></tr>'
                  : rows
                      .slice(0, 250)
                      .map(
                        (s) => `
                  <tr data-svc-row="${esc(s.name)}" style="cursor:pointer;${selectedSvc?.name === s.name ? 'background:var(--accent-soft, rgba(224,122,63,0.12));' : ''}" title="Click row to inspect unit details and recent logs">
                    <td>
                      <div class="mono" style="word-break: break-word;">${esc(s.name)}</div>
                      ${s.display_name && s.display_name !== s.name ? `<div style="color: var(--text-muted); font-size: 11.5px; margin-top: 2px;">${esc(s.display_name)}</div>` : ''}
                    </td>
                    <td style="white-space: nowrap;"><span class="badge ${tone(s.state)}">${esc(s.sub_state || s.state)}</span></td>
                    <td class="mono" style="font-size: 11.5px; color: var(--text-muted); white-space: nowrap;">${esc(s.start_type)}</td>
                    <td style="white-space: nowrap;">
                      <div style="display: flex; gap: 5px; flex-wrap: nowrap; align-items: center;">
                        ${isSystemd && !selectedSvc ? `<button class="btn sm" data-edit="${esc(s.name)}" title="View or edit systemd unit / drop-in override">Edit</button><a class="btn sm" href="#/logs?unit=${encodeURIComponent(s.name)}" title="Open filtered journald logs" style="text-decoration:none;display:inline-flex;align-items:center;height:25px;box-sizing:border-box;line-height:1;">Logs ↗</a>` : ''}
                        ${
                          s.state === 'active'
                            ? `<button class="btn sm" data-act="restart" data-name="${esc(s.name)}">Restart</button>
                               <button class="btn danger sm" data-act="stop" data-name="${esc(s.name)}">Stop</button>`
                            : `<button class="btn primary sm" data-act="start" data-name="${esc(s.name)}">Start</button>`
                        }
                      </div>
                    </td>
                  </tr>`,
                      )
                      .join('')
              }
            </tbody>
          </table>
        </div>
        ${
          selectedSvc
            ? `<aside class="card" data-svc-aside="${esc(selectedSvc.name)}" style="max-height:calc(100vh - 170px);overflow-y:auto;position:sticky;top:0;padding:12px 14px;" aria-label="Service details">
                <div class="card-head" style="margin-bottom:8px;">
                  <span class="card-label">Service Inspector</span>
                  <div style="display:flex;gap:4px;">
                    <button type="button" class="btn ghost sm" data-insp-refresh ${inspLoading ? 'disabled' : ''} title="Refresh unit details and logs">↻</button>
                    <button type="button" class="btn ghost sm" data-insp-close aria-label="Close service inspector">×</button>
                  </div>
                </div>
                <div style="display:flex;align-items:flex-start;justify-content:space-between;gap:8px;margin-bottom:6px;">
                  <strong class="mono" style="font-size:13.5px;word-break:break-all;">${esc(selectedSvc.name)}</strong>
                  <span class="badge ${tone(selectedSvc.state)}" style="flex-shrink:0;">${esc(selectedSvc.sub_state || selectedSvc.state)}</span>
                </div>
                ${selectedSvc.display_name && selectedSvc.display_name !== selectedSvc.name ? `<div style="font-size:12px;color:var(--text-muted);margin-bottom:10px;line-height:1.4;">${esc(selectedSvc.display_name)}</div>` : ''}
                <div style="display:flex;gap:5px;flex-wrap:wrap;margin-bottom:12px;">
                  ${isSystemd ? `<button type="button" class="btn primary sm" data-edit="${esc(selectedSvc.name)}">Edit Unit / Drop-in</button>` : ''}
                  ${isSystemd ? `<a class="btn sm" href="#/logs?unit=${encodeURIComponent(selectedSvc.name)}" style="text-decoration:none;">Logs ↗</a>` : ''}
                  ${
                    selectedSvc.state === 'active'
                      ? `<button type="button" class="btn sm" data-act="restart" data-name="${esc(selectedSvc.name)}">Restart</button>
                         <button type="button" class="btn danger sm" data-act="stop" data-name="${esc(selectedSvc.name)}">Stop</button>`
                      : `<button type="button" class="btn sm" data-act="start" data-name="${esc(selectedSvc.name)}">Start</button>`
                  }
                </div>
                <div style="display:grid;grid-template-columns:86px minmax(0,1fr);gap:5px 8px;font-size:11.5px;margin-bottom:12px;" class="mono">
                  <span style="color:var(--text-muted);">Active</span>
                  <span>${esc(selectedSvc.state)}</span>
                  <span style="color:var(--text-muted);">Start Type</span>
                  <span>${esc(selectedSvc.start_type)}</span>
                  ${
                    isSystemd
                      ? `<span style="color:var(--text-muted);">Unit File</span>
                         <span style="word-break:break-all;">${inspInfo?.fragment_path ? esc(inspInfo.fragment_path) : inspLoading ? 'loading…' : '—'}${inspInfo?.fragment_path && !inspInfo.editable_direct ? ' <span class="badge" style="margin-left:3px;">vendor</span>' : ''}</span>
                         <span style="color:var(--text-muted);">Drop-in</span>
                         <span style="word-break:break-all;">${inspInfo ? (inspInfo.has_dropin ? `<span class="badge ok">override active</span>` : 'none') : inspLoading ? 'loading…' : '—'}</span>`
                      : ''
                  }
                </div>
                ${
                  isSystemd
                    ? `<div style="display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:6px;">
                        <span style="font-size:11px;text-transform:uppercase;letter-spacing:0.05em;color:var(--text-muted);">Recent Logs (15)</span>
                        <a class="btn ghost sm" href="/api/logs/download?unit=${encodeURIComponent(selectedSvc.name)}&format=txt&limit=1000" download style="padding:1px 6px;font-size:11px;text-decoration:none;">Download</a>
                      </div>
                      ${
                        inspLoading && !inspInfo
                          ? '<div class="mono" style="font-size:11.5px;color:var(--text-muted);">Loading logs…</div>'
                          : inspInfo?.logs_err
                            ? `<div class="alert err" style="font-size:11.5px;">${esc(inspInfo.logs_err)}</div>`
                            : `<pre class="mono" style="margin:0;padding:8px;background:var(--bg);border:1px solid var(--border);border-radius:var(--radius-sm);font-size:10.5px;line-height:1.4;white-space:pre-wrap;word-break:break-word;max-height:240px;overflow-y:auto;">${esc(inspInfo?.logs || '(no recent journald lines)')}</pre>`
                      }`
                    : ''
                }
              </aside>`
            : ''
        }
      </div>
    `;

    const nextTable = container.querySelector('[data-svc-scroll]');
    if (nextTable) {
      nextTable.scrollTop = prevTableTop;
      nextTable.scrollLeft = prevTableLeft;
    }
    const nextAside = container.querySelector('[data-svc-aside]');
    if (nextAside) nextAside.scrollTop = prevAsideTop;
    if (scrollHost && prevHostTop > 0) scrollHost.scrollTop = prevHostTop;

    const ta = container.querySelector('[data-ed-text]');
    if (ta && editor) {
      ta.value = editor.mode === 'dropin' ? editor.dropin_content : editor.content;
      ta.addEventListener('input', () => {
        if (editor.mode === 'dropin') editor.dropin_content = ta.value;
        else editor.content = ta.value;
      });
    }

    const qEl = container.querySelector('[data-q]');
    if (qEl) {
      qEl.addEventListener('input', (e) => {
        query = e.target.value;
        render();
        const next = container.querySelector('[data-q]');
        if (next) {
          next.focus();
          next.setSelectionRange(query.length, query.length);
        }
      });
    }
    container.querySelector('[data-f]')?.addEventListener('change', (e) => {
      stateFilter = e.target.value;
      render();
    });
    container.querySelector('[data-refresh]')?.addEventListener('click', load);
    container.querySelectorAll('[data-sort]').forEach((th) => {
      th.addEventListener('click', () => {
        const key = th.dataset.sort;
        if (sortKey === key) {
          sortDir = -sortDir;
        } else {
          sortKey = key;
          sortDir = 1;
        }
        render();
      });
    });
    container.querySelectorAll('[data-act]').forEach((btn) => {
      btn.addEventListener('click', () => {
        pendingAction = { name: btn.dataset.name, action: btn.dataset.act };
        render();
      });
    });
    container.querySelector('[data-cancel-act]')?.addEventListener('click', () => {
      pendingAction = null;
      render();
    });
    container.querySelector('[data-confirm-act]')?.addEventListener('click', () => {
      if (pendingAction) {
        const { name, action } = pendingAction;
        pendingAction = null;
        runAction(name, action);
      }
    });
    container.querySelectorAll('[data-svc-row]').forEach((row) => {
      row.addEventListener('click', (e) => {
        if (e.target.closest('button, a')) return;
        const name = row.getAttribute('data-svc-row');
        const target = services.find((x) => x.name === name);
        if (target) inspectService(target);
      });
    });
    container.querySelector('[data-insp-refresh]')?.addEventListener('click', () => {
      if (selectedSvc && !inspLoading) inspectService(selectedSvc);
    });
    container.querySelector('[data-insp-close]')?.addEventListener('click', () => {
      selectedSvc = null;
      inspInfo = null;
      render();
    });
    container.querySelectorAll('[data-edit]').forEach((btn) => {
      btn.addEventListener('click', () => openUnit(btn.dataset.edit));
    });
    container.querySelector('[data-ed-close]')?.addEventListener('click', () => {
      editor = null;
      render();
    });
    container.querySelectorAll('[data-ed-mode]').forEach((btn) => {
      btn.addEventListener('click', () => {
        if (!editor) return;
        editor.mode = btn.dataset.edMode;
        render();
      });
    });
    container.querySelectorAll('[data-ed-save]').forEach((btn) => {
      btn.addEventListener('click', () => saveUnit(btn.dataset.edSave === '1'));
    });
  }

  async function inspectService(svc) {
    selectedSvc = svc;
    inspInfo = null;
    if (source !== 'systemd') {
      inspLoading = false;
      render();
      return;
    }
    inspLoading = true;
    render();
    const [unitRes, logRes] = await Promise.allSettled([
      ctx.apiFetch(`/api/m/services/unit?name=${encodeURIComponent(svc.name)}`),
      ctx.apiFetch(`/api/m/services/logs?unit=${encodeURIComponent(svc.name)}`),
    ]);
    if (disposed || selectedSvc?.name !== svc.name) return;
    const u = unitRes.status === 'fulfilled' ? unitRes.value : null;
    const l = logRes.status === 'fulfilled' ? logRes.value : null;
    inspInfo = {
      fragment_path: u?.fragment_path || '',
      editable_direct: Boolean(u?.editable_direct),
      dropin_path: u?.dropin_path || '',
      has_dropin: Boolean((u?.dropin_content || '').trim()),
      read_only: Boolean(u?.read_only),
      logs: l?.output || '',
      logs_err: logRes.status === 'rejected' ? logRes.reason?.message || 'failed to load logs' : '',
    };
    inspLoading = false;
    render();
  }

  async function openUnit(name) {
    error = '';
    notice = '';
    try {
      const res = await ctx.apiFetch(`/api/m/services/unit?name=${encodeURIComponent(name)}`);
      if (disposed) return;
      const defaultDropin = res.dropin_content || `# Override for ${name}\n[Service]\n# Environment="KEY=value"\n# Restart=on-failure\n`;
      editor = {
        name,
        fragment_path: res.fragment_path || '',
        editable_direct: Boolean(res.editable_direct),
        dropin_path: res.dropin_path || `/etc/systemd/system/${name}.d/override.conf`,
        content: res.content || '',
        dropin_content: defaultDropin,
        mode: res.editable_direct ? 'direct' : 'dropin',
        read_only: Boolean(res.read_only),
      };
      render();
    } catch (e) {
      error = e.message;
      render();
    }
  }

  async function saveUnit(restartAfter) {
    if (!editor || saving) return;
    saving = true;
    error = '';
    notice = '';
    render();
    try {
      const as_dropin = editor.mode === 'dropin';
      const content = as_dropin ? editor.dropin_content : editor.content;
      const res = await ctx.apiFetch('/api/m/services/unit', {
        method: 'POST',
        json: { name: editor.name, content, as_dropin, restart: restartAfter },
      });
      if (disposed) return;
      notice = `Saved ${res.path}${res.backup ? ` (backup: ${res.backup})` : ''}${res.restarted ? ' and restarted service.' : ' and reloaded systemd.'}`;
      if (res.restart_error) error = `Saved, but restart failed: ${res.restart_error}`;
      setTimeout(load, 500);
    } catch (e) {
      if (!disposed) error = e.message;
    } finally {
      saving = false;
      if (!disposed) render();
    }
  }

  async function load() {
    error = '';
    try {
      const data = await ctx.apiFetch('/api/m/services/list');
      services = data.services || [];
      source = data.source || '';
      pid = data.pid || null;
      ctx.onRefreshModules?.();
    } catch (e) {
      error = e.message;
    }
    render();
  }

  async function runAction(name, action) {
    error = '';
    notice = '';
    try {
      await ctx.apiFetch('/api/m/services/action', {
        method: 'POST',
        json: { name, action },
      });
      notice = `Sent "${action}" to ${name}.`;
      setTimeout(load, 500);
    } catch (e) {
      error = e.message;
    }
    render();
  }

  const onKeyDown = (e) => {
    if (e.key === 'Escape' && selectedSvc && !disposed) {
      selectedSvc = null;
      inspInfo = null;
      render();
    }
  };
  window.addEventListener('keydown', onKeyDown);

  container.innerHTML = '<div class="empty mono">Spawning mod-services on demand…</div>';
  load();

  return () => {
    disposed = true;
    window.removeEventListener('keydown', onKeyDown);
    container.innerHTML = '';
  };
}
