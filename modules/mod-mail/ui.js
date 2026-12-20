export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let checkOut = null;
  let lastData = null;

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  function fmtSize(n) {
    const v = Number(n || 0);
    if (v >= 1024 * 1024) return `${(v / (1024 * 1024)).toFixed(1)} MB`;
    if (v >= 1024) return `${(v / 1024).toFixed(1)} KB`;
    return `${v} B`;
  }

  function renderKvTable(rows, emptyMsg) {
    return `
      <div class="table-wrap"><table>
        <thead><tr><th>Key</th><th>Value</th></tr></thead>
        <tbody>
          ${(rows || []).length ? rows.map((r) => `<tr>
            <td class="mono" style="font-size:11.5px;">${esc(r.key)}</td>
            <td class="mono" style="font-size:11.5px;">${esc(r.value)}</td>
          </tr>`).join('') : `<tr><td colspan="2" class="empty">${esc(emptyMsg)}</td></tr>`}
        </tbody>
      </table></div>
    `;
  }

  function render() {
    if (disposed || !lastData) return;
    const data = lastData;
    const isWin = data.source === 'windows-mail';
    const pf = data.postfix || {};
    const dc = data.dovecot || {};
    const queue = pf.queue || [];
    const helperBadge = isWin
      ? '<span class="badge">linux-only</span>'
      : (data.helper_available
          ? '<span class="badge ok">helper connected</span>'
          : '<span class="badge">helper read-only</span>');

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
      ${isWin ? `
        <div class="card" style="padding:14px;">
          <div style="font-weight:600;margin-bottom:6px;">Mail Services (Linux MTA / IMAP)</div>
          <div style="font-size:12.5px;color:var(--text-muted);">${esc(data.note || 'Postfix and Dovecot are only supported on Linux hosts.')}</div>
        </div>
      ` : `
        <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(320px,1fr));gap:12px;margin-bottom:14px;">
          <div class="card" style="padding:12px;">
            <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;margin-bottom:6px;">
              <strong>Postfix (MTA)</strong>
              <span class="badge ${pf.active_state === 'active' ? 'ok' : ''}">${esc(pf.installed ? pf.active_state : 'not installed')}</span>
            </div>
            <div class="mono" style="font-size:11px;color:var(--text-muted);margin-bottom:8px;">
              ${pf.binary ? esc(pf.binary) : 'Binary not detected'}
              ${pf.version ? `<br/>${esc(pf.version)}` : ''}
            </div>
            <div style="display:flex;gap:6px;flex-wrap:wrap;margin-bottom:8px;">
              ${pf.installed ? '<button class="btn sm" data-validate="postfix">Check Config</button>' : ''}
            </div>
            ${renderKvTable(pf.config, 'No safe postconf keys available.')}
          </div>

          <div class="card" style="padding:12px;">
            <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;margin-bottom:6px;">
              <strong>Dovecot (IMAP/POP3)</strong>
              <span class="badge ${dc.active_state === 'active' ? 'ok' : ''}">${esc(dc.installed ? dc.active_state : 'not installed')}</span>
            </div>
            <div class="mono" style="font-size:11px;color:var(--text-muted);margin-bottom:8px;">
              ${dc.binary ? esc(dc.binary) : 'Binary not detected'}
              ${dc.version ? `<br/>${esc(dc.version)}` : ''}
            </div>
            <div style="display:flex;gap:6px;flex-wrap:wrap;margin-bottom:8px;">
              ${dc.installed ? '<button class="btn sm" data-validate="dovecot">Check Config</button>' : ''}
            </div>
            ${renderKvTable(dc.config, 'No safe doveconf keys available.')}
            ${dc.sessions ? `
              <div style="font-size:11.5px;font-weight:600;margin:10px 0 4px 0;">Active Sessions (doveadm who)</div>
              <pre class="mono" style="margin:0;padding:8px;background:var(--bg);border:1px solid var(--border);border-radius:6px;white-space:pre-wrap;font-size:10.5px;max-height:130px;overflow:auto;">${esc(dc.sessions)}</pre>
            ` : ''}
          </div>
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

        <div class="card" style="padding:12px;">
          <div class="toolbar" style="margin-bottom:8px;">
            <strong>Postfix Mail Queue (${esc(queue.length)})</strong>
            <span style="margin-left:auto;display:flex;gap:6px;">
              <button class="btn sm" data-qact="flush" data-qid="ALL" ${data.helper_available && pf.installed ? '' : 'disabled title="Requires Postfix and ferrohelm-helper"'}>Flush All</button>
            </span>
          </div>
          ${pf.queue_error ? `<div class="alert err" style="margin-bottom:8px;">${esc(pf.queue_error)}</div>` : ''}
          <div class="table-wrap"><table>
            <thead><tr><th>Queue ID</th><th>Queue</th><th>Size</th><th>Sender</th><th>Recipients</th><th>Actions</th></tr></thead>
            <tbody>
              ${queue.length ? queue.map((m) => {
                const rcpts = (m.recipients || []).map((r) => r.address + (r.delay_reason ? ` (${r.delay_reason})` : '')).join(', ');
                const dis = data.helper_available ? '' : 'disabled title="Requires ferrohelm-helper"';
                return `<tr>
                  <td class="mono" style="font-size:11.5px;">${esc(m.queue_id)}</td>
                  <td class="mono" style="font-size:11.5px;">${esc(m.queue_name)}</td>
                  <td class="mono" style="font-size:11.5px;">${esc(fmtSize(m.message_size))}</td>
                  <td class="mono" style="font-size:11.5px;">${esc(m.sender)}</td>
                  <td style="font-size:11.5px;color:var(--text-muted);">${esc(rcpts)}</td>
                  <td>
                    <div style="display:flex;gap:4px;flex-wrap:wrap;">
                      <button class="btn sm" data-qact="hold" data-qid="${esc(m.queue_id)}" ${dis}>Hold</button>
                      <button class="btn sm" data-qact="release" data-qid="${esc(m.queue_id)}" ${dis}>Release</button>
                      <button class="btn sm" data-qact="delete" data-qid="${esc(m.queue_id)}" ${dis}>Delete</button>
                    </div>
                  </td>
                </tr>`;
              }).join('') : '<tr><td colspan="6" class="empty">Mail queue is empty.</td></tr>'}
            </tbody>
          </table></div>
        </div>
      `}
    `;

    container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; load(); });
    container.querySelectorAll('[data-validate]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          checkOut = await ctx.apiFetch('/api/m/mail/validate', {
            method: 'POST',
            json: { server: btn.dataset.validate },
          });
        } catch (ex) { err = ex.message; }
        if (!disposed) render();
      });
    });
    container.querySelectorAll('[data-qact]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const action = btn.dataset.qact;
        const queueId = btn.dataset.qid;
        err = ''; notice = '';
        try {
          await ctx.apiFetch('/api/m/mail/queue-action', {
            method: 'POST',
            json: { queue_id: queueId, action },
          });
          if (disposed) return;
          notice = `Queue action '${action}' completed for ${queueId}.`;
          load();
        } catch (ex) { err = ex.message; render(); }
      });
    });
  }

  async function load() {
    try {
      lastData = await ctx.apiFetch('/api/m/mail/overview');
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
