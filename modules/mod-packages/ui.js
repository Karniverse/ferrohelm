export function mount(container, ctx) {
  let disposed = false;
  let query = '';
  let busy = false;
  let notice = null; // { kind: 'ok'|'err', text, log? }
  let pendingUpgrade = null; // { label, body }
  let lastData = null;
  const esc = (s) => String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

  function render() {
    if (disposed || !lastData) return;
    const data = lastData;
    const pkgs = data.packages || [];
    const upg = data.upgradable || [];
    const helperOk = Boolean(data.helper_available);

    container.innerHTML = `
      <div class="toolbar">
        <input class="input" data-q placeholder="Search installed packages…" value="${esc(query)}" style="max-width:260px;" />
        <button class="btn sm" data-go ${busy ? 'disabled' : ''}>Search</button>
        <button class="btn sm" data-update ${(!helperOk || busy) ? 'disabled' : ''} title="${helperOk ? 'Refresh package index via ferrohelm-helper' : esc(data.helper_detail || 'Helper offline')}">
          ${busy ? 'Working…' : 'Check Updates'}
        </button>
        ${upg.length ? `<button class="btn sm primary" data-upg-all ${(!helperOk || busy) ? 'disabled' : ''} title="${helperOk ? 'Upgrade all upgradable packages via ferrohelm-helper' : esc(data.helper_detail || 'Helper offline')}">Upgrade All (${upg.length})</button>` : ''}
        <span class="badge ${helperOk ? 'ok' : 'warn'} mono" style="margin-left:auto;" title="${esc(data.helper_detail || '')}">
          ${esc(data.source)} · ${esc(data.total_matched)} matched · ${helperOk ? 'helper ok' : 'read-only'}
        </span>
      </div>
      ${notice ? `<div class="alert ${notice.kind}">
        <div>${esc(notice.text)}</div>
        ${notice.log ? `<pre class="mono" style="margin:8px 0 0;max-height:180px;overflow:auto;font-size:11px;background:var(--surface);border:1px solid var(--border);border-radius:var(--radius-sm);padding:8px;white-space:pre-wrap;">${esc(notice.log)}</pre>` : ''}
      </div>` : ''}
      ${pendingUpgrade ? `<div class="alert" style="display:flex;align-items:center;gap:10px;border-color:var(--warn);background:var(--warn-soft);">
        <span style="flex:1;">Proceed with <strong>${esc(pendingUpgrade.label)}</strong> via <code class="mono">ferrohelm-helper</code>?</span>
        <button class="btn sm primary" data-confirm-upg>Confirm Upgrade</button>
        <button class="btn sm" data-cancel-upg>Cancel</button>
      </div>` : ''}
      ${!helperOk ? `<div class="alert" style="color:var(--warn);background:var(--warn-soft);border-color:rgba(229,169,59,0.35);font-size:12px;">
        Read-only mode: ${esc(data.helper_detail || 'ferrohelm-helper is unavailable')}. Enable/restart <code class="mono">ferrohelm-helper.socket</code> to run updates and upgrades.
      </div>` : ''}
      ${upg.length ? `<div class="card" style="margin-bottom:12px;">
        <div class="card-head"><span class="card-label">Upgradable Packages</span><span class="badge warn mono">${upg.length}</span></div>
        <div class="table-wrap" style="max-height:260px;overflow-y:auto;"><table><thead><tr><th>Package</th><th>Available</th><th>Detail</th><th style="width:92px;">Action</th></tr></thead><tbody>
        ${upg.map((u) => `<tr>
          <td class="mono">${esc(u.name)}</td>
          <td class="mono">${esc(u.available)}</td>
          <td class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(u.detail)}</td>
          <td><button class="btn sm" data-upg-one="${esc(u.name)}" ${(!helperOk || busy) ? 'disabled' : ''}>Upgrade</button></td>
        </tr>`).join('')}
        </tbody></table></div></div>` : ''}
      <div class="card">
        <div class="card-head"><span class="card-label">Installed Packages (first 200)</span><span class="badge mono">pid ${esc(data.pid)}</span></div>
        <div class="table-wrap" style="max-height:calc(100vh - 260px);overflow-y:auto;"><table><thead><tr><th>Name</th><th>Version</th><th>Arch</th></tr></thead><tbody>
          ${pkgs.length ? pkgs.map((p) => `<tr><td class="mono">${esc(p.name)}</td><td class="mono" style="font-size:12px;color:var(--text-muted);">${esc(p.version)}</td><td class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(p.arch)}</td></tr>`).join('') : '<tr><td colspan="3" class="empty">No packages matched.</td></tr>'}
        </tbody></table></div>
      </div>
    `;

    container.querySelector('[data-go]')?.addEventListener('click', () => {
      query = container.querySelector('[data-q]').value;
      load();
    });
    container.querySelector('[data-q]')?.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') {
        query = e.target.value;
        load();
      }
    });
    container.querySelector('[data-update]')?.addEventListener('click', runUpdate);
    container.querySelector('[data-upg-all]')?.addEventListener('click', () => {
      pendingUpgrade = { label: `upgrading all ${upg.length} package(s)`, body: { all: true } };
      render();
    });
    container.querySelectorAll('[data-upg-one]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const name = btn.getAttribute('data-upg-one');
        pendingUpgrade = { label: `upgrading "${name}"`, body: { packages: [name] } };
        render();
      });
    });
    container.querySelector('[data-cancel-upg]')?.addEventListener('click', () => {
      pendingUpgrade = null;
      render();
    });
    container.querySelector('[data-confirm-upg]')?.addEventListener('click', runUpgrade);
  }

  async function runUpdate() {
    busy = true;
    notice = { kind: 'ok', text: 'Refreshing package index (may take up to 30s)…' };
    render();
    try {
      const res = await ctx.apiFetch('/api/m/packages/update', { method: 'POST', json: {} });
      notice = { kind: 'ok', text: `Package index refreshed (${res.manager || 'ok'}).`, log: res.output || '' };
      await load(true);
    } catch (e) {
      notice = { kind: 'err', text: `Update failed: ${e.message}` };
    } finally {
      busy = false;
      render();
    }
  }

  async function runUpgrade() {
    const req = pendingUpgrade;
    if (!req) return;
    pendingUpgrade = null;
    busy = true;
    notice = { kind: 'ok', text: `Running ${req.label} (may take up to 3 minutes)…` };
    render();
    try {
      const res = await ctx.apiFetch('/api/m/packages/upgrade', { method: 'POST', json: req.body });
      notice = { kind: 'ok', text: `Completed ${req.label} (${res.manager || 'ok'}).`, log: res.output || '' };
      await load(true);
    } catch (e) {
      notice = { kind: 'err', text: `Upgrade failed: ${e.message}` };
    } finally {
      busy = false;
      render();
    }
  }

  async function load(keepNotice = false) {
    try {
      const qs = query.trim() ? `?q=${encodeURIComponent(query.trim())}` : '';
      const data = await ctx.apiFetch(`/api/m/packages/overview${qs}`);
      if (disposed) return;
      lastData = data;
      if (!keepNotice && notice?.text?.startsWith('Refreshing package')) notice = null;
      render();
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }

  load();
  return () => {
    disposed = true;
    container.innerHTML = '';
  };
}
