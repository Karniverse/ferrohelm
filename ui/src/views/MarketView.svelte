<script>
  import { onMount } from 'svelte';
  import { apiFetch } from '../lib/api.js';

  let { onRefreshModules = () => {}, onOpenModule = () => {} } = $props();

  let builtin = $state([]);
  let installed = $state([]);
  let trustedKeys = $state([]);
  let catalog = $state([]);
  let registryNote = $state('');
  let err = $state('');
  let msg = $state('');

  // Key trust & install form
  let newKey = $state('');
  let shaInput = $state('');
  let sigInput = $state('');
  let bundleFile = $state(null);
  let registryModules = $state([]);
  let regBusy = $state(false);
  let busy = $state(false);
  let pendingConfirm = $state(null); // { kind: 'key'|'mod', id, label }

  async function fetchRegistry() {
    regBusy = true;
    err = '';
    msg = '';
    try {
      const data = await apiFetch('/api/market/registry');
      registryModules = data.modules || [];
      msg = `Fetched ${registryModules.length} compatible module(s) from registry.`;
    } catch (ex) {
      err = ex.message;
    } finally {
      regBusy = false;
    }
  }

  async function installRemote(item) {
    busy = true;
    err = '';
    msg = '';
    try {
      const res = await apiFetch('/api/market/install-remote', {
        method: 'POST',
        json: { url: item.url, sha256: item.sha256, signature: item.signature },
      });
      msg = `Verified & installed "${res.manifest.id}" v${res.manifest.version} from registry.`;
      await load();
    } catch (ex) {
      err = ex.message;
    } finally {
      busy = false;
    }
  }

  async function load() {
    err = '';
    try {
      const data = await apiFetch('/api/market');
      builtin = data.builtin || [];
      installed = data.installed || [];
      trustedKeys = data.trusted_keys || [];
      catalog = data.catalog || [];
      registryNote = data.registry_note || '';
      onRefreshModules();
    } catch (e) {
      err = e.message;
    }
  }

  async function addKey(e) {
    e.preventDefault();
    err = '';
    msg = '';
    try {
      await apiFetch('/api/market/keys', { method: 'POST', json: { public_key_hex: newKey.trim() } });
      newKey = '';
      msg = 'Trusted Ed25519 signing key added.';
      await load();
    } catch (ex) {
      err = ex.message;
    }
  }

  async function removeKey(key) {
    pendingConfirm = { kind: 'key', id: key, label: `Remove trusted signing key ${key.slice(0, 12)}…?` };
  }

  async function doRemoveKey(key) {
    pendingConfirm = null;
    err = '';
    try {
      await apiFetch('/api/market/keys', { method: 'DELETE', json: { public_key_hex: key } });
      await load();
    } catch (ex) {
      err = ex.message;
    }
  }

  async function installBundle(e) {
    e.preventDefault();
    if (!bundleFile) {
      err = 'Select a .tar.gz module bundle first.';
      return;
    }
    busy = true;
    err = '';
    msg = '';
    try {
      const buf = await bundleFile.arrayBuffer();
      const qs = new URLSearchParams({
        sha256: shaInput.trim(),
        sig: sigInput.trim(),
      });
      const res = await apiFetch(`/api/market/install?${qs}`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/octet-stream' },
        body: buf,
      });
      msg = `Verified & installed "${res.manifest.id}" v${res.manifest.version}.`;
      shaInput = '';
      sigInput = '';
      bundleFile = null;
      await load();
    } catch (ex) {
      err = ex.message;
    } finally {
      busy = false;
    }
  }

  async function stopMod(id) {
    err = '';
    msg = '';
    try {
      await apiFetch(`/api/market/stop/${encodeURIComponent(id)}`, { method: 'POST' });
      msg = `Stopped "${id}" (0 MB idle).`;
      await load();
    } catch (ex) {
      err = ex.message;
    }
  }

  async function uninstallMod(id) {
    pendingConfirm = { kind: 'mod', id, label: `Uninstall external module "${id}"?` };
  }

  async function doUninstallMod(id) {
    pendingConfirm = null;
    err = '';
    msg = '';
    try {
      await apiFetch(`/api/market/uninstall/${encodeURIComponent(id)}`, { method: 'POST' });
      msg = `Uninstalled "${id}".`;
      await load();
    } catch (ex) {
      err = ex.message;
    }
  }

  async function readSigFile(ev) {
    const f = ev.target.files?.[0];
    if (!f) return;
    sigInput = (await f.text()).trim();
    ev.target.value = '';
  }

  onMount(load);
  const groups = $derived([...new Set(catalog.map((c) => c.category))]);
</script>

{#if err}<div class="alert err">{err}</div>{/if}
{#if msg}<div class="alert ok">{msg}</div>{/if}
{#if pendingConfirm}
  <div class="alert" style="display:flex;align-items:center;gap:10px;border-color:var(--warn);background:var(--warn-soft);">
    <span style="flex:1;">{pendingConfirm.label}</span>
    <button class="btn danger sm" onclick={() => pendingConfirm.kind === 'key' ? doRemoveKey(pendingConfirm.id) : doUninstallMod(pendingConfirm.id)}>Confirm</button>
    <button class="btn sm" onclick={() => (pendingConfirm = null)}>Cancel</button>
  </div>
{/if}

<div class="card" style="margin-bottom: 14px;">
  <div class="card-head">
    <span class="card-label">Installed External Modules</span>
    <span class="badge ok mono">{installed.length} installed</span>
  </div>
  {#if !installed.length}
    <p style="margin: 0; font-size: 12.5px; color: var(--text-muted);">
      No external modules installed yet. Add a trusted Ed25519 key and upload a signed <code class="mono">.tar.gz</code> bundle below (built with <code class="mono">fh-sign pack</code>).
    </p>
  {:else}
    <div class="grid grid-3">
      {#each installed as mod (mod.id)}
        <div style="background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 10px 12px;">
          <div style="display: flex; align-items: center; justify-content: space-between; gap: 6px;">
            <strong style="font-size: 13px;">{mod.name}</strong>
            <span class={`badge mono ${mod.running ? 'ok' : ''}`}>
              {mod.running ? `PID ${mod.pid}` : '0 MB idle'}
            </span>
          </div>
          <div class="mono" style="font-size: 11px; color: var(--text-muted); margin-top: 2px;">
            {mod.id} · v{mod.version} · idle {mod.idle_timeout_secs}s
          </div>
          <p style="font-size: 12px; color: var(--text-muted); margin: 6px 0 8px;">{mod.description}</p>
          <div style="display: flex; gap: 4px; flex-wrap: wrap; margin-bottom: 10px;">
            {#each [...new Set(mod.capabilities.map((c) => c.kind))] as kind}
              <span
                class="badge warn mono"
                title={mod.capabilities.filter((c) => c.kind === kind && c.path).map((c) => c.path).join(', ') || kind}
              >{kind}</span>
            {/each}
          </div>
          <div style="display: flex; gap: 6px;">
            <button class="btn primary sm" onclick={() => onOpenModule(mod.id)}>Open</button>
            {#if mod.running}
              <button class="btn sm" onclick={() => stopMod(mod.id)}>Stop</button>
            {/if}
            <button class="btn danger sm" onclick={() => uninstallMod(mod.id)}>Remove</button>
          </div>
        </div>
      {/each}
    </div>
  {/if}
</div>

<div class="grid grid-2" style="margin-bottom: 14px;">
  <form class="card" onsubmit={installBundle}>
    <div class="card-head">
      <span class="card-label">Install Signed Module Bundle</span>
      <span class="badge accent">SHA-256 + Ed25519</span>
    </div>
    <div class="field">
      <label for="fh-bundle">Bundle (.tar.gz)</label>
      <input id="fh-bundle" class="input" type="file" accept=".gz,.tgz" onchange={(e) => (bundleFile = e.target.files?.[0] || null)} required />
    </div>
    <div class="field">
      <label for="fh-sha">Expected SHA-256 (64 hex)</label>
      <input id="fh-sha" class="input mono" bind:value={shaInput} placeholder="from fh-sign pack output" required />
    </div>
    <div class="field">
      <label for="fh-sig">Ed25519 Signature (128 hex)</label>
      <div style="display: flex; gap: 6px;">
        <input id="fh-sig" class="input mono" bind:value={sigInput} placeholder="paste or load .sig" required />
        <label class="btn sm" style="cursor: pointer;">
          .sig
          <input type="file" accept=".sig,.txt" style="display: none;" onchange={readSigFile} />
        </label>
      </div>
    </div>
    <button class="btn primary sm" type="submit" disabled={busy}>
      {busy ? 'Verifying & Installing…' : 'Verify & Install'}
    </button>
  </form>

  <div class="card">
    <div class="card-head">
      <span class="card-label">Trusted Ed25519 Signing Keys</span>
      <span class="badge mono">{trustedKeys.length}</span>
    </div>
    <form onsubmit={addKey} style="display: flex; gap: 6px; margin-bottom: 10px;">
      <input class="input mono" bind:value={newKey} placeholder="64-hex Ed25519 public key" required />
      <button class="btn sm primary" type="submit">Trust</button>
    </form>
    {#if !trustedKeys.length}
      <div style="font-size: 12px; color: var(--text-muted);">No trusted public keys configured yet. Installs are rejected until a key is trusted.</div>
    {:else}
      <div style="display: flex; flex-direction: column; gap: 6px;">
        {#each trustedKeys as k}
          <div style="display: flex; align-items: center; gap: 8px; background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 6px 8px;">
            <span class="mono" style="font-size: 11px; overflow: hidden; text-overflow: ellipsis; flex: 1;" title={k}>{k}</span>
            <button class="btn danger sm" onclick={() => removeKey(k)}>Del</button>
          </div>
        {/each}
      </div>
    {/if}
  </div>
</div>

<div class="card" style="margin-bottom: 14px;">
  <div class="card-head">
    <span class="card-label">Remote Module Registry (index.json)</span>
    <button class="btn sm primary" onclick={fetchRegistry} disabled={regBusy}>
      {regBusy ? 'Fetching…' : 'Fetch Registry'}
    </button>
  </div>
  {#if !registryModules.length}
    <p style="margin: 0; font-size: 12.5px; color: var(--text-muted);">
      Set an HTTPS <code class="mono">registry_url</code> in <strong>Settings</strong> and click <strong>Fetch Registry</strong> to browse and install signed modules for this host.
    </p>
  {:else}
    <div class="grid grid-3">
      {#each registryModules as item (item.id + item.version)}
        <div style="background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 10px 12px;">
          <div style="display:flex;justify-content:space-between;align-items:center;">
            <strong>{item.name}</strong>
            <span class="badge mono">v{item.version}</span>
          </div>
          <p style="font-size:12px;color:var(--text-muted);margin:5px 0 8px;">{item.description}</p>
          <button class="btn primary sm" disabled={busy} onclick={() => installRemote(item)}>Verify & Install</button>
        </div>
      {/each}
    </div>
  {/if}
</div>

<div class="card" style="margin-bottom: 14px;">
  <div class="card-head">
    <span class="card-label">Tier 1 — Built-in Modules</span>
    <span class="badge ok">{builtin.filter((m) => m.enabled).length} / {builtin.length} compiled</span>
  </div>
  <div class="grid grid-3">
    {#each builtin as mod (mod.id)}
      <div style="background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 10px 12px;">
        <div style="display: flex; align-items: center; justify-content: space-between; gap: 6px;">
          <strong style="font-size: 13px;">{mod.name}</strong>
          <span class={`badge ${mod.enabled ? 'ok' : ''}`}>{mod.enabled ? 'built-in' : 'disabled'}</span>
        </div>
        <div class="mono" style="font-size: 11px; color: var(--text-muted); margin-top: 2px;">{mod.id} · v{mod.version}</div>
        <p style="font-size: 12px; color: var(--text-muted); margin: 6px 0 0;">{mod.description}</p>
      </div>
    {/each}
  </div>
</div>

<div class="card">
  <div class="card-head">
    <span class="card-label">Tier 2 — Roadmap Module Catalog</span>
    <span class="badge accent">On-demand binaries</span>
  </div>
  {#if registryNote}
    <p style="margin: 0 0 12px; font-size: 12.5px; color: var(--text-muted);">{registryNote}</p>
  {/if}
  {#each groups as group}
    <h4 style="margin: 14px 0 8px; font-size: 11.5px; text-transform: uppercase; letter-spacing: 0.06em; color: var(--text-muted);">
      {group}
    </h4>
    <div class="grid grid-3">
      {#each catalog.filter((c) => c.category === group) as mod (mod.id)}
        <div style="background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 10px 12px;">
          <div style="display: flex; align-items: center; justify-content: space-between; gap: 6px;">
            <strong style="font-size: 13px;">{mod.id}</strong>
            <span class="badge">0 MB idle</span>
          </div>
          <p style="font-size: 12px; color: var(--text-muted); margin: 5px 0 8px;">{mod.description}</p>
          <div style="display: flex; gap: 4px; flex-wrap: wrap;">
            {#each mod.os as os}
              <span class="badge mono">{os}</span>
            {/each}
            {#each mod.capabilities as cap}
              <span class="badge warn mono">{cap}</span>
            {/each}
          </div>
        </div>
      {/each}
    </div>
  {/each}
</div>
