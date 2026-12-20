export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let checkOut = null;
  let editor = null; // { server, path, content, format }
  let lastData = null;

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  const FERRON_SNIPPET = `// Ferron v2/v3 KDL reverse-proxy template (edit host & upstream before saving)
api.example.com {
  proxy "http://127.0.0.1:8080"
}
`;

  function fmtSize(n) {
    const v = Number(n || 0);
    if (v >= 1024) return `${(v / 1024).toFixed(1)} KB`;
    return `${v} B`;
  }

  function render() {
    if (disposed || !lastData) return;
    const data = lastData;
    const servers = data.servers || [];
    const helperBadge = data.helper_available
      ? '<span class="badge ok">helper connected</span>'
      : '<span class="badge">helper read-only</span>';

    container.innerHTML = `
      <div class="toolbar">
        <button class="btn sm" data-refresh>Refresh</button>
        <button class="btn sm" data-ferron-snippet>New Ferron KDL Snippet</button>
        <span style="margin-left:auto;display:flex;gap:6px;align-items:center;">
          ${helperBadge}
          <span class="badge ok mono">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}
      ${data.note ? `<div class="alert" style="color:var(--text-muted);">${esc(data.note)}</div>` : ''}
      <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(260px,1fr));gap:12px;margin-bottom:14px;">
        ${servers.map((s) => `
          <div class="card" style="padding:12px;">
            <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;margin-bottom:6px;">
              <strong>${esc(s.name)}</strong>
              <span class="badge ${s.active_state === 'active' ? 'ok' : ''}">${esc(s.installed ? s.active_state : 'not installed')}</span>
            </div>
            <div class="mono" style="font-size:11px;color:var(--text-muted);margin-bottom:6px;">
              ${s.binary ? esc(s.binary) : 'Binary not detected'}
              ${s.version ? `<br/>${esc(s.version)}` : ''}
            </div>
            ${s.notes ? `<div style="font-size:11.5px;color:var(--text-muted);margin-bottom:8px;">${esc(s.notes)}</div>` : ''}
            <div style="display:flex;gap:6px;flex-wrap:wrap;margin-bottom:8px;">
              ${s.installed ? `<button class="btn sm" data-validate="${esc(s.id)}" data-mode="validate" data-vpath="${esc(s.configs?.[0]?.path || '')}">Validate</button>` : ''}
              ${s.installed && s.supports_doctor ? `<button class="btn sm" data-validate="${esc(s.id)}" data-mode="doctor" data-vpath="${esc(s.configs?.[0]?.path || '')}">Doctor</button>` : ''}
              ${s.installed && data.helper_available ? `<button class="btn sm" data-reload="${esc(s.id)}">Reload</button>` : ''}
            </div>
            ${(s.configs || []).length
              ? `<div style="display:flex;flex-direction:column;gap:4px;">
                  ${s.configs.map((c) => `
                    <button class="btn sm" style="justify-content:space-between;text-align:left;" data-open="${esc(c.path)}" data-srv="${esc(s.id)}">
                      <span class="mono" style="overflow:hidden;text-overflow:ellipsis;">${esc(c.path)}</span>
                      <span class="mono" style="color:var(--text-muted);font-size:10.5px;">${esc(c.format)} · ${esc(fmtSize(c.size))}</span>
                    </button>
                  `).join('')}
                </div>`
              : `<div style="font-size:11.5px;color:var(--text-muted);">No config files found.</div>`}
          </div>
        `).join('')}
      </div>
      ${checkOut ? `
        <div class="card" style="padding:12px;margin-bottom:14px;">
          <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;">
            <span class="mono" style="font-size:12px;">${esc(checkOut.command)}</span>
            <span class="badge ${checkOut.ok ? 'ok' : ''}">${checkOut.ok ? 'PASS' : 'FAILED'}</span>
          </div>
          <pre class="mono" style="margin:0;white-space:pre-wrap;font-size:11.5px;max-height:180px;overflow:auto;">${esc(checkOut.output || '(no output)')}</pre>
        </div>
      ` : ''}
      ${editor ? `
        <div class="card" style="padding:12px;">
          <div class="toolbar" style="margin-bottom:8px;">
            <span class="mono" style="font-size:12px;"><strong>${esc(editor.server)}</strong> · ${esc(editor.path)}</span>
            <span style="margin-left:auto;display:flex;gap:6px;">
              <button class="btn sm" data-ed-validate>Validate</button>
              ${editor.server === 'ferron' ? '<button class="btn sm" data-ed-doctor>Doctor</button>' : ''}
              <button class="btn primary sm" data-ed-save ${data.helper_available ? '' : 'disabled title="Requires ferrohelm-helper"'}>Save w/ Rollback</button>
              <button class="btn sm" data-ed-close>Close</button>
            </span>
          </div>
          <textarea data-ed-text class="mono" spellcheck="false" style="width:100%;min-height:260px;resize:vertical;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:6px;padding:10px;font-size:12px;line-height:1.45;"></textarea>
          <div style="font-size:11px;color:var(--text-muted);margin-top:6px;">
            Saves write atomically via <code>ferrohelm-helper</code> (.bak backup + validator rollback on failure).
          </div>
        </div>
      ` : ''}
    `;

    const ta = container.querySelector('[data-ed-text]');
    if (ta && editor) {
      ta.value = editor.content;
      ta.addEventListener('input', () => { editor.content = ta.value; });
    }

    container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; load(); });
    container.querySelector('[data-ferron-snippet]')?.addEventListener('click', () => {
      err = ''; notice = 'Loaded unsaved Ferron KDL reverse-proxy template into editor.';
      editor = { server: 'ferron', path: '/etc/ferron.kdl', content: FERRON_SNIPPET, format: 'kdl' };
      render();
    });
    container.querySelectorAll('[data-open]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          const res = await ctx.apiFetch(`/api/m/web-proxy/config?path=${encodeURIComponent(btn.dataset.open)}`);
          editor = { server: res.server || btn.dataset.srv, path: res.path, content: res.content || '', format: res.format || 'text' };
          render();
        } catch (ex) { err = ex.message; render(); }
      });
    });
    container.querySelectorAll('[data-validate]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          checkOut = await ctx.apiFetch('/api/m/web-proxy/validate', {
            method: 'POST',
            json: { server: btn.dataset.validate, mode: btn.dataset.mode, path: btn.dataset.vpath || '' },
          });
        } catch (ex) { err = ex.message; }
        render();
      });
    });
    container.querySelectorAll('[data-reload]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          await ctx.apiFetch('/api/m/web-proxy/reload', { method: 'POST', json: { server: btn.dataset.reload } });
          notice = `Reload requested for ${btn.dataset.reload}.`;
        } catch (ex) { err = ex.message; }
        load();
      });
    });
    container.querySelector('[data-ed-close]')?.addEventListener('click', () => { editor = null; render(); });
    container.querySelector('[data-ed-validate]')?.addEventListener('click', async () => {
      if (!editor) return;
      err = ''; notice = '';
      try {
        checkOut = await ctx.apiFetch('/api/m/web-proxy/validate', {
          method: 'POST',
          json: { server: editor.server, mode: 'validate', path: editor.path },
        });
      } catch (ex) { err = ex.message; }
      render();
    });
    container.querySelector('[data-ed-doctor]')?.addEventListener('click', async () => {
      if (!editor) return;
      err = ''; notice = '';
      try {
        checkOut = await ctx.apiFetch('/api/m/web-proxy/validate', {
          method: 'POST',
          json: { server: 'ferron', mode: 'doctor', path: editor.path },
        });
      } catch (ex) { err = ex.message; }
      render();
    });
    container.querySelector('[data-ed-save]')?.addEventListener('click', async () => {
      if (!editor) return;
      err = ''; notice = '';
      try {
        const res = await ctx.apiFetch('/api/m/web-proxy/config', {
          method: 'POST',
          json: { server: editor.server, path: editor.path, content: editor.content, validate: true },
        });
        notice = `Saved ${res.path}${res.backup ? ` (backup: ${res.backup})` : ''}.`;
        load();
      } catch (ex) { err = ex.message; render(); }
    });
  }

  async function load() {
    try {
      lastData = await ctx.apiFetch('/api/m/web-proxy/overview');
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
