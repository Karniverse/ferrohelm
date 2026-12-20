export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let editor = null; // { target, path, content }
  let lastData = null;

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  function render() {
    if (disposed || !lastData) return;
    const data = lastData;
    const isWin = data.source === 'windows-smb';

    container.innerHTML = `
      <div class="toolbar">
        <button class="btn sm" data-refresh>Refresh</button>
        <span style="margin-left:auto;display:flex;gap:6px;align-items:center;">
          ${isWin ? '' : (data.helper_available ? '<span class="badge ok">helper connected</span>' : '<span class="badge">helper read-only</span>')}
          <span class="badge ok mono">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}
      ${isWin ? `
        <div class="table-wrap"><table>
          <thead><tr><th>Name</th><th>Path</th><th>Description</th><th>Users</th></tr></thead>
          <tbody>
            ${(data.smb_shares || []).length ? data.smb_shares.map((s) => `<tr>
              <td class="mono">${esc(s.Name)}</td>
              <td class="mono" style="font-size:12px;">${esc(s.Path)}</td>
              <td style="font-size:12px;color:var(--text-muted);">${esc(s.Description)}</td>
              <td class="mono">${esc(s.CurrentUsers)}</td>
            </tr>`).join('') : '<tr><td colspan="4" class="empty">No SMB shares found.</td></tr>'}
          </tbody>
        </table></div>
      ` : `
        <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(320px,1fr));gap:12px;margin-bottom:14px;">
          <div class="card" style="padding:12px;">
            <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;">
              <strong>Samba (SMB/CIFS)</strong>
              <span class="badge ${data.samba?.active_state === 'active' ? 'ok' : ''}">${esc(data.samba?.installed ? data.samba.active_state : 'not installed')}</span>
            </div>
            <div class="mono" style="font-size:11px;color:var(--text-muted);margin-bottom:8px;">
              ${esc(data.samba?.config_path)} ${data.samba?.config_exists ? '· present' : '· missing'}
            </div>
            <div style="display:flex;gap:6px;margin-bottom:8px;">
              ${data.samba?.config_exists ? '<button class="btn sm" data-edit="samba">Edit smb.conf</button>' : ''}
              ${data.samba?.installed && data.helper_available ? '<button class="btn sm" data-reload="samba">Reload</button>' : ''}
            </div>
            <div class="table-wrap"><table>
              <thead><tr><th>Share</th><th>Path</th><th>RO</th><th>Guest</th></tr></thead>
              <tbody>
                ${(data.samba?.shares || []).length ? data.samba.shares.map((s) => `<tr>
                  <td class="mono">${esc(s.name)}</td>
                  <td class="mono" style="font-size:11.5px;">${esc(s.path)}</td>
                  <td class="mono">${esc(s.read_only || '—')}</td>
                  <td class="mono">${esc(s.guest_ok || '—')}</td>
                </tr>`).join('') : '<tr><td colspan="4" class="empty">No Samba shares configured.</td></tr>'}
              </tbody>
            </table></div>
          </div>

          <div class="card" style="padding:12px;">
            <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;">
              <strong>NFS Exports</strong>
              <span class="badge ${data.nfs?.active_state === 'active' ? 'ok' : ''}">${esc(data.nfs?.installed ? data.nfs.active_state : 'not installed')}</span>
            </div>
            <div class="mono" style="font-size:11px;color:var(--text-muted);margin-bottom:8px;">
              ${esc(data.nfs?.config_path)} ${data.nfs?.config_exists ? '· present' : '· missing'}
            </div>
            <div style="display:flex;gap:6px;margin-bottom:8px;">
              ${data.nfs?.config_exists ? '<button class="btn sm" data-edit="nfs">Edit /etc/exports</button>' : ''}
              ${data.nfs?.installed && data.helper_available ? '<button class="btn sm" data-reload="nfs">Reload</button>' : ''}
            </div>
            <div class="table-wrap"><table>
              <thead><tr><th>Export Path</th><th>Clients &amp; Options</th></tr></thead>
              <tbody>
                ${(data.nfs?.exports || []).length ? data.nfs.exports.map((x) => `<tr>
                  <td class="mono">${esc(x.path)}</td>
                  <td class="mono" style="font-size:11.5px;">${esc(x.clients)}</td>
                </tr>`).join('') : '<tr><td colspan="2" class="empty">No NFS exports configured.</td></tr>'}
              </tbody>
            </table></div>
          </div>
        </div>
        ${editor ? `
          <div class="card" style="padding:12px;">
            <div class="toolbar" style="margin-bottom:8px;">
              <span class="mono" style="font-size:12px;"><strong>${esc(editor.target)}</strong> · ${esc(editor.path)}</span>
              <span style="margin-left:auto;display:flex;gap:6px;">
                <button class="btn primary sm" data-save ${data.helper_available ? '' : 'disabled title="Requires ferrohelm-helper"'}>Save${editor.target === 'samba' ? ' w/ testparm Rollback' : ''}</button>
                <button class="btn sm" data-close>Close</button>
              </span>
            </div>
            <textarea data-text class="mono" spellcheck="false" style="width:100%;min-height:240px;resize:vertical;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:6px;padding:10px;font-size:12px;line-height:1.45;"></textarea>
          </div>
        ` : ''}
      `}
    `;

    const ta = container.querySelector('[data-text]');
    if (ta && editor) {
      ta.value = editor.content;
      ta.addEventListener('input', () => { editor.content = ta.value; });
    }
    container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; load(); });
    container.querySelectorAll('[data-edit]').forEach((b) => {
      b.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          const res = await ctx.apiFetch(`/api/m/shares/config?target=${encodeURIComponent(b.dataset.edit)}`);
          editor = { target: res.target, path: res.path, content: res.content || '' };
          render();
        } catch (ex) { err = ex.message; render(); }
      });
    });
    container.querySelectorAll('[data-reload]').forEach((b) => {
      b.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          await ctx.apiFetch('/api/m/shares/reload', { method: 'POST', json: { target: b.dataset.reload } });
          notice = `Reload requested for ${b.dataset.reload}.`;
        } catch (ex) { err = ex.message; }
        load();
      });
    });
    container.querySelector('[data-close]')?.addEventListener('click', () => { editor = null; render(); });
    container.querySelector('[data-save]')?.addEventListener('click', async () => {
      if (!editor) return;
      err = ''; notice = '';
      try {
        const res = await ctx.apiFetch('/api/m/shares/config', { method: 'POST', json: { target: editor.target, content: editor.content } });
        notice = `Saved ${res.path}${res.backup ? ` (backup: ${res.backup})` : ''}.`;
        load();
      } catch (ex) { err = ex.message; render(); }
    });
  }

  async function load() {
    try {
      lastData = await ctx.apiFetch('/api/m/shares/overview');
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
