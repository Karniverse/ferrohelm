export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  const esc = (s) => String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

  async function load() {
    try {
      const data = await ctx.apiFetch('/api/m/containers/overview');
      if (disposed) return;
      const items = data.containers || [];
      container.innerHTML = `
        <div class="toolbar">
          <button class="btn sm" data-refresh>Refresh</button>
          <span class="badge ok mono" style="margin-left:auto;">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </div>
        ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
        ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}
        ${data.note ? `<div class="alert" style="color:var(--text-muted);">${esc(data.note)}</div>` : ''}
        <div class="table-wrap"><table>
          <thead><tr><th>ID</th><th>Name</th><th>Image</th><th>State</th><th>Status</th><th>Control</th></tr></thead>
          <tbody>
            ${items.length ? items.map((c) => `<tr>
              <td class="mono" style="color:var(--text-muted);">${esc(c.id)}</td>
              <td class="mono">${esc(c.name)}</td>
              <td class="mono" style="font-size:12px;">${esc(c.image)}</td>
              <td><span class="badge ${c.state === 'running' ? 'ok' : ''}">${esc(c.state)}</span></td>
              <td style="font-size:12px;color:var(--text-muted);">${esc(c.status)}</td>
              <td style="display:flex;gap:5px;">
                ${c.state === 'running'
                  ? `<button class="btn sm" data-act="restart" data-id="${esc(c.id)}">Restart</button><button class="btn danger sm" data-act="stop" data-id="${esc(c.id)}">Stop</button>`
                  : `<button class="btn primary sm" data-act="start" data-id="${esc(c.id)}">Start</button>`}
              </td>
            </tr>`).join('') : '<tr><td colspan="6" class="empty">No containers found.</td></tr>'}
          </tbody>
        </table></div>
      `;
      container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; load(); });
      container.querySelectorAll('[data-act]').forEach((b) => {
        b.addEventListener('click', async () => {
          err = ''; notice = '';
          try {
            await ctx.apiFetch('/api/m/containers/action', { method: 'POST', json: { id: b.dataset.id, action: b.dataset.act } });
            notice = `Sent "${b.dataset.act}" to ${b.dataset.id}.`;
          } catch (ex) { err = ex.message; }
          load();
        });
      });
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }
  load();
  return () => { disposed = true; container.innerHTML = ''; };
}
