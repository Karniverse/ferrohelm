<script>
  import { onMount } from 'svelte';
  import { apiFetch, fmtBytes, fmtDateTime, fmtUptime } from '../lib/api.js';

  let { session = null, hasWebProxy = false, onNavigate = () => {}, onOpenPalette = () => {} } = $props();

  function exposeViaProxy(sock) {
    try {
      sessionStorage.setItem(
        'fh-expose-port',
        JSON.stringify({ port: Number(sock.port), proc: sock.process || '' }),
      );
    } catch {
      // ignore storage errors
    }
    onNavigate('ext:web-proxy');
  }
  const isAdmin = $derived((session?.role || 'viewer') === 'admin');

  let doctor = $state({ score: 0, checks: [], ignored_count: 0 });
  let diag = $state(null);
  let specs = $state(null);
  let sockets = $state([]);
  let audit = $state([]);
  let socketFilter = $state('');
  let loading = $state(true);
  let err = $state('');
  let pendingIgnore = $state(null); // doctor check object awaiting warning confirmation
  let showIgnored = $state(false);
  let ignoreBusy = $state(false);

  const WELL_KNOWN_PORTS = {
    22: { label: 'SSH', tone: 'warn' },
    53: { label: 'DNS', tone: 'info' },
    80: { label: 'HTTP', tone: 'ok' },
    443: { label: 'HTTPS', tone: 'ok' },
    445: { label: 'SMB', tone: 'info' },
    2049: { label: 'NFS', tone: 'info' },
    3306: { label: 'MySQL', tone: 'accent' },
    5432: { label: 'Postgres', tone: 'accent' },
    6379: { label: 'Redis', tone: 'err' },
    9090: { label: 'FerroHelm', tone: 'accent' },
    19130: { label: 'FerroHelm', tone: 'accent' },
  };

  function portBadge(port) {
    return WELL_KNOWN_PORTS[Number(port)] || null;
  }

  function shortCpu(model) {
    if (!model) return '';
    return model
      .replace(/\(R\)|\(TM\)|CPU|Processor|with Radeon.*$/gi, '')
      .replace(/\s+/g, ' ')
      .trim()
      .slice(0, 34);
  }

  const filteredSockets = $derived(
    socketFilter.trim()
      ? sockets.filter((s) => {
          const q = socketFilter.toLowerCase();
          const tag = portBadge(s.port)?.label?.toLowerCase() || '';
          return (
            String(s.port).includes(q) ||
            tag.includes(q) ||
            (s.proto || '').toLowerCase().includes(q) ||
            (s.addr || '').toLowerCase().includes(q) ||
            (s.process || '').toLowerCase().includes(q)
          );
        })
      : sockets.slice(0, 40),
  );

  const ringCircumference = 2 * Math.PI * 34;
  const ringOffset = $derived(ringCircumference * (1 - Math.max(0, Math.min(100, doctor.score || 0)) / 100));
  const scoreColor = $derived(
    doctor.score >= 85 ? 'var(--ok)' : doctor.score >= 65 ? 'var(--warn)' : 'var(--err)',
  );

  const quickJumps = $derived([
    { id: 'specs', title: 'System Specs', sub: 'DMI, CPU, NVMe, NICs' },
    { id: 'vitals', title: 'Live Vitals', sub: 'Smooth real-time charts' },
    { id: 'fleet', title: 'Fleet Watch', sub: 'Multi-node pull hub' },
    ...(isAdmin ? [{ id: 'terminal', title: 'Terminal', sub: 'Direct PTY console' }] : []),
    { id: 'files', title: 'Files', sub: 'Time-Machine .bak diff' },
    { id: 'market', title: 'Modules', sub: 'Signed .tar.gz bundles' },
  ]);

  async function loadAll() {
    loading = true;
    err = '';
    try {
      const [docRes, diagRes, sockRes, audRes, specsRes] = await Promise.all([
        apiFetch('/api/system/doctor'),
        apiFetch('/api/system/diagnostics'),
        apiFetch('/api/system/sockets'),
        apiFetch('/api/auth/audit').catch(() => ({ events: [] })),
        apiFetch('/api/system/specs').catch(() => null),
      ]);
      doctor = docRes;
      diag = diagRes;
      sockets = sockRes.sockets || [];
      audit = (audRes.events || []).slice(0, 8);
      specs = specsRes;
    } catch (e) {
      err = e.message;
    } finally {
      loading = false;
    }
  }

  const activeChecks = $derived((doctor.checks || []).filter((c) => !c.ignored));
  const ignoredChecks = $derived((doctor.checks || []).filter((c) => c.ignored));

  async function setCheckIgnored(id, ignore) {
    ignoreBusy = true;
    err = '';
    try {
      await apiFetch('/api/system/doctor/ignore', {
        method: 'POST',
        json: { id, ignore },
      });
      pendingIgnore = null;
      const docRes = await apiFetch('/api/system/doctor');
      doctor = docRes;
    } catch (e) {
      err = e.message;
    } finally {
      ignoreBusy = false;
    }
  }

  onMount(loadAll);
</script>

<div class="toolbar">
  <button class="btn sm" onclick={loadAll} disabled={loading}>{loading ? 'Refreshing…' : 'Refresh'}</button>
  <button class="btn sm" onclick={() => onNavigate('specs')}>System Specs</button>
  <button class="btn sm" onclick={() => onNavigate('vitals')}>Live Vitals</button>
  {#if isAdmin}
    <button class="btn sm" onclick={() => onNavigate('terminal')}>Terminal</button>
  {/if}
  <button class="btn sm" onclick={onOpenPalette}>Search <span class="kbd">Ctrl+K</span></button>
  {#if diag?.rss_kb}
    <span class="badge ok mono" style="margin-left: auto;">
      core {(diag.rss_kb / 1024).toFixed(2)} MB RSS
    </span>
  {/if}
</div>

{#if err}<div class="alert err">{err}</div>{/if}

{#if specs?.os}
  <div class="spec-strip">
    <span class="spec-chip"><strong>{specs.os.hostname || 'host'}</strong> · {specs.os.pretty_name || specs.os.id}</span>
    {#if specs.os.kernel}
      <span class="spec-chip mono">kernel <strong>{specs.os.kernel}</strong></span>
    {/if}
    {#if specs.os.arch}
      <span class="spec-chip mono">{specs.os.arch}</span>
    {/if}
    {#if specs.cpu?.model || specs.cpu?.logical_threads}
      <span class="spec-chip">
        <strong>{shortCpu(specs.cpu?.model) || 'CPU'}</strong>
        {#if specs.cpu?.logical_threads}({specs.cpu.physical_cores || '?'}c/{specs.cpu.logical_threads}t){/if}
      </span>
    {/if}
    {#if specs.memory?.total_bytes}
      <span class="spec-chip mono">RAM <strong>{fmtBytes(specs.memory.total_bytes)}</strong></span>
    {/if}
    {#if specs.hardware?.product}
      <span class="spec-chip">{specs.hardware.vendor ? `${specs.hardware.vendor} ` : ''}{specs.hardware.product}</span>
    {/if}
    <button class="btn ghost sm" style="margin-left: auto;" onclick={() => onNavigate('specs')}>Full Inventory →</button>
  </div>
{/if}

<div class="quick-grid">
  {#each quickJumps as q (q.id)}
    <button class="quick-card" onclick={() => onNavigate(q.id)}>
      <span class="quick-title">{q.title}</span>
      <span class="quick-sub">{q.sub}</span>
    </button>
  {/each}
</div>

<div class="grid grid-4" style="margin-bottom: 14px;">
  <div class="card" style="display: flex; align-items: center; gap: 14px;">
    <svg class="score-ring" viewBox="0 0 84 84" aria-label={`Health score ${doctor.score} out of 100`}>
      <circle cx="42" cy="42" r="34" fill="none" stroke="var(--surface-elev)" stroke-width="8" />
      <circle
        cx="42"
        cy="42"
        r="34"
        fill="none"
        stroke={scoreColor}
        stroke-width="8"
        stroke-linecap="round"
        stroke-dasharray={ringCircumference}
        stroke-dashoffset={ringOffset}
        transform="rotate(-90 42 42)"
      />
      <text x="42" y="47" text-anchor="middle" fill="var(--text)" font-size="20" font-weight="700" class="mono">
        {loading ? '…' : doctor.score}
      </text>
    </svg>
    <div>
      <div class="card-label">Doctor Score</div>
      <div class="metric-sub" style="margin-top: 2px;">
        {activeChecks.filter((c) => c.status === 'ok').length} / {activeChecks.length} checks OK
        {#if ignoredChecks.length}
          · <span style="color: var(--text-dim);">{ignoredChecks.length} ignored</span>
        {/if}
      </div>
    </div>
  </div>

  <div class="card">
    <div class="card-head">
      <span class="card-label">Core Runtime</span>
      <span class={`badge ${diag?.tls_active ? 'ok' : 'warn'}`}>{diag?.tls_active ? 'TLS' : 'HTTP'}</span>
    </div>
    <div class="metric-val">{diag ? fmtUptime(diag.uptime_ms / 1000) : '—'}</div>
    <div class="metric-sub mono">
      {diag ? `pid ${diag.pid} · ${diag.threads}t · ${diag.external_running}/${diag.external_installed} mods` : 'Loading…'}
    </div>
  </div>

  <div class="card">
    <div class="card-head">
      <span class="card-label">Privileged Helper</span>
      <span class={`badge ${diag?.helper?.available ? 'ok' : 'warn'}`}>
        {diag?.helper?.available ? 'connected' : diag?.helper?.supported ? 'offline' : 'n/a'}
      </span>
    </div>
    <div class="metric-val">{diag?.helper?.helper_version || (diag?.helper?.supported ? 'off' : 'Win')}</div>
    <div class="metric-sub mono" style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap;" title={diag?.helper?.supported ? diag?.helper?.socket_path : 'Windows host'}>
      {diag?.helper?.supported ? diag?.helper?.socket_path : 'Windows host'}
    </div>
  </div>

  <div class="card">
    <div class="card-head">
      <span class="card-label">Audit Chain</span>
      <span class={`badge ${diag?.audit_chain?.ok ? 'ok' : 'err'}`}>
        {diag?.audit_chain?.ok ? 'intact' : 'alert'}
      </span>
    </div>
    <div class="metric-val">{diag?.audit_chain?.count ?? 0}</div>
    <div class="metric-sub mono">
      {diag ? `${diag.users} user(s) · ${diag.active_sessions} session(s)` : 'Loading…'}
    </div>
  </div>
</div>

<div class="grid grid-2" style="margin-bottom: 14px;">
  <div class="card">
    <div class="card-head">
      <span class="card-label">Health Checks &amp; Actionable Fixes</span>
      <button class="btn sm" onclick={() => { onNavigate('settings'); setTimeout(() => document.getElementById('fh-diag-card')?.scrollIntoView({ behavior: 'smooth' }), 90); }}>Diagnostics</button>
    </div>
    {#if loading && !doctor.checks?.length}
      <div class="empty mono">Running checks…</div>
    {:else if !doctor.checks?.length}
      <div class="empty">No checks reported.</div>
    {:else}
      <div style="display: flex; flex-direction: column; gap: 8px;">
        {#each activeChecks as chk (chk.id)}
          <div style="display: flex; align-items: flex-start; gap: 10px; padding: 9px 11px; background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm);">
            <span class={`badge ${chk.status === 'ok' ? 'ok' : chk.status === 'warn' ? 'warn' : 'err'}`} style="margin-top: 1px;">
              {chk.status.toUpperCase()}
            </span>
            <div style="min-width: 0; flex: 1;">
              <div style="font-weight: 600; font-size: 12.5px;">{chk.title}</div>
              <div class="mono" style="font-size: 11.5px; color: var(--text-muted);">{chk.detail}</div>
              {#if chk.description}
                <div style="font-size: 11.5px; color: var(--text-dim); margin-top: 2px;">{chk.description}</div>
              {/if}
              {#if chk.fix}
                <div style="font-size: 11.5px; color: var(--accent); margin-top: 3px;">Fix: {chk.fix}</div>
              {/if}
            </div>
            {#if chk.status !== 'ok' && isAdmin}
              <button
                class="btn ghost sm"
                style="flex-shrink: 0; align-self: center;"
                onclick={() => (pendingIgnore = chk)}
                title="Ignore this check after reviewing its impact"
              >Ignore</button>
            {/if}
          </div>
        {/each}
        {#if ignoredChecks.length}
          <div style="margin-top: 4px;">
            <button class="btn ghost sm" onclick={() => (showIgnored = !showIgnored)}>
              {showIgnored ? '▾' : '▸'} Ignored checks ({ignoredChecks.length})
            </button>
            {#if showIgnored}
              <div style="display: flex; flex-direction: column; gap: 6px; margin-top: 6px;">
                {#each ignoredChecks as chk (chk.id)}
                  <div style="display: flex; align-items: center; gap: 10px; padding: 7px 10px; background: var(--surface-elev); border: 1px dashed var(--border-strong); border-radius: var(--radius-sm); opacity: 0.85;">
                    <span class="badge">IGNORED</span>
                    <div style="min-width: 0; flex: 1;">
                      <div style="font-size: 12px; font-weight: 600;">{chk.title}</div>
                      <div class="mono" style="font-size: 11px; color: var(--text-dim);">{chk.detail}</div>
                    </div>
                    {#if isAdmin}
                      <button class="btn sm" disabled={ignoreBusy} onclick={() => setCheckIgnored(chk.id, false)}>Restore</button>
                    {/if}
                  </div>
                {/each}
              </div>
            {/if}
          </div>
        {/if}
      </div>
    {/if}
  </div>

  <div class="card">
    <div class="card-head">
      <span class="card-label">Recent Security Audit</span>
      <button class="btn sm" onclick={() => onNavigate('auth')}>View All</button>
    </div>
    <div class="table-wrap">
      <table>
        <thead>
          <tr><th>Time</th><th>Actor</th><th>Action</th></tr>
        </thead>
        <tbody>
          {#if !audit.length}
            <tr><td colspan="3" class="empty">No audit events yet.</td></tr>
          {:else}
            {#each audit as ev}
              <tr>
                <td class="mono" style="font-size: 11px; color: var(--text-muted);">{fmtDateTime(ev.timestamp_unix_ms)}</td>
                <td class="mono" style="font-size: 12px;">{ev.actor}</td>
                <td><span class="badge accent">{ev.action}</span></td>
              </tr>
            {/each}
          {/if}
        </tbody>
      </table>
    </div>
  </div>
</div>

<div class="card">
  <div class="card-head">
    <span class="card-label">Live Socket &amp; Port Map ({sockets.length} listening)</span>
    <input class="input mono" style="max-width: 220px; padding: 4px 8px; font-size: 12px;" bind:value={socketFilter} placeholder="Filter port / process…" aria-label="Filter listening sockets" />
  </div>
  <div class="table-wrap" style="max-height: 300px; overflow-y: auto;">
    <table>
      <thead>
        <tr><th>Proto</th><th>Bind Address</th><th>Port</th><th>PID</th><th>Process</th>{#if hasWebProxy && isAdmin}<th style="width:92px;">Proxy</th>{/if}</tr>
      </thead>
      <tbody>
        {#if !filteredSockets.length}
          <tr><td colspan={hasWebProxy && isAdmin ? 6 : 5} class="empty">No matching listening sockets.</td></tr>
        {:else}
          {#each filteredSockets as s (`${s.proto}-${s.addr}-${s.port}-${s.pid}`)}
            <tr>
              <td class="mono"><span class="badge">{s.proto}</span></td>
              <td class="mono" style="font-size: 12px;">{s.addr}</td>
              <td class="mono">
                <strong>{s.port}</strong>
                {#if portBadge(s.port)}
                  <span class={`badge ${portBadge(s.port).tone}`} style="margin-left: 6px;">{portBadge(s.port).label}</span>
                {/if}
              </td>
              <td class="mono" style="color: var(--text-muted);">{s.pid ?? '—'}</td>
              <td class="mono" style="font-size: 12px;">{s.process || '—'}</td>
              {#if hasWebProxy && isAdmin}
                <td>
                  {#if String(s.proto || '').startsWith('tcp') && Number(s.port) > 0 && Number(s.port) !== 80 && Number(s.port) !== 443 && Number(s.port) !== 22}
                    <button class="btn sm" onclick={() => exposeViaProxy(s)} title={`Expose port ${s.port} via Ferron / Caddy / Nginx reverse proxy`}>Proxy ↗</button>
                  {/if}
                </td>
              {/if}
            </tr>
          {/each}
        {/if}
      </tbody>
    </table>
  </div>
</div>

{#if pendingIgnore}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="modal-backdrop" onclick={(e) => { if (e.target === e.currentTarget) pendingIgnore = null; }} onkeydown={(e) => { if (e.key === 'Escape') pendingIgnore = null; }}>
    <div class="modal-box" role="dialog" aria-modal="true" aria-labelledby="ignore-title">
      <div style="display: flex; align-items: center; gap: 8px; margin-bottom: 6px;">
        <span class={`badge ${pendingIgnore.status === 'fail' ? 'err' : 'warn'}`}>{pendingIgnore.status.toUpperCase()}</span>
        <h3 id="ignore-title" style="margin: 0; font-size: 15px;">Ignore "{pendingIgnore.title}"?</h3>
      </div>
      <div class="mono" style="font-size: 11.5px; color: var(--text-muted);">Current status: {pendingIgnore.detail}</div>

      <div class="modal-section">
        <div class="modal-section-label">What this check monitors</div>
        <div>{pendingIgnore.description || 'Monitors host health and security posture.'}</div>
      </div>

      <div class="modal-section" style="border-color: rgba(229,169,59,0.45); background: var(--warn-soft);">
        <div class="modal-section-label" style="color: var(--warn);">Warning — What ignoring this affects</div>
        <div>{pendingIgnore.impact || 'Ignoring this warning removes its penalty from your Doctor Score without resolving the underlying condition.'}</div>
      </div>

      {#if pendingIgnore.fix}
        <div class="modal-section">
          <div class="modal-section-label">Recommended fix</div>
          <div style="color: var(--accent);">{pendingIgnore.fix}</div>
        </div>
      {/if}

      <div style="display: flex; justify-content: flex-end; gap: 8px; margin-top: 16px;">
        <button class="btn" onclick={() => (pendingIgnore = null)}>Cancel</button>
        <button class="btn danger" disabled={ignoreBusy} onclick={() => setCheckIgnored(pendingIgnore.id, true)}>
          {ignoreBusy ? 'Ignoring…' : 'Confirm Ignore'}
        </button>
      </div>
    </div>
  </div>
{/if}
