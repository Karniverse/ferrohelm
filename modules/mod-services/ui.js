// Zero-build native ES module UI chunk for FerroHelm `mod-services`.
// Loaded lazily via dynamic import('/m/services/ui.js') only when opened.

export function mount(container, ctx) {
  let services = [];
  let source = '';
  let pid = null;
  let query = '';
  let stateFilter = 'all';
  let error = '';
  let notice = '';
  let disposed = false;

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

  function filtered() {
    const q = query.trim().toLowerCase();
    return services.filter((s) => {
      if (stateFilter === 'active' && s.state !== 'active') return false;
      if (stateFilter === 'inactive' && s.state === 'active') return false;
      if (!q) return true;
      return (
        s.name.toLowerCase().includes(q) ||
        (s.display_name || '').toLowerCase().includes(q)
      );
    });
  }

  function render() {
    if (disposed) return;
    const rows = filtered();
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
      <div class="table-wrap" style="max-height: calc(100vh - 170px); overflow-y: auto;">
        <table>
          <thead>
            <tr>
              <th>Service</th>
              <th>Description</th>
              <th style="width: 100px;">State</th>
              <th style="width: 105px;">Start</th>
              <th style="width: 195px;">Control</th>
            </tr>
          </thead>
          <tbody>
            ${
              rows.length === 0
                ? '<tr><td colspan="5" class="empty">No matching services.</td></tr>'
                : rows
                    .slice(0, 250)
                    .map(
                      (s) => `
                <tr>
                  <td class="mono">${esc(s.name)}</td>
                  <td style="color: var(--text-muted); font-size: 12px;">${esc(s.display_name)}</td>
                  <td><span class="badge ${tone(s.state)}">${esc(s.sub_state || s.state)}</span></td>
                  <td class="mono" style="font-size: 11.5px; color: var(--text-muted);">${esc(s.start_type)}</td>
                  <td style="display: flex; gap: 5px;">
                    ${
                      s.state === 'active'
                        ? `<button class="btn sm" data-act="restart" data-name="${esc(s.name)}">Restart</button>
                           <button class="btn danger sm" data-act="stop" data-name="${esc(s.name)}">Stop</button>`
                        : `<button class="btn primary sm" data-act="start" data-name="${esc(s.name)}">Start</button>`
                    }
                  </td>
                </tr>`,
                    )
                    .join('')
            }
          </tbody>
        </table>
      </div>
    `;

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
    container.querySelectorAll('[data-act]').forEach((btn) => {
      btn.addEventListener('click', () => runAction(btn.dataset.name, btn.dataset.act));
    });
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
    if (!confirm(`${action.toUpperCase()} service "${name}"?`)) return;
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

  container.innerHTML = '<div class="empty mono">Spawning mod-services on demand…</div>';
  load();

  return () => {
    disposed = true;
    container.innerHTML = '';
  };
}
