export function mount(container, ctx) {
  let disposed = false;
  const esc = (s) => String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
  const fmtTs = (v) => {
    if (!v || typeof v !== 'number') return String(v || '—');
    return new Date(v / 1000).toLocaleString([], { hour12: false });
  };

  async function load() {
    try {
      const data = await ctx.apiFetch('/api/m/scheduler/overview');
      if (disposed) return;
      const timers = data.timers || [];
      const cron = data.cron || [];
      container.innerHTML = `
        <div class="toolbar">
          <button class="btn sm" data-refresh>Refresh</button>
          <span class="badge ok mono" style="margin-left:auto;">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </div>
        <div class="card" style="margin-bottom:12px;">
          <div class="card-head"><span class="card-label">Timers / Scheduled Tasks</span><span class="badge mono">${timers.length}</span></div>
          <div class="table-wrap" style="max-height:300px;overflow-y:auto;"><table><thead><tr><th>Unit / Task</th><th>Activates / Path</th><th>Next / State</th></tr></thead><tbody>
            ${timers.length ? timers.map((t) => `<tr><td class="mono">${esc(t.unit)}</td><td class="mono" style="font-size:12px;color:var(--text-muted);">${esc(t.activates)}</td><td class="mono" style="font-size:11.5px;">${esc(fmtTs(t.next))}</td></tr>`).join('') : '<tr><td colspan="3" class="empty">No timers reported.</td></tr>'}
          </tbody></table></div>
        </div>
        ${cron.length ? `<div class="card"><div class="card-head"><span class="card-label">Cron Entries</span><span class="badge mono">${cron.length}</span></div>
          <div class="table-wrap"><table><thead><tr><th>Source</th><th>Entry</th></tr></thead><tbody>
          ${cron.map((c) => `<tr><td class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(c.source)}</td><td class="mono" style="font-size:12px;">${esc(c.entry)}</td></tr>`).join('')}
          </tbody></table></div></div>` : ''}
      `;
      container.querySelector('[data-refresh]')?.addEventListener('click', load);
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }
  load();
  return () => { disposed = true; container.innerHTML = ''; };
}
