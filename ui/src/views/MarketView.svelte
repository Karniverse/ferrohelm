<script>
  import { onMount } from 'svelte';
  import { apiFetch } from '../lib/api.js';

  let builtin = $state([]);
  let catalog = $state([]);
  let registryNote = $state('');
  let err = $state('');

  async function load() {
    err = '';
    try {
      const data = await apiFetch('/api/market');
      builtin = data.builtin || [];
      catalog = data.catalog || [];
      registryNote = data.registry_note || '';
    } catch (e) {
      err = e.message;
    }
  }

  onMount(load);

  const groups = $derived([...new Set(catalog.map((c) => c.category))]);
</script>

{#if err}<div class="alert err">{err}</div>{/if}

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
    <span class="card-label">Tier 2 — Downloadable Module Catalog</span>
    <span class="badge accent">Phase 2 installer</span>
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
