<script>
  import { onMount } from 'svelte';
  import { apiFetch } from '../lib/api.js';
  import { SIDEBAR_CATEGORIES, moduleCategory, moduleIcon } from '../lib/prefs.js';

  let { session = null, onRefreshModules = () => {}, onOpenModule = () => {}, onCategoriesChanged = () => {} } = $props();
  const isAdmin = $derived((session?.role || 'viewer') === 'admin');

  let builtin = $state([]);
  let installed = $state([]);
  let trustedKeys = $state([]);
  let catalog = $state([]);
  let moduleCategories = $state({});
  let installCategory = $state('');
  let registryNote = $state('');
  let err = $state('');
  let msg = $state('');

  // Key trust & install form
  let newKey = $state('');
  let shaInput = $state('');
  let sigInput = $state('');
  let bundleFile = $state(null);
  let dragActive = $state(false);
  let search = $state('');
  let activeCategory = $state('all');
  let registryModules = $state([]);
  let registrySourceUrl = $state('');
  let defaultRegistryUrl = $state('');
  let registryErr = $state('');
  let registryFetched = $state(false);
  let allowUnsignedOfficial = $state(false);
  let regBusy = $state(false);
  let busy = $state(false);
  let pendingConfirm = $state(null); // { kind: 'key'|'mod', id, label }
  let updatesAvailable = $derived(registryModules.filter((m) => m.update_available).length);

  async function updateAllModules() {
    const list = registryModules.filter((m) => m.update_available);
    if (!list.length) return;
    busy = true;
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
        err = `Update failed for ${item.id}: ${ex.message}`;
        break;
      }
    }
    if (ok > 0) msg = `Updated ${ok} external module(s) cleanly (state preserved).`;
    await load();
    await fetchRegistry('github', true);
    busy = false;
  }

  async function fetchRegistry(source = '', silent = false) {
    regBusy = true;
    registryErr = '';
    if (!silent) {
      err = '';
      msg = '';
    }
    try {
      const qs = source ? `?source=${encodeURIComponent(source)}` : '';
      const data = await apiFetch(`/api/market/registry${qs}`);
      registryModules = data.modules || [];
      registrySourceUrl = data.source_url || '';
      registryFetched = true;
      if (!silent) {
        msg = registryModules.length
          ? `Loaded ${registryModules.length} compatible module(s) from ${source === 'github' ? 'GitHub Releases' : 'registry'}.`
          : `GitHub Releases index returned 0 module bundles yet (${registrySourceUrl}). Push updated release.yml or download manually.`;
      }
    } catch (ex) {
      if (silent) {
        registryErr = ex.message;
      } else {
        err = ex.message;
      }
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
        json: {
          url: item.url,
          sha256: item.sha256,
          signature: item.signature || '',
          allow_unsigned_official: !item.signature && allowUnsignedOfficial,
          category: installCategory || undefined,
        },
      });
      msg = `Installed "${res.manifest.id}" v${res.manifest.version} from registry.`;
      await load();
      onCategoriesChanged();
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
      moduleCategories = data.module_categories || {};
      defaultRegistryUrl = data.default_registry_url || '';
      registryNote = data.registry_note || '';
      onRefreshModules();
    } catch (e) {
      err = e.message;
    }
  }

  async function changeModuleCategory(id, category) {
    err = '';
    msg = '';
    try {
      const res = await apiFetch('/api/market/category', {
        method: 'POST',
        json: { id, category },
      });
      moduleCategories = res.module_categories || {};
      onCategoriesChanged(moduleCategories);
      msg = `Moved "${id}" to ${category || 'default category'} in sidebar.`;
    } catch (ex) {
      err = ex.message;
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
      if (installCategory) qs.set('category', installCategory);
      const res = await apiFetch(`/api/market/install?${qs}`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/octet-stream' },
        body: buf,
      });
      msg = `Verified & installed "${res.manifest.id}" v${res.manifest.version}.`;
      shaInput = '';
      sigInput = '';
      bundleFile = null;
      installCategory = '';
      await load();
      onCategoriesChanged();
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

  async function ingestFiles(fileList) {
    const files = Array.from(fileList || []);
    let filled = [];
    for (const f of files) {
      const lower = f.name.toLowerCase();
      if (lower.endsWith('.tar.gz') || lower.endsWith('.tgz')) {
        bundleFile = f;
        filled.push(f.name);
      } else if (lower.endsWith('.meta.json') || lower.endsWith('.json')) {
        try {
          const meta = JSON.parse(await f.text());
          if (meta.sha256) shaInput = String(meta.sha256).trim();
          if (meta.signature) sigInput = String(meta.signature).trim();
          filled.push(`${f.name} (sha256 + sig)`);
        } catch {
          err = `Could not parse JSON from ${f.name}.`;
        }
      } else if (lower.endsWith('.sig')) {
        sigInput = (await f.text()).trim();
        filled.push(f.name);
      } else if (lower.endsWith('.pub')) {
        newKey = (await f.text()).trim();
        filled.push(`${f.name} (public key)`);
      }
    }
    if (filled.length) {
      err = '';
      msg = `Loaded: ${filled.join(', ')}`;
    }
  }

  function handleDrop(ev) {
    ev.preventDefault();
    dragActive = false;
    ingestFiles(ev.dataTransfer?.files);
  }

  async function readSigFile(ev) {
    await ingestFiles(ev.target.files);
    ev.target.value = '';
  }

  onMount(async () => {
    await load();
    fetchRegistry('github', true);
  });
  const registryById = $derived(Object.fromEntries(registryModules.map((m) => [m.id, m])));
  const groups = $derived([...new Set(catalog.map((c) => c.category))]);
  const catById = $derived(Object.fromEntries(catalog.map((c) => [c.id, c.category])));
  const q = $derived(search.trim().toLowerCase());
  const filteredInstalled = $derived(
    installed.filter((m) => {
      const catOk = activeCategory === 'all' || catById[m.id] === activeCategory;
      const qOk = !q || m.id.toLowerCase().includes(q) || m.name.toLowerCase().includes(q) || (m.description || '').toLowerCase().includes(q);
      return catOk && qOk;
    }),
  );
  const filteredBuiltin = $derived(
    builtin.filter((m) => !q || m.id.toLowerCase().includes(q) || m.name.toLowerCase().includes(q) || (m.description || '').toLowerCase().includes(q)),
  );
  const visibleGroups = $derived(
    groups.filter((g) => (activeCategory === 'all' || activeCategory === g) && catalog.some((c) => c.category === g && (!q || c.id.toLowerCase().includes(q) || (c.description || '').toLowerCase().includes(q)))),
  );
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

<div class="toolbar">
  <input class="input" style="max-width: 280px;" bind:value={search} placeholder="Search installed, built-in, catalog…" aria-label="Search modules" />
  <div class="pill-row">
    <button class={`pill ${activeCategory === 'all' ? 'active' : ''}`} onclick={() => (activeCategory = 'all')}>All</button>
    {#each groups as g}
      <button class={`pill ${activeCategory === g ? 'active' : ''}`} onclick={() => (activeCategory = g)}>{g}</button>
    {/each}
  </div>
</div>

<div class="card" style="margin-bottom: 14px;">
  <div class="card-head">
    <span class="card-label">Installed External Modules</span>
    <span class="badge ok mono">{installed.length}{catalog.length ? ` / ${catalog.length}` : ''} installed</span>
  </div>
  {#if !filteredInstalled.length}
    <p style="margin: 0; font-size: 12.5px; color: var(--text-muted);">
      {installed.length ? 'No installed modules match your filter.' : 'No external modules installed yet. Drop a signed .tar.gz + .meta.json bundle from dist-modules/<os>-<arch>/ below.'}
    </p>
  {:else}
    <div class="grid grid-3">
      {#each filteredInstalled as mod (mod.id)}
        {@const regUpd = registryById[mod.id]?.update_available ? registryById[mod.id] : null}
        <div style="background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 10px 12px;">
          <div style="display: flex; align-items: center; justify-content: space-between; gap: 6px;">
            <strong style="font-size: 13px; display: inline-flex; align-items: center; gap: 6px;">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="var(--accent)" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d={moduleIcon(mod.id)} />
              </svg>
              {mod.name}
            </strong>
            <div style="display:flex;gap:4px;align-items:center;">
              {#if regUpd}<span class="badge warn mono">v{regUpd.version}</span>{/if}
              <span class={`badge mono ${mod.running ? 'ok' : ''}`}>
                {mod.running ? `PID ${mod.pid}` : '0 MB idle'}
              </span>
            </div>
          </div>
          <div class="mono" style="font-size: 11px; color: var(--text-muted); margin-top: 2px;">
            {mod.id} · v{mod.version} · idle {mod.idle_timeout_secs}s
          </div>
          <p style="font-size: 12px; color: var(--text-muted); margin: 6px 0 8px;">{mod.description}</p>
          <div style="display: flex; align-items: center; gap: 6px; margin-bottom: 8px;">
            <label for={`cat-${mod.id}`} style="font-size: 11px; color: var(--text-dim);">Category</label>
            <select
              id={`cat-${mod.id}`}
              class="select"
              style="padding: 3px 6px; font-size: 11.5px; max-width: 155px;"
              value={moduleCategories[mod.id] || ''}
              onchange={(e) => changeModuleCategory(mod.id, e.currentTarget.value)}
            >
              <option value="">Auto ({moduleCategory(mod.id, {})})</option>
              {#each SIDEBAR_CATEGORIES as cat}
                <option value={cat}>{cat}</option>
              {/each}
            </select>
          </div>
          <div style="display: flex; gap: 4px; flex-wrap: wrap; margin-bottom: 10px;">
            {#each [...new Set(mod.capabilities.map((c) => c.kind))] as kind}
              <span
                class="badge warn mono"
                title={mod.capabilities.filter((c) => c.kind === kind && c.path).map((c) => c.path).join(', ') || kind}
              >{kind}</span>
            {/each}
          </div>
          <div style="display: flex; gap: 6px; flex-wrap: wrap;">
            <button class="btn primary sm" onclick={() => onOpenModule(mod.id)}>Open</button>
            {#if regUpd && isAdmin}
              <button class="btn sm" style="border-color:var(--accent);color:var(--accent);" disabled={busy} onclick={() => installRemote(regUpd)}>
                Update v{regUpd.version}
              </button>
            {/if}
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
    <label
      class={`dropzone ${dragActive ? 'active' : ''}`}
      style="display: block;"
      ondragover={(e) => { e.preventDefault(); dragActive = true; }}
      ondragleave={() => (dragActive = false)}
      ondrop={handleDrop}
    >
      <input type="file" multiple accept=".gz,.tgz,.json,.sig,.pub" style="display: none;" onchange={readSigFile} />
      <div class="dropzone-title">Drop <span class="mono">.tar.gz</span> + <span class="mono">.meta.json</span> (or <span class="mono">.sig</span>) here</div>
      <div class="dropzone-sub">
        {bundleFile ? `Selected: ${bundleFile.name}` : 'Bundles live in dist-modules/<os>-<arch>/ — metadata auto-fills SHA-256 & signature'}
      </div>
    </label>
    <div class="field">
      <label for="fh-sha">Expected SHA-256 (64 hex)</label>
      <div style="display: flex; gap: 6px;">
        <input id="fh-sha" class="input mono" bind:value={shaInput} placeholder="auto-filled from .meta.json" required />
        <label class="btn sm" style="cursor: pointer;">
          .meta.json
          <input type="file" accept=".json" style="display: none;" onchange={readSigFile} />
        </label>
      </div>
    </div>
    <div class="field">
      <label for="fh-sig">Ed25519 Signature (128 hex)</label>
      <div style="display: flex; gap: 6px;">
        <input id="fh-sig" class="input mono" bind:value={sigInput} placeholder="paste or load .sig / .meta.json" required />
        <label class="btn sm" style="cursor: pointer;">
          .sig
          <input type="file" accept=".sig,.txt" style="display: none;" onchange={readSigFile} />
        </label>
      </div>
    </div>
    <div class="field">
      <label for="fh-install-cat">Sidebar Category (optional)</label>
      <select id="fh-install-cat" class="select" bind:value={installCategory}>
        <option value="">Auto (recommended default category)</option>
        {#each SIDEBAR_CATEGORIES as cat}
          <option value={cat}>{cat}</option>
        {/each}
      </select>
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
      <label class="btn sm" style="cursor: pointer;" title="Load ferrohelm-dev.pub">
        .pub
        <input type="file" accept=".pub,.txt" style="display: none;" onchange={readSigFile} />
      </label>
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
    <span class="card-label">GitHub Releases Marketplace &amp; Remote Registry</span>
    <div style="display: flex; gap: 6px; flex-wrap: wrap;">
      {#if updatesAvailable > 0 && isAdmin}
        <button class="btn sm primary" onclick={updateAllModules} disabled={busy}>
          Update All ({updatesAvailable})
        </button>
      {/if}
      <button class="btn sm primary" onclick={() => fetchRegistry('github')} disabled={regBusy}>
        {regBusy ? 'Fetching…' : 'Browse GitHub Releases'}
      </button>
      <button class="btn sm" onclick={() => fetchRegistry('')} disabled={regBusy}>
        Custom Registry
      </button>
      <a class="btn sm" href="https://github.com/Karniverse/ferrohelm/releases/tag/beta" target="_blank" rel="noopener noreferrer">
        Download .tar.gz ↗
      </a>
    </div>
  </div>
  {#if registryErr}
    <div class="alert err" style="margin-bottom:10px;">Auto-fetch from GitHub Releases failed: {registryErr}</div>
  {/if}
  {#if !registryModules.length}
    <p style="margin: 0; font-size: 12.5px; color: var(--text-muted);">
      {#if registryFetched}
        The remote GitHub Releases index (<code class="mono" style="font-size:11px;">{registrySourceUrl || defaultRegistryUrl}</code>) currently lists <strong>0 standalone module bundles</strong>. Once the rolling <code class="mono">beta</code> release is rebuilt with the updated <code class="mono">release.yml</code>, every module (including <code class="mono">containers</code> and <code class="mono">vms</code>) will show an <strong>Install</strong> button right below in <strong>Available External Modules</strong>.
      {:else}
        No separate server needed — click <strong>Browse GitHub Releases</strong> to list standalone module bundles hosted directly on GitHub (<code class="mono" style="font-size:11px;">{defaultRegistryUrl || 'releases/download/beta/index-<os>-<arch>.json'}</code>), or download <code class="mono">.tar.gz</code> files manually from <strong>GitHub Releases → Assets</strong> or local <code class="mono">dist-modules/&lt;os&gt;-&lt;arch&gt;/</code>.
      {/if}
    </p>
  {:else}
    <div style="display:flex;align-items:center;gap:12px;flex-wrap:wrap;margin-bottom:10px;font-size:12px;color:var(--text-muted);">
      <span class="mono" style="font-size:11px;overflow:hidden;text-overflow:ellipsis;">Source: {registrySourceUrl}</span>
      {#if registryModules.some((m) => !m.signature)}
        <label style="display:inline-flex;align-items:center;gap:5px;margin-left:auto;cursor:pointer;">
          <input type="checkbox" bind:checked={allowUnsignedOfficial} />
          Allow SHA-256-only official GitHub bundles (until signing key is set)
        </label>
      {/if}
    </div>
    <div class="grid grid-3">
      {#each registryModules as item (item.id + item.version)}
        {@const isInst = installed.some((m) => m.id === item.id)}
        <div style="background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 10px 12px;">
          <div style="display:flex;justify-content:space-between;align-items:center;gap:6px;">
            <strong>{item.name}</strong>
            <div style="display:flex;gap:4px;align-items:center;">
              <span class={`badge ${item.signature ? 'ok' : 'warn'}`}>{item.signature ? 'signed' : 'sha256'}</span>
              <span class="badge mono">v{item.version}</span>
            </div>
          </div>
          <p style="font-size:12px;color:var(--text-muted);margin:5px 0 8px;">{item.description}</p>
          <div style="display:flex;gap:6px;align-items:center;">
            <button
              class={`btn sm ${isInst ? '' : 'primary'}`}
              disabled={busy || !isAdmin}
              title={!isAdmin ? 'Admin role required' : ''}
              onclick={() => installRemote(item)}
            >{isInst ? 'Reinstall' : 'Install'}</button>
            {#if isInst}<span class="badge ok">installed</span>{/if}
          </div>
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
    {#each filteredBuiltin as mod (mod.id)}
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
    <span class="card-label">Available External Modules</span>
    <span class="badge accent">{catalog.filter((c) => !installed.some((m) => m.id === c.id)).length} available · 0 MB idle</span>
  </div>
  {#if registryNote}
    <p style="margin: 0 0 12px; font-size: 12.5px; color: var(--text-muted);">{registryNote}</p>
  {/if}
  {#if !visibleGroups.length}
    <div class="empty">No modules match "{search}".</div>
  {/if}
  {#each visibleGroups as group}
    <h4 style="margin: 14px 0 8px; font-size: 11.5px; text-transform: uppercase; letter-spacing: 0.06em; color: var(--text-muted);">
      {group}
    </h4>
    <div class="grid grid-3">
      {#each catalog.filter((c) => c.category === group && (!q || c.id.toLowerCase().includes(q) || (c.description || '').toLowerCase().includes(q))) as mod (mod.id)}
        {@const isInst = installed.some((m) => m.id === mod.id)}
        {@const regItem = registryById[mod.id]}
        <div style="background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 10px 12px; display:flex; flex-direction:column;">
          <div style="display: flex; align-items: center; justify-content: space-between; gap: 6px;">
            <strong style="font-size: 13px; display: inline-flex; align-items: center; gap: 6px;">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="var(--accent)" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d={moduleIcon(mod.id)} />
              </svg>
              {mod.id}
            </strong>
            <span class={`badge ${isInst ? 'ok' : ''}`}>{isInst ? 'installed' : '0 MB idle'}</span>
          </div>
          <p style="font-size: 12px; color: var(--text-muted); margin: 5px 0 8px; flex:1;">{mod.description}</p>
          <div style="display: flex; gap: 4px; flex-wrap: wrap; margin-bottom: 8px;">
            {#each mod.os as os}
              <span class="badge mono">{os}</span>
            {/each}
            {#each mod.capabilities as cap}
              <span class="badge warn mono">{cap}</span>
            {/each}
          </div>
          <div style="display:flex;gap:6px;align-items:center;flex-wrap:wrap;">
            {#if isInst}
              <button class="btn sm primary" onclick={() => onOpenModule(mod.id)}>Open</button>
            {/if}
            {#if regItem}
              <button
                class={`btn sm ${isInst ? '' : 'primary'}`}
                disabled={busy || !isAdmin}
                title={!isAdmin ? 'Admin role required' : ''}
                onclick={() => installRemote(regItem)}
              >{isInst ? 'Reinstall' : 'Install'}</button>
              <span class="mono" style="font-size:10.5px;color:var(--text-dim);">v{regItem.version}</span>
            {:else if !isInst}
              <button class="btn sm" onclick={() => fetchRegistry('github')} disabled={regBusy}>
                {regBusy ? 'Checking…' : 'Check Releases'}
              </button>
              <span class="badge" style="font-size:10px;">Pending release</span>
            {/if}
          </div>
        </div>
      {/each}
    </div>
  {/each}
</div>
