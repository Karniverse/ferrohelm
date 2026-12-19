<script>
  import { onMount } from 'svelte';
  import { apiFetch } from '../lib/api.js';

  let { onApplied = () => {} } = $props();

  let form = $state({
    bind_host: '127.0.0.1',
    port: 9090,
    file_root: '',
    vitals_interval_ms: 1500,
    process_interval_ms: 3000,
    idle_exit_secs: 0,
    mod_idle_secs: 180,
    secure_cookie: false,
    theme: 'dark',
    registry_url: '',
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

  let loading = $state(true);
  let saving = $state(false);
  let err = $state('');
  let msg = $state('');
  let restartFields = $state([]);

  function applyTheme(choice) {
    if (choice === 'system') {
      const light = window.matchMedia('(prefers-color-scheme: light)').matches;
      document.documentElement.dataset.theme = light ? 'light' : 'dark';
    } else {
      document.documentElement.dataset.theme = choice;
    }
    localStorage.setItem('fh-theme', choice);
  }

  async function load() {
    loading = true;
    err = '';
    try {
      const data = await apiFetch('/api/settings');
      form = { ...data.settings };
      runtime = { ...data.runtime };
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
      };
      const res = await apiFetch('/api/settings', { method: 'POST', json: payload });
      form = { ...res.settings };
      restartFields = res.restart_fields || [];
      applyTheme(form.theme);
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

    <div class="grid grid-2" style="margin-bottom: 14px;">
      <div class="card">
        <div class="card-head">
          <span class="card-label">Server & Network</span>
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
          <span class="card-label">Update Timings & Idle Behavior</span>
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
            <label for="s-mod-idle">External Module Idle Exit (s, 0=never)</label>
            <input id="s-mod-idle" class="input mono" type="number" min="0" max="86400" bind:value={form.mod_idle_secs} required />
          </div>
          <div class="field">
            <label for="s-core-idle">Core Idle Exit (s, 0=never)</label>
            <input id="s-core-idle" class="input mono" type="number" min="0" max="86400" bind:value={form.idle_exit_secs} required />
          </div>
        </div>
      </div>
    </div>

    <div class="card" style="margin-bottom: 14px;">
      <div class="card-head">
        <span class="card-label">Appearance & Module Registry</span>
      </div>
      <div class="grid grid-2">
        <div class="field" style="margin-bottom: 0;">
          <label for="s-theme">Theme</label>
          <select id="s-theme" class="select" bind:value={form.theme}>
            <option value="dark">Dark (Obsidian + Iron)</option>
            <option value="light">Light</option>
            <option value="system">Match System</option>
          </select>
        </div>
        <div class="field" style="margin-bottom: 0;">
          <label for="s-reg">Module Registry URL (optional HTTPS index.json)</label>
          <input id="s-reg" class="input mono" bind:value={form.registry_url} placeholder="https://..." />
        </div>
      </div>
    </div>

    <div style="display: flex; align-items: center; gap: 8px;">
      <button class="btn primary" type="submit" disabled={saving}>
        {saving ? 'Saving…' : 'Save Settings'}
      </button>
      <button class="btn" type="button" onclick={load} disabled={saving}>Reload</button>
    </div>
  </form>
{/if}
