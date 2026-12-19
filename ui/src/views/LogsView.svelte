<script>
  import { onMount } from 'svelte';
  import { apiFetch, fmtTime } from '../lib/api.js';

  let entries = $state([]);
  let source = $state('');
  let unit = $state('');
  let limit = $state(120);
  let err = $state('');
  let loading = $state(false);

  const prioLabel = ['EMERG', 'ALERT', 'CRIT', 'ERR', 'WARN', 'NOTICE', 'INFO', 'DEBUG'];
  function prioTone(p) {
    if (p <= 3) return 'err';
    if (p === 4) return 'warn';
    if (p >= 7) return '';
    return 'ok';
  }

  async function load() {
    loading = true;
    err = '';
    try {
      const params = new URLSearchParams({ limit: String(limit) });
      if (unit.trim()) params.set('unit', unit.trim());
      const data = await apiFetch(`/api/logs?${params}`);
      entries = data.entries || [];
      source = data.source || '';
    } catch (e) {
      err = e.message;
    } finally {
      loading = false;
    }
  }

  onMount(load);
</script>

<div class="toolbar">
  <input class="input mono" style="max-width: 240px;" placeholder="Unit / source filter…" bind:value={unit} onkeydown={(e) => e.key === 'Enter' && load()} />
  <select class="select" style="width: auto;" bind:value={limit} onchange={load}>
    <option value={50}>50 lines</option>
    <option value={120}>120 lines</option>
    <option value={300}>300 lines</option>
  </select>
  <button class="btn primary sm" onclick={load} disabled={loading}>{loading ? 'Loading…' : 'Refresh'}</button>
  {#if source}
    <span class="badge mono" style="margin-left: auto;">source: {source}</span>
  {/if}
</div>

{#if err}<div class="alert err">{err}</div>{/if}

<div class="table-wrap" style="max-height: calc(100vh - 160px); overflow-y: auto;">
  <table>
    <thead>
      <tr>
        <th style="width: 90px;">Time</th>
        <th style="width: 76px;">Level</th>
        <th style="width: 170px;">Unit</th>
        <th>Message</th>
      </tr>
    </thead>
    <tbody>
      {#if !entries.length}
        <tr><td colspan="4" class="empty">No log entries found.</td></tr>
      {:else}
        {#each entries as entry}
          <tr>
            <td class="mono" style="color: var(--text-muted); font-size: 11.5px;">{fmtTime(entry.timestamp_unix_ms)}</td>
            <td><span class={`badge ${prioTone(entry.priority)}`}>{prioLabel[entry.priority] || 'INFO'}</span></td>
            <td class="mono" style="font-size: 12px; color: var(--text-muted);">{entry.unit}</td>
            <td class="mono" style="font-size: 12px; word-break: break-word;">{entry.message}</td>
          </tr>
        {/each}
      {/if}
    </tbody>
  </table>
</div>
