export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let lastData = null;
  let busy = false;
  let form = {
    name: '',
    metric: 'cpu_pct',
    op: 'gt',
    threshold: '85',
    cooldown_secs: '300',
    channel: 'log',
    endpoint: '',
  };

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  const METRIC_LABELS = {
    cpu_pct: 'CPU %',
    mem_pct: 'RAM %',
    disk_root_pct: 'Root Disk %',
    load_1m: 'Load 1m',
  };

  function fmtTs(ts) {
    if (!ts) return '—';
    return new Date(Number(ts) * 1000).toLocaleString();
  }

  function barClass(val, isLoad) {
    if (isLoad) return val > 4 ? 'err' : val > 2 ? 'warn' : 'ok';
    return val > 85 ? 'err' : val > 65 ? 'warn' : 'ok';
  }

  function render() {
    if (disposed || !lastData) return;
    const metrics = lastData.metrics || {};
    const rules = lastData.rules || [];
    const fired = lastData.fired || [];
    const cpu = Number(metrics.cpu_pct ?? 0);
    const mem = Number(metrics.mem_pct ?? 0);
    const disk = Number(metrics.disk_root_pct ?? 0);
    const load1m = Number(metrics.load_1m ?? 0);
    const needsEndpoint = form.channel === 'webhook' || form.channel === 'ntfy';

    container.innerHTML = `
      <div class="toolbar">
        <button class="btn primary sm" data-eval ${busy ? 'disabled' : ''}>Evaluate Rules Now</button>
        <button class="btn sm" data-refresh ${busy ? 'disabled' : ''}>Refresh</button>
        <span class="badge ok mono" style="margin-left:auto;">${esc(lastData.source)} · pid ${esc(lastData.pid)}</span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}

      <div class="grid grid-4" style="margin-bottom:14px;">
        <div class="card">
          <div class="card-head"><span class="card-label">CPU Usage</span></div>
          <div class="metric-val">${esc(cpu.toFixed(1))}%</div>
          <div class="bar"><span class="${barClass(cpu, false)}" style="width:${Math.min(100, cpu)}%;"></span></div>
        </div>
        <div class="card">
          <div class="card-head"><span class="card-label">Memory Usage</span></div>
          <div class="metric-val">${esc(mem.toFixed(1))}%</div>
          <div class="bar"><span class="${barClass(mem, false)}" style="width:${Math.min(100, mem)}%;"></span></div>
        </div>
        <div class="card">
          <div class="card-head"><span class="card-label">Root Disk</span></div>
          <div class="metric-val">${esc(disk.toFixed(1))}%</div>
          <div class="bar"><span class="${barClass(disk, false)}" style="width:${Math.min(100, disk)}%;"></span></div>
        </div>
        <div class="card">
          <div class="card-head"><span class="card-label">Load (1m)</span></div>
          <div class="metric-val">${esc(load1m.toFixed(2))}</div>
          <div class="bar"><span class="${barClass(load1m, true)}" style="width:${Math.min(100, load1m * 20)}%;"></span></div>
        </div>
      </div>

      <div class="card" style="margin-bottom:14px;">
        <div class="card-head">
          <span class="card-label">Alert Rules</span>
          <span class="mono" style="font-size:11px;color:var(--text-muted);">${rules.length} configured · endpoints masked</span>
        </div>
        <div class="table-wrap"><table>
          <thead><tr><th>Name</th><th>Condition</th><th>Cooldown</th><th>Channel</th><th>Status</th><th>Actions</th></tr></thead>
          <tbody>
            ${rules.length ? rules.map((r) => `<tr>
              <td>
                <div style="font-weight:500;">${esc(r.name)}</div>
                <div class="mono" style="font-size:10.5px;color:var(--text-dim);">${esc(r.id)}</div>
              </td>
              <td class="mono">${esc(METRIC_LABELS[r.metric] || r.metric)} ${r.op === 'lt' ? '&lt;' : '&gt;'} ${esc(r.threshold)}</td>
              <td class="mono" style="color:var(--text-muted);">${esc(r.cooldown_secs)}s</td>
              <td>
                <span class="badge mono">${esc(r.channel)}</span>
                ${r.endpoint_masked ? `<div class="mono" style="font-size:10.5px;color:var(--text-muted);margin-top:2px;">${esc(r.endpoint_masked)}</div>` : ''}
              </td>
              <td><span class="badge ${r.enabled ? 'ok' : ''}">${r.enabled ? 'enabled' : 'disabled'}</span></td>
              <td style="display:flex;gap:5px;">
                <button class="btn sm" data-toggle="${esc(r.id)}" data-next="${r.enabled ? 'false' : 'true'}">${r.enabled ? 'Disable' : 'Enable'}</button>
                <button class="btn danger sm" data-del="${esc(r.id)}">Delete</button>
              </td>
            </tr>`).join('') : '<tr><td colspan="6" class="empty">No alert rules configured yet.</td></tr>'}
          </tbody>
        </table></div>
      </div>

      <div class="card" style="margin-bottom:14px;">
        <div class="card-head">
          <span class="card-label">Add Alert Rule</span>
          <span style="font-size:11px;color:var(--text-muted);">HTTPS only · blocks localhost, link-local, and private IPs</span>
        </div>
        <form data-rule-form style="display:grid;grid-template-columns:repeat(auto-fit,minmax(145px,1fr));gap:10px;align-items:end;">
          <div class="field" style="margin:0;">
            <label for="fh-alert-name">Rule Name</label>
            <input id="fh-alert-name" class="input" name="name" placeholder="High CPU" maxlength="80" value="${esc(form.name)}" required />
          </div>
          <div class="field" style="margin:0;">
            <label for="fh-alert-metric">Metric</label>
            <select id="fh-alert-metric" class="select" name="metric">
              ${Object.entries(METRIC_LABELS).map(([k, lbl]) => `<option value="${k}" ${form.metric === k ? 'selected' : ''}>${esc(lbl)}</option>`).join('')}
            </select>
          </div>
          <div class="field" style="margin:0;">
            <label for="fh-alert-op">Condition</label>
            <select id="fh-alert-op" class="select" name="op">
              <option value="gt" ${form.op === 'gt' ? 'selected' : ''}>Greater than (&gt;)</option>
              <option value="lt" ${form.op === 'lt' ? 'selected' : ''}>Less than (&lt;)</option>
            </select>
          </div>
          <div class="field" style="margin:0;">
            <label for="fh-alert-thresh">Threshold</label>
            <input id="fh-alert-thresh" class="input mono" name="threshold" type="number" step="0.1" min="0" value="${esc(form.threshold)}" required />
          </div>
          <div class="field" style="margin:0;">
            <label for="fh-alert-cd">Cooldown (s)</label>
            <input id="fh-alert-cd" class="input mono" name="cooldown_secs" type="number" min="0" max="604800" value="${esc(form.cooldown_secs)}" required />
          </div>
          <div class="field" style="margin:0;">
            <label for="fh-alert-chan">Channel</label>
            <select id="fh-alert-chan" class="select" name="channel">
              <option value="log" ${form.channel === 'log' ? 'selected' : ''}>log (local)</option>
              <option value="webhook" ${form.channel === 'webhook' ? 'selected' : ''}>webhook (https)</option>
              <option value="ntfy" ${form.channel === 'ntfy' ? 'selected' : ''}>ntfy (https)</option>
            </select>
          </div>
          ${needsEndpoint ? `
            <div class="field" style="margin:0;grid-column:span 2;">
              <label for="fh-alert-ep">HTTPS Endpoint URL</label>
              <input id="fh-alert-ep" class="input mono" name="endpoint" type="url" placeholder="https://ntfy.sh/your-topic" value="${esc(form.endpoint)}" required />
            </div>
          ` : ''}
          <div>
            <button type="submit" class="btn primary sm" style="height:34px;width:100%;justify-content:center;" ${busy ? 'disabled' : ''}>Add Rule</button>
          </div>
        </form>
      </div>

      <div class="card">
        <div class="card-head">
          <span class="card-label">Fired Alerts History</span>
          <span class="mono" style="font-size:11px;color:var(--text-muted);">Last ${fired.length} events</span>
        </div>
        <div class="table-wrap"><table>
          <thead><tr><th>Time</th><th>Rule</th><th>Observed</th><th>Channel</th><th>Delivery</th></tr></thead>
          <tbody>
            ${fired.length ? fired.map((a) => `<tr>
              <td class="mono" style="font-size:11.5px;">${esc(fmtTs(a.ts))}</td>
              <td>${esc(a.rule_name)}</td>
              <td class="mono">${esc(METRIC_LABELS[a.metric] || a.metric)} = ${esc(a.value)} (${a.op === 'lt' ? '&lt;' : '&gt;'} ${esc(a.threshold)})</td>
              <td><span class="badge mono">${esc(a.channel)}</span>${a.target ? ` <span class="mono" style="font-size:10.5px;color:var(--text-muted);">${esc(a.target)}</span>` : ''}</td>
              <td><span class="badge ${a.ok ? 'ok' : 'err'}">${esc(a.delivery)}</span></td>
            </tr>`).join('') : '<tr><td colspan="5" class="empty">No alerts fired yet.</td></tr>'}
          </tbody>
        </table></div>
      </div>
    `;

    container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; load(); });
    container.querySelector('[data-eval]')?.addEventListener('click', async () => {
      if (busy) return;
      err = ''; notice = ''; busy = true; render();
      try {
        const res = await ctx.apiFetch('/api/m/alerts/evaluate', { method: 'POST' });
        const count = (res.fired || []).length;
        notice = `Evaluated ${res.evaluated_count ?? 0} active rule(s); ${count} alert(s) fired.`;
      } catch (ex) { err = ex.message; }
      busy = false;
      load();
    });

    container.querySelectorAll('[data-toggle]').forEach((b) => {
      b.addEventListener('click', async () => {
        err = ''; notice = '';
        const nextEnabled = b.dataset.next === 'true';
        try {
          await ctx.apiFetch('/api/m/alerts/rules', {
            method: 'POST',
            json: { id: b.dataset.toggle, enabled: nextEnabled },
          });
          notice = `Rule ${b.dataset.toggle} ${nextEnabled ? 'enabled' : 'disabled'}.`;
        } catch (ex) { err = ex.message; }
        load();
      });
    });

    container.querySelectorAll('[data-del]').forEach((b) => {
      b.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          await ctx.apiFetch('/api/m/alerts/rules', {
            method: 'DELETE',
            json: { id: b.dataset.del },
          });
          notice = `Deleted rule ${b.dataset.del}.`;
        } catch (ex) { err = ex.message; }
        load();
      });
    });

    const formEl = container.querySelector('[data-rule-form]');
    if (formEl) {
      formEl.querySelectorAll('input, select').forEach((el) => {
        el.addEventListener('input', () => {
          form[el.name] = el.value;
        });
      });
      formEl.querySelector('[name="channel"]')?.addEventListener('change', (ev) => {
        form.channel = ev.target.value;
        render();
      });
      formEl.addEventListener('submit', async (ev) => {
        ev.preventDefault();
        if (busy) return;
        err = ''; notice = ''; busy = true;
        const payload = {
          name: form.name.trim(),
          metric: form.metric,
          op: form.op,
          threshold: Number(form.threshold),
          cooldown_secs: Number(form.cooldown_secs),
          channel: form.channel,
          endpoint: form.channel === 'log' ? '' : form.endpoint.trim(),
          enabled: true,
        };
        render();
        try {
          const res = await ctx.apiFetch('/api/m/alerts/rules', { method: 'POST', json: payload });
          notice = `Added rule "${res.rule?.name || payload.name}".`;
          form = {
            name: '',
            metric: 'cpu_pct',
            op: 'gt',
            threshold: '85',
            cooldown_secs: '300',
            channel: 'log',
            endpoint: '',
          };
        } catch (ex) { err = ex.message; }
        busy = false;
        load();
      });
    }
  }

  async function load() {
    try {
      lastData = await ctx.apiFetch('/api/m/alerts/overview');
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
