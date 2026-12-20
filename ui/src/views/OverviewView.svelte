<script>
  import { onMount } from 'svelte';
  import { apiFetch, fmtBytes, fmtDateTime, fmtUptime } from '../lib/api.js';

  let { onNavigate = () => {}, onOpenPalette = () => {} } = $props();

  let doctor = $state({ score: 0, checks: [] });
  let diag = $state(null);
  let specs = $state(null);
  let sockets = $state([]);
  let audit = $state([]);
  let socketFilter = $state('');
  let loading = $state(true);
  let err = $state('');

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

  const quickJumps = [
    { id: 'specs', title: 'System Specs', sub: 'DMI, CPU, NVMe, NICs' },
    { id: 'vitals', title: 'Live Vitals', sub: 'Smooth real-time charts' },
    { id: 'fleet', title: 'Fleet Watch', sub: 'Multi-node pull hub' },
    { id: 'terminal', title: 'Terminal', sub: 'Direct PTY console' },
    { id: 'files', title: 'Files', sub: 'Time-Machine .bak diff' },
    { id: 'market', title: 'Modules', sub: 'Signed .tar.gz bundles' },
  ];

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

  onMount(loadAll);
</script>

<div class="toolbar">
  <button class="btn sm" onclick={loadAll} disabled={loading}>{loading ? 'Refreshing…' : 'Refresh'}</button>
  <button class="btn sm" onclick={() => onNavigate('specs')}>System Specs</button>
  <button class="btn sm" onclick={() => onNavigate('vitals')}>Live Vitals</button>
  <button class="btn sm" onclick={() => onNavigate('terminal')}>Terminal</button>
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
        {doctor.checks?.filter((c) => c.status === 'ok').length || 0} / {doctor.checks?.length || 0} checks OK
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
    <div class="metric-sub mono">{diag?.helper?.supported ? diag?.helper?.socket_path : 'Windows host'}</div>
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
      <button class="btn sm" onclick={() => onNavigate('settings')}>Diagnostics</button>
    </div>
    {#if loading && !doctor.checks?.length}
      <div class="empty mono">Running checks…</div>
    {:else if !doctor.checks?.length}
      <div class="empty">No checks reported.</div>
    {:else}
      <div style="display: flex; flex-direction: column; gap: 8px;">
        {#each doctor.checks as chk (chk.id)}
          <div style="display: flex; align-items: flex-start; gap: 10px; padding: 8px 10px; background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm);">
            <span class={`badge ${chk.status === 'ok' ? 'ok' : chk.status === 'warn' ? 'warn' : 'err'}`} style="margin-top: 1px;">
              {chk.status.toUpperCase()}
            </span>
            <div style="min-width: 0; flex: 1;">
              <div style="font-weight: 600; font-size: 12.5px;">{chk.title}</div>
              <div class="mono" style="font-size: 11.5px; color: var(--text-muted);">{chk.detail}</div>
              {#if chk.fix}
                <div style="font-size: 11.5px; color: var(--accent); margin-top: 2px;">Fix: {chk.fix}</div>
              {/if}
            </div>
          </div>
        {/each}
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
        <tr><th>Proto</th><th>Bind Address</th><th>Port</th><th>PID</th><th>Process</th></tr>
      </thead>
      <tbody>
        {#if !filteredSockets.length}
          <tr><td colspan="5" class="empty">No matching listening sockets.</td></tr>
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
            </tr>
          {/each}
        {/if}
      </tbody>
    </table>
  </div>
</div>
