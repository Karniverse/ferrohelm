// Custom FerroHelm external module UI entrypoint.
// Loaded lazily via `/m/<id>/ui.js` — zero impact on core bundle size.
// Always escape dynamic text with `esc()` before putting it in `innerHTML`!

export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let lastEcho = '';
  let lastData = null;

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  const canWrite = ['admin', 'operator'].includes(ctx?.role || 'viewer');

  function render() {
    if (disposed || !lastData) return;
    const d = lastData;
    container.innerHTML = `
      <div class="toolbar">
        <button class="btn sm" data-refresh>Refresh</button>
        <span style="margin-left:auto;display:flex;gap:6px;align-items:center;">
          <span class="badge mono">v${esc(d.version)}</span>
          <span class="badge ok mono">${esc(d.os)}-${esc(d.arch)} · pid ${esc(d.pid)}</span>
        </span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}
      <div class="card" style="margin-bottom:12px;">
        <div class="card-head">
          <span class="card-label">Overview</span>
          <span class="badge accent">0 MB idle</span>
        </div>
        <p style="margin:0 0 8px;font-size:13px;">${esc(d.message)}</p>
        <div class="mono" style="font-size:11.5px;color:var(--text-muted);">
          Timestamp: ${esc(new Date((d.timestamp || 0) * 1000).toLocaleString())} · Your role: ${esc(ctx?.role || 'viewer')}
        </div>
      </div>
      <form class="card" data-echo-form>
        <div class="card-head">
          <span class="card-label">POST /echo Example</span>
        </div>
        <div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center;">
          <input class="input" style="max-width:300px;" name="text" placeholder="Send a test message…" maxlength="256" ${canWrite ? '' : 'disabled'} required />
          <button class="btn primary sm" type="submit" ${canWrite ? '' : 'disabled title="Operator or Admin role required"'}>Send</button>
        </div>
        ${lastEcho ? `<div class="mono" style="font-size:12px;margin-top:8px;color:var(--text-muted);">Server echoed: <strong style="color:var(--text);">${esc(lastEcho)}</strong></div>` : ''}
      </form>
    `;

    container.querySelector('[data-refresh]')?.addEventListener('click', () => {
      err = '';
      notice = '';
      load();
    });

    container.querySelector('[data-echo-form]')?.addEventListener('submit', async (ev) => {
      ev.preventDefault();
      err = '';
      notice = '';
      const text = new FormData(ev.currentTarget).get('text') || '';
      try {
        const res = await ctx.apiFetch('/api/m/example/echo', {
          method: 'POST',
          json: { text: String(text) },
        });
        lastEcho = res.echo;
        notice = 'Echo received.';
      } catch (ex) {
        err = ex.message;
      }
      render();
    });
  }

  async function load() {
    try {
      lastData = await ctx.apiFetch('/api/m/example/overview');
      if (disposed) return;
      render();
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }

  load();
  return () => {
    disposed = true;
    container.innerHTML = '';
  };
}
