<script>
  import { onMount } from 'svelte';
  import { apiFetch } from '../lib/api.js';

  let { session = null, onStatusChanged = () => {} } = $props();
  const isAdmin = $derived((session?.role || 'viewer') === 'admin');
  const isOperator = $derived(['admin', 'operator'].includes(session?.role || 'viewer'));

  let loading = $state(true);
  let checking = $state(false);
  let saving = $state(false);
  let applying = $state(false);
  let err = $state('');
  let msg = $state('');
  let confirmTag = $state('');
  let expandedTag = $state('');
  let modBusy = $state('');
  let modRegistry = $state([]);
  let modRegistryFetched = $state(false);
  let modUpdatesAvail = $state(0);
  let modRegistryUrl = $state('');
  let allowUnsignedOfficial = $state(false);

  async function checkModuleUpdates(silent = false) {
    try {
      const res = await apiFetch('/api/market/registry?source=github');
      modRegistry = res.modules || [];
      modUpdatesAvail = Number(res.updates_available || 0);
      modRegistryUrl = res.source_url || '';
      modRegistryFetched = true;
    } catch (e) {
      if (!silent) err = `Module update check failed: ${e.message}`;
    }
  }

  async function updateOneModule(item) {
    modBusy = item.id;
    err = '';
    msg = '';
    try {
      const res = await apiFetch('/api/market/install-remote', {
        method: 'POST',
        json: {
          url: item.url,
          sha256: item.sha256,
          signature: item.signature || '',
          allow_unsigned_official: !item.signature && allowUnsignedOfficial,
        },
      });
      msg = `Updated module "${res.manifest.id}" to v${res.manifest.version} (state preserved).`;
      await checkModuleUpdates(true);
    } catch (ex) {
      err = ex.message;
    } finally {
      modBusy = '';
    }
  }

  async function updateAllModules() {
    const list = modRegistry.filter((m) => m.update_available);
    if (!list.length) return;
    modBusy = '__all__';
    err = '';
    msg = '';
    let ok = 0;
    for (const item of list) {
      try {
        await apiFetch('/api/market/install-remote', {
          method: 'POST',
          json: {
            url: item.url,
            sha256: item.sha256,
            signature: item.signature || '',
            allow_unsigned_official: !item.signature && allowUnsignedOfficial,
          },
        });
        ok += 1;
      } catch (ex) {
        err = `Failed updating ${item.id}: ${ex.message}`;
        break;
      }
    }
    if (ok > 0) msg = `Updated ${ok} module(s) cleanly (settings & state preserved).`;
    await checkModuleUpdates(true);
    modBusy = '';
  }

  let data = $state({
    current_version: '0.1.0',
    os: '',
    arch: '',
    helper_available: false,
    can_auto_apply: false,
    manual_command: '',
    settings: {
      update_check_enabled: true,
      update_channel: 'beta',
      update_check_interval_hours: 24,
      update_auto_apply: false,
      update_notify_banner: true,
    },
    state: {
      last_checked_ms: 0,
      latest_tag: '',
      latest_name: '',
      latest_published_at: '',
      installed_tag: '',
      installed_published_at: '',
      update_available: false,
      releases: [],
      last_error: null,
      last_apply_message: null,
    },
  });

  // Editable form state synced from server settings
  let form = $state({
    update_check_enabled: true,
    update_channel: 'beta',
    update_check_interval_hours: 24,
    update_auto_apply: false,
    update_notify_banner: true,
  });

  function syncFromPayload(payload) {
    data = payload;
    if (payload?.settings) {
      form = { ...payload.settings };
    }
    onStatusChanged(payload);
  }

  function fmtTime(ms) {
    if (!ms) return 'Never checked';
    try {
      return new Date(ms).toLocaleString();
    } catch {
      return String(ms);
    }
  }

  function fmtIsoDate(iso) {
    if (!iso) return '—';
    try {
      return new Date(iso).toLocaleString();
    } catch {
      return iso;
    }
  }

  function manualCmdFor(tag) {
    const t = (tag || data.state?.latest_tag || (form.update_channel === 'stable' ? 'auto' : 'beta')).trim();
    return `curl -fsSL https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh | sudo sh -s -- --version ${t}`;
  }

  async function copyCmd(text) {
    try {
      await navigator.clipboard.writeText(text);
      msg = 'Copied update command to clipboard.';
    } catch {
      err = 'Could not copy to clipboard — select the command manually.';
    }
  }

  async function load() {
    loading = true;
    err = '';
    try {
      const res = await apiFetch('/api/updates/status');
      syncFromPayload(res);
    } catch (e) {
      err = e.message;
    } finally {
      loading = false;
    }
  }

  async function checkNow() {
    checking = true;
    err = '';
    msg = '';
    try {
      const res = await apiFetch('/api/updates/check', { method: 'POST' });
      syncFromPayload(res);
      await checkModuleUpdates(true);
      if (res.state?.last_error) {
        err = res.state.last_error;
      } else if (res.state?.update_available) {
        msg = `Update available: ${res.state.latest_tag}`;
      } else {
        msg = `Checked ${res.state?.releases?.length || 0} release(s) — FerroHelm is up to date.`;
      }
    } catch (e) {
      err = e.message;
    } finally {
      checking = false;
    }
  }

  async function saveSettings(e) {
    e.preventDefault();
    saving = true;
    err = '';
    msg = '';
    try {
      const res = await apiFetch('/api/updates/settings', {
        method: 'POST',
        json: {
          update_check_enabled: Boolean(form.update_check_enabled),
          update_channel: form.update_channel,
          update_check_interval_hours: Number(form.update_check_interval_hours),
          update_auto_apply: Boolean(form.update_auto_apply),
          update_notify_banner: Boolean(form.update_notify_banner),
        },
      });
      syncFromPayload(res);
      msg = 'Update checker settings saved.';
    } catch (ex) {
      err = ex.message;
    } finally {
      saving = false;
    }
  }

  async function applyUpdate(tag) {
    applying = true;
    confirmTag = '';
    err = '';
    msg = '';
    try {
      const res = await apiFetch('/api/updates/apply', {
        method: 'POST',
        json: { tag },
      });
      msg = res.message || `Update to ${tag} started. A Reload UI banner will appear automatically once restarted.`;
      window.dispatchEvent(new CustomEvent('fh:update-started'));
      await load();
    } catch (ex) {
      err = ex.message;
    } finally {
      applying = false;
    }
  }

  onMount(() => {
    load();
    checkModuleUpdates(true);
  });

  const releases = $derived(data.state?.releases || []);
  const moduleUpdates = $derived(modRegistry.filter((m) => m.update_available));
  const installedFromReg = $derived(modRegistry.filter((m) => m.installed_version));
  const latestTag = $derived(data.state?.latest_tag || '');
  const updateAvail = $derived(Boolean(data.state?.update_available));
</script>

{#if err}<div class="alert err">{err}</div>{/if}
{#if msg}<div class="alert ok">{msg}</div>{/if}

{#if confirmTag}
  <div class="alert" style="display:flex;align-items:center;gap:10px;flex-wrap:wrap;border-color:var(--warn);background:var(--warn-soft);">
    <span style="flex:1;min-width:220px;">
      Install FerroHelm <strong>{confirmTag}</strong>? Existing settings, auth, audit log, and installed modules are preserved; the service restarts briefly (~10s).
    </span>
    <button class="btn primary sm" disabled={applying} onclick={() => applyUpdate(confirmTag)}>
      {applying ? 'Starting…' : `Confirm Update to ${confirmTag}`}
    </button>
    <button class="btn sm" onclick={() => (confirmTag = '')}>Cancel</button>
  </div>
{/if}

<div class="grid grid-3" style="margin-bottom: 14px;">
  <div class="card">
    <div class="card-head">
      <span class="card-label">Installed Version</span>
      <span class="badge mono">{data.os}/{data.arch}</span>
    </div>
    <div class="mono" style="font-size: 24px; font-weight: 700;">v{data.current_version}</div>
    <div style="font-size: 12px; color: var(--text-muted); margin-top: 6px;">
      {#if data.state?.installed_tag}
        Last applied tag: <span class="mono">{data.state.installed_tag}</span>
      {:else}
        Channel: <span class="mono">{data.settings?.update_channel}</span>
      {/if}
    </div>
    <div style="margin-top: 8px;">
      <span class={`badge ${data.can_auto_apply ? 'ok' : 'warn'}`}>
        {data.can_auto_apply ? 'One-click updater ready' : data.os === 'linux' ? 'Helper unavailable (manual CLI)' : 'Manual update (Windows)'}
      </span>
    </div>
  </div>

  <div class="card">
    <div class="card-head">
      <span class="card-label">Latest Release</span>
      {#if updateAvail}
        <span class="badge warn">Update Available</span>
      {:else if data.state?.last_checked_ms}
        <span class="badge ok">Up to date</span>
      {:else}
        <span class="badge">Unchecked</span>
      {/if}
    </div>
    <div class="mono" style="font-size: 24px; font-weight: 700;">
      {latestTag || '—'}
    </div>
    <div style="font-size: 12px; color: var(--text-muted); margin-top: 6px;">
      Last checked: {fmtTime(data.state?.last_checked_ms)}
    </div>
    <div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:10px;">
      <button class="btn primary sm" disabled={checking || !isOperator} onclick={checkNow} title={!isOperator ? 'Operator or Admin role required' : ''}>
        {checking ? 'Checking…' : 'Check Now'}
      </button>
      {#if updateAvail && data.can_auto_apply && isAdmin && latestTag}
        <button class="btn sm" disabled={applying} onclick={() => (confirmTag = latestTag)}>
          Update to {latestTag}
        </button>
      {/if}
    </div>
  </div>

  <div class="card">
    <div class="card-head">
      <span class="card-label">Update Policy</span>
      <span class={`badge ${data.settings?.update_check_enabled ? 'ok' : ''}`}>
        {data.settings?.update_check_enabled ? 'Scheduled' : 'Manual only'}
      </span>
    </div>
    <div style="font-size: 13px; margin-bottom: 6px;">
      Check interval:
      <strong class="mono">
        {data.settings?.update_check_interval_hours ? `Every ${data.settings.update_check_interval_hours}h` : 'Manual'}
      </strong>
    </div>
    <div style="font-size: 12px; color: var(--text-muted); display:flex;flex-direction:column;gap:4px;">
      <span>Auto-apply: <strong>{data.settings?.update_auto_apply ? 'Enabled' : 'Disabled'}</strong></span>
      <span>Notification banner: <strong>{data.settings?.update_notify_banner ? 'On' : 'Off'}</strong></span>
    </div>
    {#if data.state?.last_apply_message}
      <div class="mono" style="font-size: 11px; color: var(--text-dim); margin-top: 8px;">
        {data.state.last_apply_message}
      </div>
    {/if}
  </div>
</div>

{#if data.state?.last_error}
  <div class="alert err" style="margin-bottom: 14px;">
    Last update check error: {data.state.last_error}
  </div>
{/if}

<div class="grid grid-2" style="margin-bottom: 14px;">
  <form class="card" onsubmit={saveSettings}>
    <div class="card-head">
      <span class="card-label">Update Checker &amp; Automation Settings</span>
      <span class="badge mono">{isAdmin ? 'Admin' : 'Read-only'}</span>
    </div>
    <div class="field">
      <label style="display:flex;align-items:center;gap:8px;cursor:pointer;">
        <input type="checkbox" bind:checked={form.update_check_enabled} disabled={!isAdmin} />
        Enable scheduled background update checks
      </label>
    </div>
    <div class="grid grid-2">
      <div class="field">
        <label for="upd-chan">Release Channel</label>
        <select id="upd-chan" class="select" bind:value={form.update_channel} disabled={!isAdmin}>
          <option value="beta">Beta (rolling latest)</option>
          <option value="stable">Stable releases only</option>
        </select>
      </div>
      <div class="field">
        <label for="upd-int">Check Schedule</label>
        <select id="upd-int" class="select" bind:value={form.update_check_interval_hours} disabled={!isAdmin}>
          <option value={0}>Manual only</option>
          <option value={1}>Every hour</option>
          <option value={6}>Every 6 hours</option>
          <option value={12}>Every 12 hours</option>
          <option value={24}>Daily (24 hours)</option>
          <option value={168}>Weekly (7 days)</option>
        </select>
      </div>
    </div>
    <div class="field">
      <label style="display:flex;align-items:center;gap:8px;cursor:pointer;">
        <input type="checkbox" bind:checked={form.update_notify_banner} disabled={!isAdmin} />
        Show top update notification banner &amp; sidebar badge when an update is found
      </label>
    </div>
    <div class="field">
      <label style="display:flex;align-items:center;gap:8px;cursor:pointer;">
        <input type="checkbox" bind:checked={form.update_auto_apply} disabled={!isAdmin || !data.can_auto_apply} />
        Auto-apply updates automatically (Linux helper required)
      </label>
      {#if form.update_auto_apply}
        <div style="font-size: 11.5px; color: var(--warn); margin-top: 4px;">
          Heads up: auto-apply triggers a verified self-update via <code class="mono">ferrohelm-helper</code> and briefly restarts FerroHelm without manual confirmation.
        </div>
      {/if}
    </div>
    <button class="btn primary sm" type="submit" disabled={saving || !isAdmin}>
      {saving ? 'Saving…' : 'Save Update Settings'}
    </button>
  </form>

  <div class="card">
    <div class="card-head">
      <span class="card-label">Manual Terminal Update Command</span>
      <button class="btn sm" onclick={() => copyCmd(data.manual_command || manualCmdFor(latestTag))}>Copy</button>
    </div>
    <p style="margin: 0 0 8px; font-size: 12.5px; color: var(--text-muted);">
      Run this on Linux anytime to update directly (preserves existing bind address, port, auth, settings, audit log, and installed modules):
    </p>
    <pre class="mono" style="margin: 0; padding: 10px 12px; background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); font-size: 11.5px; overflow-x: auto; white-space: pre-wrap; word-break: break-all;">{data.manual_command || manualCmdFor(latestTag)}</pre>
    <div style="margin-top: 10px; font-size: 12px; color: var(--text-muted);">
      Update log (non-systemd fallback): <code class="mono">/var/log/ferrohelm-update.log</code> · systemd unit: <code class="mono">journalctl -u 'ferrohelm-self-update-*'</code>
    </div>
  </div>
</div>

<div class="card" style="margin-bottom: 14px;">
  <div class="card-head">
    <span class="card-label">External Module Updates</span>
    <div style="display:flex;gap:6px;align-items:center;flex-wrap:wrap;">
      {#if modUpdatesAvail > 0}
        <span class="badge warn">{modUpdatesAvail} update(s)</span>
        {#if isAdmin}
          <button class="btn primary sm" disabled={Boolean(modBusy)} onclick={updateAllModules}>
            {modBusy === '__all__' ? 'Updating…' : 'Update All Modules'}
          </button>
        {/if}
      {:else if modRegistryFetched && modRegistry.length}
        <span class="badge ok">All installed modules up to date</span>
      {/if}
      <button class="btn sm" disabled={checking || Boolean(modBusy)} onclick={() => checkModuleUpdates(false)}>
        Check Modules
      </button>
    </div>
  </div>
  {#if !modRegistryFetched}
    <div style="font-size:12.5px;color:var(--text-muted);">Checking GitHub Releases module index…</div>
  {:else if !modRegistry.length}
    <p style="margin:0;font-size:12.5px;color:var(--text-muted);">
      Each external module updates independently from <code class="mono" style="font-size:11px;">{modRegistryUrl || 'index-<os>-<arch>.json'}</code> (preserving <code class="mono">state/</code> with zero core downtime). Currently 0 standalone bundles are indexed until the next rolling <code class="mono">beta</code> build completes.
    </p>
  {:else if !moduleUpdates.length}
    <p style="margin:0;font-size:12.5px;color:var(--text-muted);">
      {installedFromReg.length} installed external module(s) checked against GitHub Releases — all are at the latest version. External modules update individually without restarting FerroHelm core.
    </p>
  {:else}
    {#if moduleUpdates.some((m) => !m.signature)}
      <label style="display:inline-flex;align-items:center;gap:6px;font-size:12px;color:var(--text-muted);margin-bottom:8px;cursor:pointer;">
        <input type="checkbox" bind:checked={allowUnsignedOfficial} />
        Allow SHA-256-only official GitHub bundles (until signing key is configured)
      </label>
    {/if}
    <div style="display:flex;flex-direction:column;gap:8px;">
      {#each moduleUpdates as item (item.id)}
        <div style="display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;background:var(--surface-elev);border:1px solid var(--border);border-radius:var(--radius-sm);padding:8px 12px;">
          <div>
            <strong>{item.name}</strong>
            <span class="mono" style="font-size:11.5px;color:var(--text-muted);margin-left:8px;">
              v{item.installed_version} → <strong style="color:var(--accent);">v{item.version}</strong>
            </span>
            <span class={`badge ${item.signature ? 'ok' : 'warn'}`} style="margin-left:6px;">{item.signature ? 'signed' : 'sha256'}</span>
          </div>
          <button class="btn primary sm" disabled={!isAdmin || Boolean(modBusy)} onclick={() => updateOneModule(item)}>
            {modBusy === item.id ? 'Updating…' : `Update to v${item.version}`}
          </button>
        </div>
      {/each}
    </div>
  {/if}
</div>

<div class="card">
  <div class="card-head">
    <span class="card-label">Release Versions &amp; Changelogs</span>
    <span class="badge mono">{releases.length} release(s)</span>
  </div>
  {#if loading && !releases.length}
    <div class="empty">Loading update metadata…</div>
  {:else if !releases.length}
    <div class="empty">
      No release metadata cached yet. Click <strong>Check Now</strong> to fetch versions and changelogs from GitHub Releases.
    </div>
  {:else}
    <div style="display: flex; flex-direction: column; gap: 10px;">
      {#each releases as rel (rel.tag)}
        {@const isExpanded = expandedTag === rel.tag}
        <div style="background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 12px;">
          <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap;">
            <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap;">
              <strong class="mono" style="font-size: 14px;">{rel.tag}</strong>
              {#if rel.name && rel.name !== rel.tag}
                <span style="font-size: 13px; color: var(--text-muted);">{rel.name}</span>
              {/if}
              {#if rel.draft}
                <span class="badge">draft</span>
              {:else if rel.prerelease || rel.tag === 'beta'}
                <span class="badge warn">beta</span>
              {:else}
                <span class="badge ok">stable</span>
              {/if}
              {#if rel.tag === latestTag && updateAvail}
                <span class="badge accent">latest</span>
              {/if}
              <span class="badge mono">{rel.asset_count} assets</span>
              {#if rel.target_commitish}
                <span class="mono" style="font-size: 11px; color: var(--text-dim);">{rel.target_commitish}</span>
              {/if}
            </div>
            <div style="display: flex; align-items: center; gap: 6px; flex-wrap: wrap;">
              <span class="mono" style="font-size: 11px; color: var(--text-dim);">{fmtIsoDate(rel.published_at)}</span>
              <button class="btn sm" onclick={() => (expandedTag = isExpanded ? '' : rel.tag)}>
                {isExpanded ? 'Hide Log' : 'Changelog'}
              </button>
              {#if rel.html_url}
                <a class="btn sm" href={rel.html_url} target="_blank" rel="noopener noreferrer">GitHub ↗</a>
              {/if}
              {#if data.can_auto_apply && isAdmin && !rel.draft}
                <button class="btn primary sm" disabled={applying} onclick={() => (confirmTag = rel.tag)}>
                  Install
                </button>
              {:else if !rel.draft}
                <button class="btn sm" onclick={() => copyCmd(manualCmdFor(rel.tag))}>Copy CLI</button>
              {/if}
            </div>
          </div>
          {#if isExpanded}
            <pre class="mono" style="margin: 10px 0 0; padding: 10px 12px; background: var(--surface); border: 1px solid var(--border); border-radius: var(--radius-sm); font-size: 11.5px; white-space: pre-wrap; word-break: break-word; max-height: 360px; overflow-y: auto;">{rel.body || 'No release notes provided.'}</pre>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
</div>
