export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let checkRes = null;
  let lastData = null;

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  function fmtTs(ts) {
    if (!ts) return '—';
    return new Date(Number(ts) * 1000).toLocaleTimeString();
  }

  function fmtNext(v) {
    if (v === null || v === undefined || v === '') return '—';
    const n = Number(v);
    if (Number.isFinite(n) && n > 1e12) {
      return new Date(n / 1000).toLocaleString();
    }
    return String(v);
  }

  function render() {
    if (disposed || !lastData) return;
    const data = lastData;
    const tools = data.tools || [];
    const remotes = data.rclone_remotes || [];
    const timers = data.timers || [];
    const runs = data.runs || [];

    container.innerHTML = `
      <div class="toolbar">
        <button class="btn sm" data-refresh>Refresh</button>
        <span class="badge ok mono" style="margin-left:auto;">${esc(data.source)} · pid ${esc(data.pid)}</span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}
      <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(220px,1fr));gap:12px;margin-bottom:14px;">
        ${tools.map((t) => `
          <div class="card" style="padding:12px;">
            <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;">
              <strong>${esc(t.name)}</strong>
              <span class="badge ${t.installed ? 'ok' : ''}">${t.installed ? 'installed' : 'missing'}</span>
            </div>
            <div class="mono" style="font-size:11px;color:var(--text-muted);word-break:break-all;">
              ${t.installed ? esc(t.version || t.binary) : 'Not found on PATH'}
            </div>
            <div style="font-size:11.5px;color:var(--text-muted);margin-top:6px;">${esc(t.detail)}</div>
          </div>
        `).join('')}
      </div>

      <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(300px,1fr));gap:12px;margin-bottom:14px;">
        <div class="card" style="padding:12px;">
          <strong style="display:block;margin-bottom:8px;">rclone Remotes (names only)</strong>
          <div class="table-wrap"><table>
            <thead><tr><th>Remote</th><th>Check</th></tr></thead>
            <tbody>
              ${remotes.length ? remotes.map((r) => `<tr>
                <td class="mono">${esc(r)}</td>
                <td style="display:flex;gap:5px;">
                  <button class="btn sm" data-rclone="ls" data-remote="${esc(r)}">List Dirs</button>
                  <button class="btn sm" data-rclone="size" data-remote="${esc(r)}">Size</button>
                </td>
              </tr>`).join('') : '<tr><td colspan="2" class="empty">No rclone remotes configured (credentials are never read).</td></tr>'}
            </tbody>
          </table></div>
        </div>

        <div class="card" style="padding:12px;">
          <strong style="display:block;margin-bottom:8px;">Scheduled Backup Timers</strong>
          <div class="table-wrap"><table>
            <thead><tr><th>Unit / Task</th><th>Activates / Path</th><th>Next / State</th></tr></thead>
            <tbody>
              ${timers.length ? timers.map((t) => `<tr>
                <td class="mono" style="font-size:11.5px;">${esc(t.unit)}</td>
                <td class="mono" style="font-size:11px;color:var(--text-muted);">${esc(t.activates || '—')}</td>
                <td class="mono" style="font-size:11px;">${esc(fmtNext(t.next))}</td>
              </tr>`).join('') : '<tr><td colspan="3" class="empty">No backup/restic/borg/rclone timers found.</td></tr>'}
            </tbody>
          </table></div>
        </div>
      </div>

      ${checkRes ? `
        <div class="card" style="padding:12px;margin-bottom:14px;">
          <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;">
            <span class="mono" style="font-size:12px;">rclone ${esc(checkRes.action)} ${esc(checkRes.remote)} · ${esc(checkRes.duration_ms)} ms</span>
            <span class="badge ${checkRes.ok ? 'ok' : ''}">${checkRes.ok ? 'OK' : 'ERROR'}</span>
          </div>
          <pre class="mono" style="margin:0;white-space:pre-wrap;font-size:11.5px;max-height:180px;overflow:auto;">${esc(checkRes.output || '(empty)')}</pre>
        </div>
      ` : ''}

      <div class="card" style="padding:12px;">
        <strong style="display:block;margin-bottom:8px;">Recent Checks (in-memory, resets on idle exit)</strong>
        <div class="table-wrap"><table>
          <thead><tr><th>Time</th><th>Tool</th><th>Action</th><th>Target</th><th>Status</th><th>Duration</th></tr></thead>
          <tbody>
            ${runs.length ? runs.map((r) => `<tr>
              <td class="mono">${esc(fmtTs(r.ts))}</td>
              <td class="mono">${esc(r.tool)}</td>
              <td class="mono">${esc(r.action)}</td>
              <td class="mono">${esc(r.target)}</td>
              <td><span class="badge ${r.ok ? 'ok' : ''}">${r.ok ? 'ok' : 'fail'}</span></td>
              <td class="mono">${esc(r.duration_ms)} ms</td>
            </tr>`).join('') : '<tr><td colspan="6" class="empty">No checks run yet.</td></tr>'}
          </tbody>
        </table></div>
      </div>
    `;

    container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; load(); });
    container.querySelectorAll('[data-rclone]').forEach((b) => {
      b.addEventListener('click', async () => {
        err = ''; notice = '';
        const ep = b.dataset.rclone === 'size' ? '/api/m/backups/rclone-size' : '/api/m/backups/rclone-ls';
        try {
          checkRes = await ctx.apiFetch(ep, { method: 'POST', json: { remote: b.dataset.remote } });
          notice = `Checked ${b.dataset.remote} (${b.dataset.rclone}).`;
        } catch (ex) { err = ex.message; }
        load();
      });
    });
  }

  async function load() {
    try {
      lastData = await ctx.apiFetch('/api/m/backups/overview');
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
