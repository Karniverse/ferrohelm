export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let lastData = null;
  let preview = null; // { template_id, name, port, filename, target_path, content }

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  function fmtSize(n) {
    const v = Number(n || 0);
    if (v >= 1024) return `${(v / 1024).toFixed(1)} KB`;
    return `${v} B`;
  }

  async function requestPreview(templateId, name, port) {
    err = '';
    notice = '';
    try {
      const payload = { template_id: templateId, name: name || templateId };
      if (port !== '' && port !== undefined && port !== null) {
        const parsed = Number(port);
        if (Number.isFinite(parsed)) payload.port = Math.trunc(parsed);
      }
      preview = await ctx.apiFetch('/api/m/apps/preview', { method: 'POST', json: payload });
      render();
    } catch (ex) {
      err = ex.message;
      render();
    }
  }

  function render() {
    if (disposed || !lastData) return;
    const data = lastData;
    const templates = data.templates || [];
    const existing = data.existing_quadlets || [];
    const helperBadge = data.helper_available
      ? '<span class="badge ok">helper connected</span>'
      : '<span class="badge">helper read-only</span>';

    container.innerHTML = `
      <div class="toolbar">
        <button class="btn sm" data-refresh>Refresh</button>
        <span style="margin-left:auto;display:flex;gap:6px;align-items:center;">
          ${helperBadge}
          <span class="badge ok mono">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}
      ${data.note ? `<div class="alert" style="color:var(--text-muted);">${esc(data.note)}</div>` : ''}

      <div class="card" style="padding:12px;margin-bottom:14px;">
        <div style="display:flex;flex-wrap:wrap;gap:10px;align-items:center;">
          <strong>Podman &amp; Quadlet Runtime (no Docker)</strong>
          <span class="badge ${data.podman?.installed ? 'ok' : ''}">podman: ${data.podman?.installed ? esc(data.podman.version || 'found') : 'missing'}</span>
          <span class="badge ${data.quadlet?.installed ? 'ok' : ''}">quadlet: ${data.quadlet?.installed ? esc(data.quadlet.version || 'found') : 'missing'}</span>
        </div>
      </div>

      <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(250px,1fr));gap:12px;margin-bottom:14px;">
        ${templates.map((t) => `
          <div class="card" style="padding:12px;display:flex;flex-direction:column;gap:6px;">
            <div style="display:flex;justify-content:space-between;align-items:center;gap:6px;">
              <strong>${esc(t.name)}</strong>
              <span class="badge mono">:${esc(t.default_port)}</span>
            </div>
            <div style="font-size:11px;color:var(--text-muted);">${esc(t.category)}</div>
            <div style="font-size:12px;line-height:1.4;">${esc(t.description)}</div>
            <div class="mono" style="font-size:10.5px;color:var(--text-muted);word-break:break-all;">${esc(t.image)}</div>
            <div style="margin-top:auto;padding-top:6px;">
              <button class="btn sm" data-tpl="${esc(t.id)}" data-port="${esc(t.default_port)}">Preview Quadlet</button>
            </div>
          </div>
        `).join('')}
      </div>

      ${preview ? `
        <div class="card" style="padding:12px;margin-bottom:14px;">
          <div class="toolbar" style="margin-bottom:8px;flex-wrap:wrap;gap:8px;">
            <span class="mono" style="font-size:12px;"><strong>${esc(preview.target_path)}</strong></span>
            <label style="font-size:11.5px;display:flex;align-items:center;gap:4px;">
              Name
              <input data-pv-name class="mono" value="${esc(preview.name)}" style="width:140px;padding:3px 6px;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:4px;" />
            </label>
            <label style="font-size:11.5px;display:flex;align-items:center;gap:4px;">
              Port
              <input data-pv-port type="number" min="1" max="65535" class="mono" value="${esc(preview.port)}" style="width:82px;padding:3px 6px;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:4px;" />
            </label>
            <button class="btn sm" data-pv-rerender>Re-render</button>
            <span style="margin-left:auto;display:flex;gap:6px;">
              <button class="btn primary sm" data-pv-deploy ${data.helper_available ? '' : 'disabled title="Requires ferrohelm-helper"'}>Deploy to /etc/containers/systemd/</button>
              <button class="btn sm" data-pv-close>Close</button>
            </span>
          </div>
          <textarea data-pv-text class="mono" spellcheck="false" style="width:100%;min-height:260px;resize:vertical;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:6px;padding:10px;font-size:12px;line-height:1.45;"></textarea>
          <div style="font-size:11px;color:var(--text-muted);margin-top:6px;">
            Deploys atomically via <code>ferrohelm-helper</code> and verifies with <code>quadlet --dryrun</code> (auto-rollback on error).
          </div>
        </div>
      ` : ''}

      <div class="card" style="padding:12px;">
        <strong style="display:block;margin-bottom:8px;">Existing Quadlet Units</strong>
        <div class="table-wrap"><table>
          <thead><tr><th>Scope</th><th>Unit File</th><th>Path</th><th>Size</th></tr></thead>
          <tbody>
            ${existing.length ? existing.map((q) => `<tr>
              <td><span class="badge">${esc(q.scope)}</span></td>
              <td class="mono">${esc(q.name)}</td>
              <td class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(q.path)}</td>
              <td class="mono">${esc(fmtSize(q.size))}</td>
            </tr>`).join('') : '<tr><td colspan="4" class="empty">No Quadlet unit files found in /etc/containers/systemd/ or ~/.config/containers/systemd/.</td></tr>'}
          </tbody>
        </table></div>
      </div>
    `;

    const ta = container.querySelector('[data-pv-text]');
    if (ta && preview) {
      ta.value = preview.content;
      ta.addEventListener('input', () => { preview.content = ta.value; });
    }
    const nameIn = container.querySelector('[data-pv-name]');
    const portIn = container.querySelector('[data-pv-port]');

    container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; load(); });
    container.querySelectorAll('[data-tpl]').forEach((b) => {
      b.addEventListener('click', () => requestPreview(b.dataset.tpl, b.dataset.tpl, b.dataset.port));
    });
    container.querySelector('[data-pv-rerender]')?.addEventListener('click', () => {
      if (!preview) return;
      requestPreview(preview.template_id, nameIn?.value?.trim() || preview.name, portIn?.value);
    });
    container.querySelector('[data-pv-close]')?.addEventListener('click', () => { preview = null; render(); });
    container.querySelector('[data-pv-deploy]')?.addEventListener('click', async () => {
      if (!preview) return;
      err = ''; notice = '';
      const unitName = nameIn?.value?.trim() || preview.name;
      try {
        const res = await ctx.apiFetch('/api/m/apps/deploy', {
          method: 'POST',
          json: { name: unitName, content: preview.content },
        });
        notice = `Deployed ${res.path}${res.backup ? ` (backup: ${res.backup})` : ''} after Quadlet dry-run validation.`;
        load();
      } catch (ex) {
        err = ex.message;
        render();
      }
    });
  }

  async function load() {
    try {
      lastData = await ctx.apiFetch('/api/m/apps/overview');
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
