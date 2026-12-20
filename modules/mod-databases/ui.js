export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let lastData = null;
  let dbPath = '';
  let inspectedPath = '';
  let tables = [];
  let activeTable = '';
  let preview = null;
  let busy = false;

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  function statusBadgeClass(st) {
    if (st === 'active' || st === 'ready') return 'ok';
    if (st === 'failed') return 'err';
    if (st === 'inactive') return 'warn';
    return '';
  }

  function fmtCell(val) {
    if (val === null || val === undefined) {
      return '<span style="color:var(--text-dim);font-style:italic;">null</span>';
    }
    if (typeof val === 'object') {
      return esc(JSON.stringify(val));
    }
    return esc(val);
  }

  function render() {
    if (disposed || !lastData) return;
    const engines = lastData.engines || [];

    container.innerHTML = `
      <div class="toolbar">
        <button class="btn sm" data-refresh ${busy ? 'disabled' : ''}>Refresh</button>
        <span class="badge ok mono" style="margin-left:auto;">${esc(lastData.source)} · pid ${esc(lastData.pid)}</span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}

      <div class="grid grid-4" style="margin-bottom:14px;">
        ${engines.map((e) => `
          <div class="card">
            <div class="card-head">
              <strong style="font-size:13.5px;">${esc(e.name)}</strong>
              <span class="badge ${e.installed ? 'ok' : ''}">${e.installed ? 'installed' : 'missing'}</span>
            </div>
            <div class="mono" style="font-size:11px;color:var(--text-muted);word-break:break-all;min-height:18px;">
              ${e.installed ? esc(e.version || e.binary) : 'Binary not found'}
            </div>
            <div style="display:flex;align-items:center;justify-content:space-between;gap:6px;margin-top:10px;padding-top:8px;border-top:1px solid var(--border);">
              <span class="mono" style="font-size:10.5px;color:var(--text-dim);">${esc(e.service_unit)}</span>
              <span class="badge ${statusBadgeClass(e.service_status)}">${esc(e.service_status)}</span>
            </div>
            <div style="font-size:11px;color:var(--text-muted);margin-top:6px;">${esc(e.detail)}</div>
          </div>
        `).join('')}
      </div>

      <div class="card" style="margin-bottom:14px;">
        <div class="card-head">
          <span class="card-label">SQLite Read-Only Inspector</span>
          <span style="font-size:11px;color:var(--text-muted);">Regular .db / .sqlite / .sqlite3 files only · symlinks &amp; '..' blocked</span>
        </div>
        <form data-inspect-form style="display:flex;gap:8px;align-items:center;flex-wrap:wrap;">
          <input class="input mono" style="flex:1;min-width:240px;" name="path" placeholder="/var/lib/myapp/data.sqlite3" value="${esc(dbPath)}" required />
          <button type="submit" class="btn primary sm" style="height:34px;" ${busy ? 'disabled' : ''}>Inspect Tables</button>
        </form>

        ${inspectedPath ? `
          <div style="margin-top:12px;">
            <div style="font-size:11.5px;color:var(--text-muted);margin-bottom:6px;">
              Tables &amp; views in <span class="mono">${esc(inspectedPath)}</span> (${tables.length})
            </div>
            ${tables.length ? `
              <div style="display:flex;flex-wrap:wrap;gap:6px;">
                ${tables.map((t) => `
                  <button class="btn sm ${activeTable === t.name ? 'primary' : ''}" data-table="${esc(t.name)}" ${busy ? 'disabled' : ''}>
                    <span class="mono">${esc(t.name)}</span>
                    <span class="badge" style="font-size:9.5px;padding:1px 4px;">${esc(t.type)}</span>
                  </button>
                `).join('')}
              </div>
            ` : '<div class="empty" style="padding:18px;">No tables or views found in this database.</div>'}
          </div>
        ` : ''}
      </div>

      ${preview ? `
        <div class="card">
          <div class="card-head">
            <span class="card-label">Preview: ${esc(preview.table)}</span>
            <span class="badge mono">${(preview.rows || []).length} row(s) (max 25, read-only)</span>
          </div>
          <div class="table-wrap"><table>
            <thead>
              <tr>${(preview.columns || []).length
                ? preview.columns.map((c) => `<th class="mono">${esc(c)}</th>`).join('')
                : '<th>Result</th>'}</tr>
            </thead>
            <tbody>
              ${(preview.rows || []).length
                ? preview.rows.map((row) => `<tr>${preview.columns.map((c) => `<td class="mono" style="font-size:11.5px;max-width:260px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${fmtCell(row[c])}</td>`).join('')}</tr>`).join('')
                : `<tr><td colspan="${Math.max(1, (preview.columns || []).length)}" class="empty">Table is empty.</td></tr>`}
            </tbody>
          </table></div>
        </div>
      ` : ''}
    `;

    container.querySelector('[data-refresh]')?.addEventListener('click', () => {
      err = ''; notice = ''; load();
    });

    const formEl = container.querySelector('[data-inspect-form]');
    const pathInput = formEl?.querySelector('[name="path"]');
    pathInput?.addEventListener('input', () => { dbPath = pathInput.value; });
    formEl?.addEventListener('submit', async (ev) => {
      ev.preventDefault();
      if (busy) return;
      const target = dbPath.trim();
      if (!target) return;
      err = ''; notice = ''; preview = null; activeTable = ''; busy = true; render();
      try {
        const res = await ctx.apiFetch('/api/m/databases/sqlite/inspect', {
          method: 'POST',
          json: { path: target },
        });
        inspectedPath = res.path || target;
        tables = res.tables || [];
        notice = `Found ${tables.length} table(s)/view(s) in ${inspectedPath}.`;
      } catch (ex) {
        inspectedPath = '';
        tables = [];
        err = ex.message;
      }
      busy = false;
      render();
    });

    container.querySelectorAll('[data-table]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        if (busy) return;
        const table = btn.dataset.table;
        err = ''; notice = ''; activeTable = table; busy = true; render();
        try {
          preview = await ctx.apiFetch('/api/m/databases/sqlite/preview', {
            method: 'POST',
            json: { path: inspectedPath, table },
          });
          notice = `Loaded ${(preview.rows || []).length} row(s) from "${table}".`;
        } catch (ex) {
          preview = null;
          err = ex.message;
        }
        busy = false;
        render();
      });
    });
  }

  async function load() {
    try {
      lastData = await ctx.apiFetch('/api/m/databases/overview');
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
