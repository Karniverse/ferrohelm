export function mount(container, ctx) {
  const STYLE_ID = 'fh-mod-packages-style';
  const POLL_INTERVAL_MS = 800;
  const MAX_POLL_FAILURES = 5;

  const isAdmin = (ctx?.role || 'viewer') === 'admin';
  let disposed = false;
  let query = '';
  let busy = false; // true only while POST /update or POST /upgrade is in flight
  let notice = null; // { kind: 'ok'|'err', text, log? }
  let pendingUpgrade = null; // { pkg: string|null, label, body }
  let lastData = null;
  let activeJob = null; // latest job status payload from helper
  let dismissedJobId = null;
  let pollTimer = null;
  let pollGen = 0;
  let pollingJobId = null;
  let pollFailures = 0;
  let pollWarning = '';

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');

  const clampPct = (v) => Math.max(0, Math.min(100, Math.round(Number(v) || 0)));
  const fmtElapsed = (s) => `${Math.max(0, Math.floor(Number(s) || 0))}s`;

  function ensureStyles() {
    if (document.getElementById(STYLE_ID)) return;
    const style = document.createElement('style');
    style.id = STYLE_ID;
    style.textContent = `
      .pkg-job-card { margin-bottom: 12px; }
      .pkg-job-head { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
      .pkg-job-phase { font-weight: 600; font-size: 13px; color: var(--text); }
      .pkg-job-meta { margin-left: auto; display: flex; align-items: center; gap: 8px; font-size: 12px; color: var(--text-muted); }
      .pkg-progress-track {
        height: 8px;
        margin-top: 10px;
        border-radius: 999px;
        background: var(--surface-elev);
        border: 1px solid var(--border);
        overflow: hidden;
      }
      .pkg-progress-fill {
        height: 100%;
        border-radius: 999px;
        background: var(--accent);
        transition: width 260ms ease, background-color 220ms ease;
      }
      .pkg-progress-fill.running {
        background-image: linear-gradient(
          -45deg,
          rgba(255, 255, 255, 0.2) 25%,
          transparent 25%,
          transparent 50%,
          rgba(255, 255, 255, 0.2) 50%,
          rgba(255, 255, 255, 0.2) 75%,
          transparent 75%,
          transparent
        );
        background-size: 28px 28px;
        animation: fh-pkg-stripes 0.9s linear infinite;
      }
      .pkg-progress-fill.ok { background: var(--ok); }
      .pkg-progress-fill.err { background: var(--err); }
      @keyframes fh-pkg-stripes {
        from { background-position: 0 0; }
        to { background-position: 28px 0; }
      }
      .pkg-job-log {
        margin: 10px 0 0;
        max-height: 220px;
        overflow-y: auto;
        font-size: 11px;
        line-height: 1.45;
        background: var(--bg);
        border: 1px solid var(--border);
        border-radius: var(--radius-sm);
        padding: 10px;
        white-space: pre-wrap;
        word-break: break-word;
        color: var(--text);
      }
      .pkg-job-log.empty { color: var(--text-muted); }
      .pkg-job-err {
        margin-top: 8px;
        font-size: 12px;
        color: var(--err);
      }
      .pkg-confirm-sticky {
        position: sticky;
        top: 0;
        z-index: 20;
        display: flex;
        align-items: center;
        gap: 10px;
        flex-wrap: wrap;
        border-color: var(--warn);
        background: var(--surface-elev);
        background-image: linear-gradient(var(--warn-soft), var(--warn-soft));
        box-shadow: 0 6px 18px rgba(0, 0, 0, 0.28);
      }
      .pkg-confirm-row td {
        background: var(--surface-elev);
        background-image: linear-gradient(var(--warn-soft), var(--warn-soft));
        border-bottom: 1px solid var(--warn);
        padding: 8px 12px;
      }
      .pkg-confirm-inline {
        display: flex;
        align-items: center;
        gap: 10px;
        flex-wrap: wrap;
      }
      .pkg-dot-pulse {
        animation: fh-pkg-pulse 1.2s ease-in-out infinite;
      }
      @keyframes fh-pkg-pulse {
        0%, 100% { opacity: 1; }
        50% { opacity: 0.45; }
      }
    `;
    document.head.appendChild(style);
  }

  function jobVisual(job) {
    const running = Boolean(job.running);
    const failed = !running && job.ok === false;
    const pct = clampPct(job.percent);
    const phase =
      job.phase || (running ? 'Running…' : failed ? 'Failed' : 'Complete');
    const barCls = running ? 'running' : failed ? 'err' : 'ok';
    const dotCls = running ? 'warn pkg-dot-pulse' : failed ? 'err' : 'ok';
    const pctBadgeCls = running ? 'accent' : failed ? 'err' : 'ok';
    const rawLog = job.output || '';
    const logText = rawLog || (running ? 'Waiting for package manager output…' : '(no output)');
    const errText = [job.error || '', pollWarning || ''].filter(Boolean).join(' · ');
    return { running, failed, pct, phase, barCls, dotCls, pctBadgeCls, rawLog, logText, errText };
  }

  function renderJobCard(job) {
    const v = jobVisual(job);
    const pkgBadge = job.current_pkg
      ? `<code class="badge mono" data-job-pkg>${esc(job.current_pkg)}</code>`
      : `<code class="badge mono" data-job-pkg style="display:none;"></code>`;
    const mgrBadge = job.manager
      ? `<span class="badge mono" data-job-mgr>${esc(job.manager)}</span>`
      : '';
    return `
      <div class="card pkg-job-card" data-job-card>
        <div class="pkg-job-head">
          <span class="dot ${v.dotCls}" data-job-dot></span>
          <span class="pkg-job-phase" data-job-phase>${esc(v.phase)}</span>
          ${mgrBadge}
          ${pkgBadge}
          <div class="pkg-job-meta">
            <span class="mono" data-job-elapsed>${fmtElapsed(job.elapsed_secs)}</span>
            <span class="badge ${v.pctBadgeCls} mono" data-job-pct>${v.pct}%</span>
            ${v.running ? '' : `<button class="btn sm ghost" data-dismiss-job title="Dismiss log">Dismiss</button>`}
          </div>
        </div>
        <div class="pkg-progress-track" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${v.pct}" data-job-track>
          <div class="pkg-progress-fill ${v.barCls}" data-job-bar style="width:${v.pct}%;"></div>
        </div>
        <div class="pkg-job-err mono" data-job-err style="${v.errText ? '' : 'display:none;'}">${esc(v.errText)}</div>
        <pre class="mono pkg-job-log${v.rawLog ? '' : ' empty'}" data-job-log>${esc(v.logText)}</pre>
      </div>
    `;
  }

  function updateJobPanel() {
    if (disposed || !activeJob?.job_id) return;
    const card = container.querySelector('[data-job-card]');
    if (!card) {
      render();
      return;
    }
    const v = jobVisual(activeJob);
    const dotEl = card.querySelector('[data-job-dot]');
    if (dotEl) dotEl.className = `dot ${v.dotCls}`;
    const phaseEl = card.querySelector('[data-job-phase]');
    if (phaseEl) phaseEl.textContent = v.phase;
    const pkgEl = card.querySelector('[data-job-pkg]');
    if (pkgEl) {
      if (activeJob.current_pkg) {
        pkgEl.textContent = activeJob.current_pkg;
        pkgEl.style.display = '';
      } else {
        pkgEl.style.display = 'none';
      }
    }
    const elapsedEl = card.querySelector('[data-job-elapsed]');
    if (elapsedEl) elapsedEl.textContent = fmtElapsed(activeJob.elapsed_secs);
    const pctEl = card.querySelector('[data-job-pct]');
    if (pctEl) {
      pctEl.textContent = `${v.pct}%`;
      pctEl.className = `badge ${v.pctBadgeCls} mono`;
    }
    const trackEl = card.querySelector('[data-job-track]');
    if (trackEl) trackEl.setAttribute('aria-valuenow', String(v.pct));
    const barEl = card.querySelector('[data-job-bar]');
    if (barEl) {
      barEl.className = `pkg-progress-fill ${v.barCls}`;
      barEl.style.width = `${v.pct}%`;
    }
    const errEl = card.querySelector('[data-job-err]');
    if (errEl) {
      errEl.textContent = v.errText;
      errEl.style.display = v.errText ? '' : 'none';
    }
    const logEl = card.querySelector('[data-job-log]');
    if (logEl) {
      const stickBottom = logEl.scrollHeight - logEl.scrollTop - logEl.clientHeight < 36;
      logEl.textContent = v.logText;
      logEl.classList.toggle('empty', !v.rawLog);
      if (stickBottom) logEl.scrollTop = logEl.scrollHeight;
    }
  }

  function stopPolling() {
    pollGen += 1;
    pollingJobId = null;
    if (pollTimer !== null) {
      clearTimeout(pollTimer);
      pollTimer = null;
    }
  }

  function startPolling(jobId) {
    if (disposed || !jobId) return;
    if (pollingJobId === jobId && pollTimer !== null) return;
    stopPolling();
    const gen = pollGen;
    pollingJobId = jobId;
    pollFailures = 0;
    pollWarning = '';
    pollTimer = setTimeout(() => pollOnce(gen, jobId), POLL_INTERVAL_MS);
  }

  async function pollOnce(gen, jobId) {
    pollTimer = null;
    if (disposed || gen !== pollGen) return;
    try {
      const status = await ctx.apiFetch(`/api/m/packages/job?id=${encodeURIComponent(jobId)}`);
      if (disposed || gen !== pollGen) return;
      pollFailures = 0;
      pollWarning = '';
      if (!status?.job_id) {
        stopPolling();
        return;
      }
      activeJob = status;
      if (status.finished) {
        stopPolling();
        render();
        await load(true);
        return;
      }
      updateJobPanel();
      pollTimer = setTimeout(() => pollOnce(gen, jobId), POLL_INTERVAL_MS);
    } catch (e) {
      if (disposed || gen !== pollGen) return;
      pollFailures += 1;
      const msg = e?.message || 'poll error';
      const fatal =
        pollFailures >= MAX_POLL_FAILURES ||
        /unknown package job|does not support live package jobs/i.test(msg);
      pollWarning = `Status poll error (${pollFailures}/${MAX_POLL_FAILURES}): ${msg}`;
      if (fatal) {
        stopPolling();
        render();
      } else {
        updateJobPanel();
        pollTimer = setTimeout(() => pollOnce(gen, jobId), POLL_INTERVAL_MS);
      }
    }
  }

  function confirmControlsHtml(label, disabled) {
    return `
      <span style="flex:1;min-width:200px;">Proceed with <strong>${esc(label)}</strong> via <code class="mono">ferrohelm-helper</code>?</span>
      <button class="btn sm primary" data-confirm-upg ${disabled ? 'disabled' : ''}>Confirm Upgrade</button>
      <button class="btn sm" data-cancel-upg>Cancel</button>
    `;
  }

  function render() {
    if (disposed || !lastData) return;
    ensureStyles();
    const data = lastData;
    const pkgs = data.packages || [];
    const upg = data.upgradable || [];
    const helperOk = Boolean(data.helper_available);
    const jobRunning = Boolean(activeJob?.running);
    const isBusy = busy || jobRunning;
    const actionDisabled = !isAdmin || !helperOk || isBusy;

    const updateTitle = !isAdmin
      ? 'Admin role required'
      : !helperOk
        ? data.helper_detail || 'Helper offline'
        : jobRunning
          ? 'A package job is already running'
          : 'Refresh package index via ferrohelm-helper';
    const upgAllTitle = !isAdmin
      ? 'Admin role required'
      : !helperOk
        ? data.helper_detail || 'Helper offline'
        : jobRunning
          ? 'A package job is already running'
          : 'Upgrade all upgradable packages via ferrohelm-helper';
    const upgOneTitle = !isAdmin
      ? 'Admin role required'
      : !helperOk
        ? data.helper_detail || 'Helper offline'
        : jobRunning
          ? 'A package job is already running'
          : 'Upgrade this package via ferrohelm-helper';

    const rowConfirmTarget =
      pendingUpgrade?.pkg && upg.some((u) => u.name === pendingUpgrade.pkg)
        ? pendingUpgrade.pkg
        : null;
    const showStickyConfirm = Boolean(pendingUpgrade && !rowConfirmTarget);

    container.innerHTML = `
      <div class="toolbar">
        <input class="input" data-q placeholder="Search installed packages…" value="${esc(query)}" style="max-width:260px;" />
        <button class="btn sm" data-go ${busy ? 'disabled' : ''}>Search</button>
        <button class="btn sm" data-update ${actionDisabled ? 'disabled' : ''} title="${esc(updateTitle)}">
          ${busy ? 'Starting…' : jobRunning ? 'Job Running…' : 'Check Updates'}
        </button>
        ${upg.length ? `<button class="btn sm primary" data-upg-all ${actionDisabled ? 'disabled' : ''} title="${esc(upgAllTitle)}">Upgrade All (${upg.length})</button>` : ''}
        <span class="badge ${helperOk ? 'ok' : 'warn'} mono" style="margin-left:auto;" title="${esc(data.helper_detail || '')}">
          ${esc(data.source)} · ${esc(data.total_matched)} matched · ${helperOk ? (isAdmin ? 'helper ok' : 'viewer') : 'read-only'}
        </span>
      </div>
      ${activeJob?.job_id ? renderJobCard(activeJob) : ''}
      ${notice ? `<div class="alert ${notice.kind}">
        <div>${esc(notice.text)}</div>
        ${notice.log ? `<pre class="mono" style="margin:8px 0 0;max-height:180px;overflow:auto;font-size:11px;background:var(--surface);border:1px solid var(--border);border-radius:var(--radius-sm);padding:8px;white-space:pre-wrap;">${esc(notice.log)}</pre>` : ''}
      </div>` : ''}
      ${showStickyConfirm ? `<div class="alert pkg-confirm-sticky" data-confirm-sticky>
        ${confirmControlsHtml(pendingUpgrade.label, actionDisabled)}
      </div>` : ''}
      ${!isAdmin ? `<div class="alert" style="color:var(--text-muted);background:var(--surface-elev);border-color:var(--border);font-size:12px;">
        Read-only view: <strong>admin</strong> role is required to check updates or upgrade packages.
      </div>` : ''}
      ${!helperOk ? `<div class="alert" style="color:var(--warn);background:var(--warn-soft);border-color:rgba(229,169,59,0.35);font-size:12px;">
        Read-only mode: ${esc(data.helper_detail || 'ferrohelm-helper is unavailable')}. Enable/restart <code class="mono">ferrohelm-helper.socket</code> to run updates and upgrades.
      </div>` : ''}
      ${data.warning ? `<div class="alert" style="color:var(--warn);background:var(--warn-soft);border-color:rgba(229,169,59,0.35);font-size:12px;">
        <strong>Package check warning:</strong> ${esc(data.warning)}
      </div>` : ''}
      ${upg.length ? `<div class="card" style="margin-bottom:12px;">
        <div class="card-head"><span class="card-label">Upgradable Packages</span><span class="badge warn mono">${upg.length}</span></div>
        <div class="table-wrap" style="max-height:260px;overflow-y:auto;"><table><thead><tr><th>Package</th><th>Available</th><th>Detail</th><th style="width:92px;">Action</th></tr></thead><tbody>
        ${upg.map((u) => `<tr>
          <td class="mono">${esc(u.name)}</td>
          <td class="mono">${esc(u.available)}</td>
          <td class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(u.detail)}</td>
          <td><button class="btn sm" data-upg-one="${esc(u.name)}" ${actionDisabled ? 'disabled' : ''} title="${esc(upgOneTitle)}">Upgrade</button></td>
        </tr>${rowConfirmTarget === u.name ? `<tr class="pkg-confirm-row" data-confirm-row><td colspan="4"><div class="pkg-confirm-inline">${confirmControlsHtml(pendingUpgrade.label, actionDisabled)}</div></td></tr>` : ''}`).join('')}
        </tbody></table></div></div>` : ''}
      <div class="card">
        <div class="card-head"><span class="card-label">Installed Packages (first 200)</span><span class="badge mono">pid ${esc(data.pid)}</span></div>
        <div class="table-wrap" style="max-height:calc(100vh - 260px);overflow-y:auto;"><table><thead><tr><th>Name</th><th>Version</th><th>Arch</th></tr></thead><tbody>
          ${pkgs.length ? pkgs.map((p) => `<tr><td class="mono">${esc(p.name)}</td><td class="mono" style="font-size:12px;color:var(--text-muted);">${esc(p.version)}</td><td class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(p.arch)}</td></tr>`).join('') : '<tr><td colspan="3" class="empty">No packages matched.</td></tr>'}
        </tbody></table></div>
      </div>
    `;

    const logEl = container.querySelector('[data-job-log]');
    if (logEl) logEl.scrollTop = logEl.scrollHeight;

    if (rowConfirmTarget) {
      container.querySelector('[data-confirm-row]')?.scrollIntoView({ block: 'nearest' });
    }

    container.querySelector('[data-go]')?.addEventListener('click', () => {
      query = container.querySelector('[data-q]').value;
      load();
    });
    container.querySelector('[data-q]')?.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') {
        query = e.target.value;
        load();
      }
    });
    container.querySelector('[data-update]')?.addEventListener('click', runUpdate);
    container.querySelector('[data-upg-all]')?.addEventListener('click', () => {
      if (!isAdmin || !helperOk || isBusy) return;
      pendingUpgrade = { pkg: null, label: `upgrading all ${upg.length} package(s)`, body: { all: true } };
      render();
    });
    container.querySelectorAll('[data-upg-one]').forEach((btn) => {
      btn.addEventListener('click', () => {
        if (!isAdmin || !helperOk || isBusy) return;
        const name = btn.getAttribute('data-upg-one');
        pendingUpgrade = { pkg: name, label: `upgrading "${name}"`, body: { packages: [name] } };
        render();
      });
    });
    container.querySelector('[data-cancel-upg]')?.addEventListener('click', () => {
      pendingUpgrade = null;
      render();
    });
    container.querySelector('[data-confirm-upg]')?.addEventListener('click', runUpgrade);
    container.querySelector('[data-dismiss-job]')?.addEventListener('click', () => {
      dismissedJobId = activeJob?.job_id || null;
      activeJob = null;
      pollWarning = '';
      render();
    });
  }

  async function startJob(endpoint, body, verbLabel) {
    if (!isAdmin || !lastData?.helper_available || busy || activeJob?.running) return;
    busy = true;
    notice = null;
    pollWarning = '';
    render();
    try {
      const res = await ctx.apiFetch(endpoint, { method: 'POST', json: body });
      if (disposed) return;
      if (!res?.job_id) {
        notice = { kind: 'err', text: `${verbLabel} did not return a job id.` };
        return;
      }
      dismissedJobId = null;
      activeJob = {
        ok: true,
        job_id: res.job_id,
        manager: res.manager || '',
        running: true,
        finished: false,
        phase: 'Starting…',
        percent: 5,
        current_pkg: '',
        output: '',
        elapsed_secs: 0,
        error: null,
      };
      busy = false;
      render();
      startPolling(res.job_id);
    } catch (e) {
      if (disposed) return;
      notice = { kind: 'err', text: `${verbLabel} failed: ${e.message}` };
    } finally {
      busy = false;
      if (!disposed) render();
    }
  }

  async function runUpdate() {
    await startJob('/api/m/packages/update', {}, 'Update');
  }

  async function runUpgrade() {
    const req = pendingUpgrade;
    if (!req) return;
    pendingUpgrade = null;
    await startJob('/api/m/packages/upgrade', req.body, 'Upgrade');
  }

  async function load(keepNotice = false) {
    try {
      const qs = query.trim() ? `?q=${encodeURIComponent(query.trim())}` : '';
      const data = await ctx.apiFetch(`/api/m/packages/overview${qs}`);
      if (disposed) return;
      lastData = data;
      if (!keepNotice && notice?.kind === 'ok') notice = null;

      if (data.job?.job_id) {
        if (data.job.running) {
          activeJob = data.job;
          if (dismissedJobId === data.job.job_id) dismissedJobId = null;
          startPolling(data.job.job_id);
        } else if (!activeJob && dismissedJobId !== data.job.job_id && data.job.finished) {
          activeJob = data.job;
        } else if (activeJob?.job_id === data.job.job_id && activeJob.running && data.job.finished) {
          stopPolling();
          activeJob = data.job;
        }
      }

      render();
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }

  load();
  return () => {
    disposed = true;
    stopPolling();
    document.getElementById(STYLE_ID)?.remove();
    container.innerHTML = '';
  };
}
