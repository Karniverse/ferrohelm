<script>
  import { onMount } from 'svelte';
  import { apiFetch, fmtUptime } from '../lib/api.js';
  import { ACCENT_PRESETS, DEFAULT_UI_PREFS, applyUiPrefs } from '../lib/prefs.js';

  let { session = null, onApplied = () => {}, onPreview = () => {} } = $props();
  const isAdmin = $derived((session?.role || 'viewer') === 'admin');

  let form = $state({
    bind_host: '127.0.0.1',
    port: 9090,
    file_root: '',
    vitals_interval_ms: 1500,
    process_interval_ms: 3000,
    idle_exit_secs: 0,
    mod_idle_secs: 180,
    session_idle_mins: 30,
    secure_cookie: false,
    registry_url: '',
    ...DEFAULT_UI_PREFS,
    ignored_doctor_checks: [],
    module_categories: {},
  });
  let runtime = $state({
    bind_host: '127.0.0.1',
    port: 9090,
    file_root: '',
    socket_activated: false,
    data_dir: '',
    cli_overrides: [],
    tls_active: false,
  });

  let diag = $state(null);
  let copyMsg = $state('');
  let loading = $state(true);
  let saving = $state(false);
  let err = $state('');
  let msg = $state('');
  let restartFields = $state([]);

  function previewUi() {
    applyUiPrefs(form);
    onPreview(form);
  }

  function resetUiDefaults() {
    form = { ...form, ...DEFAULT_UI_PREFS };
    previewUi();
    msg = 'UI appearance reset to defaults — click Save Settings to persist.';
  }

  async function restoreAllDoctorChecks() {
    err = '';
    try {
      for (const id of [...(form.ignored_doctor_checks || [])]) {
        await apiFetch('/api/system/doctor/ignore', { method: 'POST', json: { id, ignore: false } });
      }
      form.ignored_doctor_checks = [];
      msg = 'All ignored Doctor checks restored.';
    } catch (e) {
      err = e.message;
    }
  }

  async function load() {
    loading = true;
    err = '';
    try {
      const [data, diagRes] = await Promise.all([
        apiFetch('/api/settings'),
        apiFetch('/api/system/diagnostics').catch(() => null),
      ]);
      form = { ...DEFAULT_UI_PREFS, ...data.settings };
      runtime = { ...data.runtime };
      diag = diagRes;
      const pending = [];
      if (form.bind_host !== runtime.bind_host) pending.push('bind_host');
      if (Number(form.port) !== Number(runtime.port)) pending.push('port');
      if (form.file_root !== runtime.file_root) pending.push('file_root');
      restartFields = pending;
    } catch (e) {
      err = e.message;
    } finally {
      loading = false;
    }
  }

  async function save(e) {
    e.preventDefault();
    saving = true;
    err = '';
    msg = '';
    try {
      const payload = {
        ...form,
        port: Number(form.port),
        vitals_interval_ms: Number(form.vitals_interval_ms),
        process_interval_ms: Number(form.process_interval_ms),
        idle_exit_secs: Number(form.idle_exit_secs),
        mod_idle_secs: Number(form.mod_idle_secs),
        session_idle_mins: Number(form.session_idle_mins),
        chart_points: Number(form.chart_points),
      };
      const res = await apiFetch('/api/settings', { method: 'POST', json: payload });
      form = { ...DEFAULT_UI_PREFS, ...res.settings };
      restartFields = res.restart_fields || [];
      applyUiPrefs(form);
      onApplied(form);
      msg = res.restart_required
        ? `Saved to settings.json. Restart FerroHelm to apply: ${restartFields.join(', ')}.`
        : 'Settings saved and applied immediately.';
    } catch (ex) {
      err = ex.message;
    } finally {
      saving = false;
    }
  }

  async function copyDiag() {
    if (!diag) return;
    try {
      await navigator.clipboard.writeText(JSON.stringify(diag, null, 2));
      copyMsg = 'Copied diagnostics JSON.';
      setTimeout(() => (copyMsg = ''), 2500);
    } catch {
      copyMsg = 'Clipboard unavailable.';
    }
  }

  const landingOptions = [
    ['overview', 'Home & Doctor'],
    ['vitals', 'Live Vitals'],
    ['specs', 'System Specs'],
    ['fleet', 'Fleet Watch'],
    ['processes', 'Processes'],
    ['logs', 'Logs'],
    ['files', 'Files'],
    ['terminal', 'Terminal'],
    ['market', 'Modules'],
  ];

  onMount(load);
</script>

{#if loading}
  <div class="empty mono">Loading settings…</div>
{:else}
  <form onsubmit={save}>
    {#if err}<div class="alert err">{err}</div>{/if}
    {#if msg}<div class="alert ok">{msg}</div>{/if}

    {#if restartFields.length}
      <div class="alert" style="background: var(--warn-soft); color: var(--warn); border-color: rgba(229,169,59,0.35);">
        Saved value differs from active runtime for: <strong class="mono">{restartFields.join(', ')}</strong>. Restart FerroHelm to take effect.
      </div>
    {/if}

    {#if runtime.cli_overrides?.length}
      <div class="alert" style="color: var(--text-muted);">
        Active CLI overrides for this run: <code class="mono">{runtime.cli_overrides.join(', ')}</code>
      </div>
    {/if}

    <div class="card" style="margin-bottom: 14px;">
      <div class="card-head">
        <span class="card-label">Appearance &amp; Typography</span>
        <div style="display: flex; gap: 6px; align-items: center;">
          <span class="badge ok">live preview</span>
          <button class="btn ghost sm" type="button" onclick={resetUiDefaults}>Reset UI</button>
        </div>
      </div>

      <div class="grid grid-3" style="margin-bottom: 12px;">
        <div class="field" style="margin-bottom: 0;">
          <label for="s-theme">Theme</label>
          <select id="s-theme" class="select" bind:value={form.theme} onchange={previewUi}>
            <option value="dark">Dark (Obsidian + Iron)</option>
            <option value="light">Light (Crisp Paper)</option>
            <option value="system">Match System</option>
          </select>
        </div>
        <div class="field" style="margin-bottom: 0;">
          <label for="s-font">UI Font Size</label>
          <select id="s-font" class="select" bind:value={form.font_size} onchange={previewUi}>
            <option value="sm">Compact (12.5px)</option>
            <option value="md">Default (13.5px)</option>
            <option value="lg">Comfortable (14.5px)</option>
            <option value="xl">Large (15.5px)</option>
            <option value="2xl">Extra Large (17px)</option>
            <option value="3xl">Huge (19px)</option>
          </select>
        </div>
        <div class="field" style="margin-bottom: 0;">
          <label for="s-density">Layout Density</label>
          <select id="s-density" class="select" bind:value={form.density} onchange={previewUi}>
            <option value="comfortable">Comfortable</option>
            <option value="compact">Compact (dense tables)</option>
          </select>
        </div>
      </div>

      <div class="field">
        <span style="font-size: 12px; color: var(--text-muted); font-weight: 500;">Accent Color</span>
        <div style="display: flex; flex-wrap: wrap; gap: 8px;">
          {#each ACCENT_PRESETS as preset (preset.id)}
            <button
              type="button"
              class={`swatch ${form.accent_color === preset.id ? 'active' : ''}`}
              onclick={() => { form.accent_color = preset.id; previewUi(); }}
            >
              <span class="swatch-dot" style={`background: ${preset.dark};`}></span>
              <span>{preset.label}</span>
            </button>
          {/each}
        </div>
      </div>

      <div class="grid grid-3">
        <div class="field" style="margin-bottom: 0;">
          <label for="s-radius">Corner Style</label>
          <select id="s-radius" class="select" bind:value={form.corner_radius} onchange={previewUi}>
            <option value="sharp">Sharp (4px)</option>
            <option value="default">Default (8px)</option>
            <option value="rounded">Rounded (12px)</option>
          </select>
        </div>
        <div class="field" style="margin-bottom: 0;">
          <label for="s-temp">Temperature Unit</label>
          <select id="s-temp" class="select" bind:value={form.temp_unit} onchange={previewUi}>
            <option value="c">Celsius (°C)</option>
            <option value="f">Fahrenheit (°F)</option>
          </select>
        </div>
        <div class="field" style="margin-bottom: 0;">
          <label for="s-clock">Clock Format</label>
          <select id="s-clock" class="select" value={form.clock_24h ? '24' : '12'} onchange={(e) => { form.clock_24h = e.currentTarget.value === '24'; previewUi(); }}>
            <option value="24">24-hour (14:30)</option>
            <option value="12">12-hour (2:30 PM)</option>
          </select>
        </div>
      </div>

      <label style="display: flex; align-items: center; gap: 8px; font-size: 12.5px; color: var(--text-muted); cursor: pointer; margin-top: 12px;">
        <input type="checkbox" bind:checked={form.reduce_motion} onchange={previewUi} />
        <span>Reduce motion &amp; UI transitions (great for low-power clients / accessibility)</span>
      </label>
    </div>

    <div class="card" style="margin-bottom: 14px;">
      <div class="card-head">
        <span class="card-label">Navigation &amp; External Modules</span>
        <span class="badge ok">live preview</span>
      </div>
      <div class="grid grid-3" style="margin-bottom: 12px;">
        <div class="field" style="margin-bottom: 0;">
          <label for="s-grouping">Sidebar Module Grouping</label>
          <select id="s-grouping" class="select" bind:value={form.sidebar_grouping} onchange={previewUi}>
            <option value="category">Integrated by Category</option>
            <option value="separate">Separate "External Modules" section</option>
          </select>
        </div>
        <div class="field" style="margin-bottom: 0;">
          <label for="s-landing">Default Landing View</label>
          <select id="s-landing" class="select" bind:value={form.default_view}>
            {#each landingOptions as [val, lbl]}
              <option value={val}>{lbl}</option>
            {/each}
          </select>
        </div>
        <div class="field" style="margin-bottom: 0;">
          <label for="s-pts">Default Chart History Window</label>
          <select id="s-pts" class="select" bind:value={form.chart_points}>
            <option value={30}>30 points</option>
            <option value={60}>60 points</option>
            <option value={120}>120 points</option>
          </select>
        </div>
      </div>
      <div style="display: flex; flex-wrap: wrap; gap: 18px;">
        <label style="display: flex; align-items: center; gap: 8px; font-size: 12.5px; color: var(--text-muted); cursor: pointer;">
          <input type="checkbox" bind:checked={form.highlight_external_modules} onchange={previewUi} />
          <span>Highlight installed external modules in sidebar (<span class="ext-pill" style="margin-left: 0;">ext</span> tag + accent edge)</span>
        </label>
        <label style="display: flex; align-items: center; gap: 8px; font-size: 12.5px; color: var(--text-muted); cursor: pointer;">
          <input type="checkbox" bind:checked={form.sidebar_compact} onchange={previewUi} />
          <span>Compact icon-only sidebar rail on desktop</span>
        </label>
      </div>
    </div>

    <div class="grid grid-2" style="margin-bottom: 14px;">
      <div class="card">
        <div class="card-head">
          <span class="card-label">Server &amp; Network</span>
          <span class="badge mono">{runtime.bind_host}:{runtime.port}</span>
        </div>

        {#if runtime.socket_activated}
          <p style="margin: 0 0 10px; font-size: 12px; color: var(--warn);">
            Running via <code class="mono">systemd</code> socket activation — active port is controlled by <code class="mono">ferrohelm.socket</code>.
          </p>
        {/if}

        <div class="grid grid-2">
          <div class="field">
            <label for="s-host">Bind IP Address</label>
            <input id="s-host" class="input mono" bind:value={form.bind_host} placeholder="127.0.0.1" required />
          </div>
          <div class="field">
            <label for="s-port">Port (1–65535)</label>
            <input id="s-port" class="input mono" type="number" min="1" max="65535" bind:value={form.port} required />
          </div>
        </div>

        <div class="field">
          <label for="s-root">File Manager Root Path</label>
          <input id="s-root" class="input mono" bind:value={form.file_root} required />
        </div>

        <label style="display: flex; align-items: center; gap: 8px; font-size: 12.5px; color: var(--text-muted); cursor: pointer;">
          <input type="checkbox" bind:checked={form.secure_cookie} disabled={runtime.tls_active} />
          <span>Mark session cookie <code class="mono">Secure</code> (enable behind HTTPS / reverse proxy)</span>
        </label>

        <div class="mono" style="font-size: 11px; color: var(--text-dim); margin-top: 10px;">
          Config file: {runtime.data_dir}/settings.json
        </div>
      </div>

      <div class="card">
        <div class="card-head">
          <span class="card-label">Update Timings, Idle &amp; Registry</span>
          <span class="badge ok">live apply</span>
        </div>

        <div class="field">
          <label for="s-vitals">Vitals Telemetry SSE Interval (ms, 500–30000)</label>
          <input id="s-vitals" class="input mono" type="number" min="500" max="30000" step="100" bind:value={form.vitals_interval_ms} required />
        </div>

        <div class="field">
          <label for="s-proc">Processes Auto-Refresh Interval (ms, 1000–60000)</label>
          <input id="s-proc" class="input mono" type="number" min="1000" max="60000" step="250" bind:value={form.process_interval_ms} required />
        </div>

        <div class="grid grid-2">
          <div class="field">
            <label for="s-mod-idle">Module Idle Exit (s, 0=never)</label>
            <input id="s-mod-idle" class="input mono" type="number" min="0" max="86400" bind:value={form.mod_idle_secs} required />
          </div>
          <div class="field">
            <label for="s-core-idle">Core Idle Exit (s, 0=never)</label>
            <input id="s-core-idle" class="input mono" type="number" min="0" max="86400" bind:value={form.idle_exit_secs} required />
          </div>
        </div>

        <div class="field">
          <label for="s-sess-idle">Session Inactivity Logout (min, 0=off)</label>
          <select id="s-sess-idle" class="select mono" bind:value={form.session_idle_mins}>
            <option value={0}>Off (12h session only)</option>
            <option value={5}>5 minutes</option>
            <option value={15}>15 minutes</option>
            <option value={30}>30 minutes</option>
            <option value={60}>60 minutes</option>
            <option value={120}>120 minutes</option>
            <option value={240}>240 minutes</option>
          </select>
        </div>

        <div class="field" style="margin-bottom: 0;">
          <label for="s-reg">Module Registry URL (optional HTTPS index.json)</label>
          <input id="s-reg" class="input mono" bind:value={form.registry_url} placeholder="https://..." />
        </div>
      </div>
    </div>

    <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap; margin-bottom: 16px;">
      <button class="btn primary" type="submit" disabled={saving || !isAdmin} title={!isAdmin ? 'Admin role required to save server settings' : ''}>
        {saving ? 'Saving…' : 'Save Settings'}
      </button>
      <button class="btn" type="button" onclick={load} disabled={saving}>Reload</button>
      {#if !isAdmin}
        <span class="badge warn">Read-only (admin role required to save)</span>
      {/if}
      {#if form.ignored_doctor_checks?.length && isAdmin}
        <button class="btn sm" style="margin-left: auto;" type="button" onclick={restoreAllDoctorChecks}>
          Restore {form.ignored_doctor_checks.length} ignored Doctor check(s)
        </button>
      {/if}
    </div>
  </form>

  {#if diag}
    <div class="card" id="fh-diag-card">
      <div class="card-head">
        <span class="card-label">Self-Diagnostics &amp; Helper Status</span>
        <div style="display: flex; gap: 6px; align-items: center;">
          <span class={`badge ${diag.helper?.available ? 'ok' : 'warn'}`}>
            helper: {diag.helper?.available ? 'connected' : diag.helper?.supported ? 'offline' : 'n/a'}
          </span>
          <button class="btn sm" type="button" onclick={copyDiag}>Copy JSON</button>
          <a class="btn sm" href="/api/system/support-bundle" download="ferrohelm-support-bundle.tar.gz">Support Bundle</a>
        </div>
      </div>
      {#if copyMsg}<div class="alert ok">{copyMsg}</div>{/if}
      <div class="grid grid-4">
        <div>
          <div class="card-label">PID / Uptime</div>
          <div class="mono" style="font-size: 13px; margin-top: 2px;">{diag.pid} · {fmtUptime(diag.uptime_ms / 1000)}</div>
        </div>
        <div>
          <div class="card-label">Memory (RSS / Vm)</div>
          <div class="mono" style="font-size: 13px; margin-top: 2px;">
            {diag.rss_kb ? `${(diag.rss_kb / 1024).toFixed(2)} MB` : '—'} / {diag.vm_size_kb ? `${(diag.vm_size_kb / 1024).toFixed(1)} MB` : '—'}
          </div>
        </div>
        <div>
          <div class="card-label">Streams / Threads</div>
          <div class="mono" style="font-size: 13px; margin-top: 2px;">{diag.active_streams} live · {diag.threads} thr</div>
        </div>
        <div>
          <div class="card-label">Audit Chain</div>
          <div class="mono" style="font-size: 13px; margin-top: 2px;">{diag.audit_chain?.ok ? `OK (${diag.audit_chain.count})` : 'BROKEN'}</div>
        </div>
      </div>
    </div>
  {/if}
{/if}
