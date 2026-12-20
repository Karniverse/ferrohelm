export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let lastData = null;
  let selectedRun = null;
  const draft = {
    id: '',
    name: '',
    description: '',
    argv: '["/usr/bin/uptime"]',
    timeout_secs: '30',
    sha256_hex: '',
    signature_hex: '',
  };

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

  function render() {
    if (disposed || !lastData) return;
    const data = lastData;
    const runbooks = data.runbooks || [];
    const runs = data.recent_runs || [];
    const fps = data.trusted_key_fingerprints || [];
    const activeRun = selectedRun || runs[0] || null;

    container.innerHTML = `
      <div class="toolbar">
        <button class="btn sm" data-refresh>Refresh</button>
        <span style="margin-left:auto;display:flex;gap:6px;align-items:center;">
          <span class="badge ${data.trusted_keys_count > 0 ? 'ok' : ''}">${esc(data.trusted_keys_count)} trusted key(s)</span>
          <span class="badge ok mono">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}

      <div class="card" style="padding:12px;margin-bottom:14px;">
        <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;margin-bottom:4px;">
          <strong>Ed25519 Trust Store</strong>
          <span class="badge ${data.trusted_keys_count > 0 ? 'ok' : ''}">${data.trusted_keys_count > 0 ? 'configured' : 'empty'}</span>
        </div>
        <div style="font-size:12px;color:var(--text-muted);line-height:1.45;">
          Trusted public keys are loaded from <code class="mono">${esc(data.trusted_keys_path)}</code> (JSON array of 64-char hex Ed25519 public keys).
          ${fps.length ? `Loaded: <span class="mono">${fps.map(esc).join(', ')}</span>` : 'No trusted keys configured yet — all runbook registrations and executions will be rejected.'}
        </div>
      </div>

      <div class="card" style="padding:12px;margin-bottom:14px;">
        <strong style="display:block;margin-bottom:8px;">Allowlisted Signed Runbooks</strong>
        <div class="table-wrap"><table>
          <thead><tr><th>ID</th><th>Name</th><th>Argv</th><th>Timeout</th><th>Control</th></tr></thead>
          <tbody>
            ${runbooks.length ? runbooks.map((rb) => `<tr>
              <td class="mono">${esc(rb.id)}</td>
              <td>
                <div>${esc(rb.name)}</div>
                ${rb.description ? `<div style="font-size:11px;color:var(--text-muted);">${esc(rb.description)}</div>` : ''}
              </td>
              <td class="mono" style="font-size:11.5px;word-break:break-all;">${esc(JSON.stringify(rb.argv || []))}</td>
              <td class="mono">${esc(rb.timeout_secs)}s</td>
              <td style="display:flex;gap:5px;">
                <button class="btn primary sm" data-run="${esc(rb.id)}">Run</button>
                <button class="btn danger sm" data-del="${esc(rb.id)}">Delete</button>
              </td>
            </tr>`).join('') : '<tr><td colspan="5" class="empty">No signed runbooks registered.</td></tr>'}
          </tbody>
        </table></div>
      </div>

      ${activeRun ? `
        <div class="card" style="padding:12px;margin-bottom:14px;">
          <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;">
            <span class="mono" style="font-size:12px;">
              <strong>${esc(activeRun.id)}</strong> · ${esc(fmtTs(activeRun.ts))} · exit ${activeRun.exit_code === null || activeRun.exit_code === undefined ? '—' : esc(activeRun.exit_code)} · ${esc(activeRun.duration_ms)} ms
            </span>
            <span class="badge ${activeRun.ok ? 'ok' : ''}">${activeRun.timed_out ? 'TIMEOUT' : (activeRun.ok ? 'OK' : 'FAILED')}</span>
          </div>
          <div style="font-size:11px;color:var(--text-muted);margin-bottom:4px;">stdout</div>
          <pre class="mono" style="margin:0 0 8px 0;white-space:pre-wrap;font-size:11.5px;max-height:160px;overflow:auto;background:var(--bg);padding:8px;border:1px solid var(--border);border-radius:6px;">${esc(activeRun.stdout || '(empty)')}</pre>
          <div style="font-size:11px;color:var(--text-muted);margin-bottom:4px;">stderr</div>
          <pre class="mono" style="margin:0;white-space:pre-wrap;font-size:11.5px;max-height:120px;overflow:auto;background:var(--bg);padding:8px;border:1px solid var(--border);border-radius:6px;">${esc(activeRun.stderr || '(empty)')}</pre>
        </div>
      ` : ''}

      <div class="card" style="padding:12px;margin-bottom:14px;">
        <strong style="display:block;margin-bottom:8px;">Recent Runs (in-memory, resets on idle exit)</strong>
        <div class="table-wrap"><table>
          <thead><tr><th>Time</th><th>Runbook</th><th>Status</th><th>Exit</th><th>Duration</th><th>Output</th></tr></thead>
          <tbody>
            ${runs.length ? runs.map((r, idx) => `<tr>
              <td class="mono">${esc(fmtTs(r.ts))}</td>
              <td class="mono">${esc(r.id)}</td>
              <td><span class="badge ${r.ok ? 'ok' : ''}">${r.timed_out ? 'timeout' : (r.ok ? 'ok' : 'fail')}</span></td>
              <td class="mono">${r.exit_code === null || r.exit_code === undefined ? '—' : esc(r.exit_code)}</td>
              <td class="mono">${esc(r.duration_ms)} ms</td>
              <td><button class="btn sm" data-view-run="${idx}">View</button></td>
            </tr>`).join('') : '<tr><td colspan="6" class="empty">No runs recorded yet.</td></tr>'}
          </tbody>
        </table></div>
      </div>

      <div class="card" style="padding:12px;">
        <strong style="display:block;margin-bottom:6px;">Register Signed Runbook</strong>
        <div style="font-size:12px;color:var(--text-muted);margin-bottom:10px;line-height:1.45;">
          Unsigned runbooks, relative paths, shell metacharacters, and shell interpreters (<code>sh</code>, <code>bash</code>, <code>powershell</code>, <code>cmd</code>, etc.) are strictly rejected.
          Sign the SHA-256 digest of the compact JSON <code>argv</code> array (no spaces) with an Ed25519 key listed in <code>trusted_keys.json</code>.
        </div>
        <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(210px,1fr));gap:8px;margin-bottom:8px;">
          <label style="font-size:11.5px;display:flex;flex-direction:column;gap:3px;">
            ID ([a-z0-9_-]+)
            <input data-f="id" class="mono" placeholder="check-uptime" value="${esc(draft.id)}" style="padding:6px;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:4px;" />
          </label>
          <label style="font-size:11.5px;display:flex;flex-direction:column;gap:3px;">
            Name
            <input data-f="name" placeholder="Check Uptime" value="${esc(draft.name)}" style="padding:6px;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:4px;" />
          </label>
          <label style="font-size:11.5px;display:flex;flex-direction:column;gap:3px;">
            Timeout (secs, 1-300)
            <input data-f="timeout_secs" type="number" min="1" max="300" class="mono" value="${esc(draft.timeout_secs)}" style="padding:6px;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:4px;" />
          </label>
        </div>
        <label style="font-size:11.5px;display:flex;flex-direction:column;gap:3px;margin-bottom:8px;">
          Description
          <input data-f="description" placeholder="Optional description" value="${esc(draft.description)}" style="padding:6px;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:4px;" />
        </label>
        <label style="font-size:11.5px;display:flex;flex-direction:column;gap:3px;margin-bottom:8px;">
          Argv (JSON array with absolute executable path)
          <input data-f="argv" class="mono" value="${esc(draft.argv)}" style="padding:6px;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:4px;" />
        </label>
        <label style="font-size:11.5px;display:flex;flex-direction:column;gap:3px;margin-bottom:8px;">
          SHA-256 Digest (64 hex chars of compact argv JSON)
          <input data-f="sha256_hex" class="mono" placeholder="64 hex characters" value="${esc(draft.sha256_hex)}" style="padding:6px;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:4px;" />
        </label>
        <label style="font-size:11.5px;display:flex;flex-direction:column;gap:3px;margin-bottom:10px;">
          Ed25519 Signature (128 hex chars over raw 32-byte SHA-256 digest)
          <input data-f="signature_hex" class="mono" placeholder="128 hex characters" value="${esc(draft.signature_hex)}" style="padding:6px;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:4px;" />
        </label>
        <button class="btn primary sm" data-register>Register Signed Runbook</button>
      </div>
    `;

    container.querySelectorAll('[data-f]').forEach((el) => {
      el.addEventListener('input', () => {
        draft[el.dataset.f] = el.value;
      });
    });

    container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; load(); });
    container.querySelectorAll('[data-view-run]').forEach((b) => {
      b.addEventListener('click', () => {
        const idx = Number(b.dataset.viewRun);
        selectedRun = runs[idx] || null;
        render();
      });
    });
    container.querySelectorAll('[data-run]').forEach((b) => {
      b.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          const res = await ctx.apiFetch('/api/m/scripts/run', { method: 'POST', json: { id: b.dataset.run } });
          selectedRun = res.run || null;
          notice = `Executed ${b.dataset.run} (${res.run?.ok ? 'ok' : 'non-zero/timeout'}).`;
        } catch (ex) { err = ex.message; }
        load();
      });
    });
    container.querySelectorAll('[data-del]').forEach((b) => {
      b.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          await ctx.apiFetch(`/api/m/scripts/runbooks?id=${encodeURIComponent(b.dataset.del)}`, { method: 'DELETE' });
          notice = `Deleted runbook ${b.dataset.del}.`;
        } catch (ex) { err = ex.message; }
        load();
      });
    });
    container.querySelector('[data-register]')?.addEventListener('click', async () => {
      err = ''; notice = '';
      let argv;
      try {
        argv = JSON.parse(draft.argv);
        if (!Array.isArray(argv)) throw new Error('argv must be a JSON array');
      } catch (ex) {
        err = `Invalid argv JSON: ${ex.message}`;
        render();
        return;
      }
      try {
        await ctx.apiFetch('/api/m/scripts/runbooks', {
          method: 'POST',
          json: {
            id: draft.id.trim(),
            name: draft.name.trim(),
            description: draft.description.trim(),
            argv,
            timeout_secs: Math.trunc(Number(draft.timeout_secs || 30)),
            sha256_hex: draft.sha256_hex.trim(),
            signature_hex: draft.signature_hex.trim(),
          },
        });
        notice = `Registered signed runbook ${draft.id.trim()}.`;
        draft.id = '';
        draft.name = '';
        draft.description = '';
        draft.sha256_hex = '';
        draft.signature_hex = '';
        load();
      } catch (ex) {
        err = ex.message;
        render();
      }
    });
  }

  async function load() {
    try {
      lastData = await ctx.apiFetch('/api/m/scripts/overview');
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
