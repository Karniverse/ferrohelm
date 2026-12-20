<script>
  import { onMount } from 'svelte';
  import { apiFetch, fmtBytes } from '../lib/api.js';

  let { intervalMs = 3000 } = $props();

  let procs = $state([]);
  let query = $state('');
  let sortKey = $state('memory_bytes');
  let sortDir = $state(-1);
  let err = $state('');
  let msg = $state('');
  let loading = $state(false);
  let autoRefresh = $state(true);
  let pendingKill = $state(null);

  const filtered = $derived.by(() => {
    const q = query.trim().toLowerCase();
    const list = q
      ? procs.filter((p) => p.name.toLowerCase().includes(q) || String(p.pid).includes(q))
      : procs;
    return [...list].sort((a, b) => {
      const av = a[sortKey];
      const bv = b[sortKey];
      if (typeof av === 'string') return av.localeCompare(bv) * sortDir;
      return (av - bv) * sortDir;
    });
  });

  function setSort(key) {
    if (sortKey === key) sortDir *= -1;
    else {
      sortKey = key;
      sortDir = key === 'name' ? 1 : -1;
    }
  }

  async function load() {
    loading = true;
    err = '';
    try {
      const data = await apiFetch('/api/processes');
      procs = data.processes || [];
    } catch (e) {
      err = e.message;
    } finally {
      loading = false;
    }
  }

  function killProc(p) {
    pendingKill = p;
  }

  async function confirmKill() {
    const p = pendingKill;
    if (!p) return;
    pendingKill = null;
    msg = '';
    err = '';
    try {
      await apiFetch(`/api/processes/${p.pid}/kill`, { method: 'POST' });
      msg = `Sent termination signal to PID ${p.pid} (${p.name}).`;
      setTimeout(load, 400);
    } catch (e) {
      err = e.message;
    }
  }

  function sortGlyph(key) {
    if (sortKey !== key) return '';
    return sortDir === 1 ? ' ▲' : ' ▼';
  }

  function ariaSort(key) {
    if (sortKey !== key) return 'none';
    return sortDir === 1 ? 'ascending' : 'descending';
  }

  $effect(() => {
    const ms = Math.max(1000, Number(intervalMs) || 3000);
    const timer = setInterval(() => {
      if (autoRefresh) load();
    }, ms);
    return () => clearInterval(timer);
  });

  onMount(() => {
    load();
  });
</script>

<div class="toolbar">
  <input class="input" style="max-width: 280px;" placeholder="Filter by name or PID…" bind:value={query} />
  <button class="btn" onclick={load} disabled={loading}>Refresh</button>
  <label style="display: inline-flex; align-items: center; gap: 6px; font-size: 12px; color: var(--text-muted); cursor: pointer;">
    <input type="checkbox" bind:checked={autoRefresh} /> Auto ({(Math.max(1000, Number(intervalMs) || 3000) / 1000).toFixed(1).replace(/\.0$/, '')}s)
  </label>
  <span class="badge mono" style="margin-left: auto;">{filtered.length} / {procs.length}</span>
</div>

{#if err}<div class="alert err">{err}</div>{/if}
{#if msg}<div class="alert ok">{msg}</div>{/if}
{#if pendingKill}
  <div class="alert" style="display:flex;align-items:center;gap:10px;border-color:var(--warn);background:var(--warn-soft);">
    <span style="flex:1;">Terminate process <strong class="mono">{pendingKill.name}</strong> (PID {pendingKill.pid})?</span>
    <button class="btn danger sm" onclick={confirmKill}>Confirm Kill</button>
    <button class="btn sm" onclick={() => (pendingKill = null)}>Cancel</button>
  </div>
{/if}

<div class="table-wrap" style="max-height: calc(100vh - 180px); overflow-y: auto;">
  <table>
    <thead>
      <tr>
        <th class="sortable" aria-sort={ariaSort('pid')} onclick={() => setSort('pid')}>PID{sortGlyph('pid')}</th>
        <th class="sortable" aria-sort={ariaSort('name')} onclick={() => setSort('name')}>Name{sortGlyph('name')}</th>
        <th class="sortable" aria-sort={ariaSort('cpu_percent')} onclick={() => setSort('cpu_percent')}>CPU %{sortGlyph('cpu_percent')}</th>
        <th class="sortable" aria-sort={ariaSort('memory_bytes')} onclick={() => setSort('memory_bytes')}>Memory{sortGlyph('memory_bytes')}</th>
        <th>Status</th>
        <th style="width: 90px;">Action</th>
      </tr>
    </thead>
    <tbody>
      {#each filtered.slice(0, 250) as p (p.pid)}
        <tr>
          <td class="mono" style="color: var(--text-muted);">{p.pid}</td>
          <td class="mono">{p.name}</td>
          <td class="mono">{p.cpu_percent.toFixed(1)}%</td>
          <td class="mono">{fmtBytes(p.memory_bytes)}</td>
          <td><span class="badge">{p.status}</span></td>
          <td>
            <button class="btn danger sm" disabled={p.pid <= 1} title={p.pid <= 1 ? 'Protected system PID' : 'Send SIGTERM'} onclick={() => killProc(p)}>Kill</button>
          </td>
        </tr>
      {/each}
    </tbody>
  </table>
</div>
{#if filtered.length > 250}
  <div style="font-size: 11.5px; color: var(--text-muted); margin-top: 6px;">Showing top 250 of {filtered.length} matching processes — use the filter box to narrow results.</div>
{/if}
