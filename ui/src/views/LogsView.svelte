<script>
  import { onMount } from 'svelte';
  import { apiFetch, fmtTime } from '../lib/api.js';

  let entries = $state([]);
  let source = $state('');
  let unit = $state('');
  let limit = $state(120);
  let maxPrio = $state(7);
  let autoTail = $state(false);
  let err = $state('');
  let loading = $state(false);

  const visibleEntries = $derived(entries.filter((e) => (e.priority ?? 6) <= maxPrio));

  function exportLogs() {
    const text = visibleEntries
      .map((e) => `${new Date(e.timestamp_unix_ms).toISOString()} [${prioLabel[e.priority] || 'INFO'}] ${e.unit}: ${e.message}`)
      .join('\n');
    const blob = new Blob([text], { type: 'text/plain;charset=utf-8' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = 'ferrohelm-logs.txt';
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }

  $effect(() => {
    if (!autoTail) return;
    const t = setInterval(() => {
      if (!document.hidden) load();
    }, 4000);
    return () => clearInterval(t);
  });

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
  <select class="select" style="width: auto;" bind:value={maxPrio} aria-label="Severity filter">
    <option value={7}>All levels</option>
    <option value={6}>Info+</option>
    <option value={4}>Warn+</option>
    <option value={3}>Error+</option>
  </select>
  <select class="select" style="width: auto;" bind:value={limit} onchange={load}>
    <option value={50}>50 lines</option>
    <option value={120}>120 lines</option>
    <option value={300}>300 lines</option>
  </select>
  <label style="display:inline-flex;align-items:center;gap:5px;font-size:12px;color:var(--text-muted);cursor:pointer;">
    <input type="checkbox" bind:checked={autoTail} /> Tail (4s)
  </label>
  <button class="btn sm" onclick={exportLogs} disabled={!visibleEntries.length}>Export</button>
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
      {#if !visibleEntries.length}
        <tr><td colspan="4" class="empty">No matching log entries.</td></tr>
      {:else}
        {#each visibleEntries as entry}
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
