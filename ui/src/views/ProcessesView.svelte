<script>
  import { apiFetch, fmtBytes } from '../lib/api.js';

  let { intervalMs = 3000 } = $props();

  let procs = $state([]);
  let totalProcesses = $state(0);
  let totalThreads = $state(0);
  let totalCpuPct = $state(0);
  let totalMemBytes = $state(0);
  let usedMemBytes = $state(0);
  let memPct = $state(0);
  let cpuCount = $state(1);
  let selfPid = $state(0);

  let query = $state('');
  let grouped = $state(true);
  let showThreads = $state(false);
  let memAsPct = $state(false);
  let sortKey = $state('memory_bytes');
  let sortDir = $state(-1);
  let expanded = $state(new Set());

  let err = $state('');
  let msg = $state('');
  let loading = $state(false);
  let autoRefresh = $state(true);
  let pendingKill = $state(null); // { label, pids: number[] }

  const MAX_ROWS = 300;

  const matchedProcs = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q) return procs;
    return procs.filter(
      (p) => p.name.toLowerCase().includes(q) || String(p.pid).includes(q),
    );
  });

  const rows = $derived.by(() => {
    const list = matchedProcs;
    let items;
    if (grouped && !showThreads) {
      const map = new Map();
      for (const p of list) {
        const key = p.name.toLowerCase();
        let g = map.get(key);
        if (!g) {
          g = {
            key: `g:${key}`,
            isGroup: true,
            name: p.name,
            pid: p.pid,
            cpu_percent: 0,
            memory_bytes: 0,
            memory_percent: 0,
            thread_count: 0,
            status: p.status,
            children: [],
          };
          map.set(key, g);
        }
        g.cpu_percent += p.cpu_percent || 0;
        g.memory_bytes += p.memory_bytes || 0;
        g.memory_percent += p.memory_percent || 0;
        g.thread_count += p.thread_count || 1;
        g.children.push(p);
      }
      items = Array.from(map.values()).map((g) => {
        g.children.sort((a, b) => b.memory_bytes - a.memory_bytes);
        g.pid = g.children[0]?.pid ?? g.pid;
        g.cpu_percent = Math.min(100, g.cpu_percent);
        g.memory_percent = Math.min(100, g.memory_percent);
        return g;
      });
    } else {
      items = list.map((p) => ({ ...p, key: `p:${p.pid}`, isGroup: false, children: [p] }));
    }

    return items.sort((a, b) => {
      const av = a[sortKey];
      const bv = b[sortKey];
      if (typeof av === 'string') return av.localeCompare(bv) * sortDir;
      const diff = (Number(av) - Number(bv)) * sortDir;
      return diff !== 0 ? diff : a.name.localeCompare(b.name);
    });
  });

  function setSort(key) {
    if (sortKey === key) sortDir *= -1;
    else {
      sortKey = key;
      sortDir = key === 'name' ? 1 : -1;
    }
  }

  function toggleExpand(key) {
    const next = new Set(expanded);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    expanded = next;
  }

  function heatBg(pct, maxScale) {
    const v = Number(pct) || 0;
    if (v <= 0.1) return 'transparent';
    const ratio = Math.min(1, v / maxScale);
    const alpha = (0.06 + ratio * 0.28).toFixed(3);
    return `rgba(224, 122, 63, ${alpha})`;
  }

  function isProtected(pid) {
    return pid <= 1 || (selfPid > 0 && pid === selfPid);
  }

  async function load() {
    loading = true;
    err = '';
    try {
      const qs = showThreads ? '?threads=1' : '';
      const data = await apiFetch(`/api/processes${qs}`);
      procs = data.processes || [];
      totalProcesses = data.total_processes ?? procs.length;
      totalThreads = data.total_threads ?? procs.length;
      totalCpuPct = Number(data.total_cpu_percent || 0);
      totalMemBytes = Number(data.total_memory_bytes || 0);
      usedMemBytes = Number(data.used_memory_bytes || 0);
      memPct = Number(data.memory_percent || 0);
      cpuCount = Number(data.cpu_count || 1);
      selfPid = Number(data.self_pid || 0);
    } catch (e) {
      err = e.message;
    } finally {
      loading = false;
    }
  }

  function requestKill(row) {
    const killable = row.children.map((c) => c.pid).filter((pid) => !isProtected(pid));
    if (!killable.length) return;
    const label =
      killable.length > 1
        ? `${killable.length} "${row.name}" processes`
        : `"${row.name}" (PID ${killable[0]})`;
    pendingKill = { label, pids: killable };
  }

  async function confirmKill() {
    const target = pendingKill;
    if (!target) return;
    pendingKill = null;
    msg = '';
    err = '';
    let okCount = 0;
    let lastErr = '';
    for (const pid of target.pids) {
      try {
        await apiFetch(`/api/processes/${pid}/kill`, { method: 'POST' });
        okCount += 1;
      } catch (e) {
        lastErr = e.message;
      }
    }
    if (okCount > 0) {
      msg = `Sent SIGTERM to ${okCount} process(es) (${target.label}).`;
      setTimeout(load, 400);
    }
    if (lastErr) err = lastErr;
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
    void showThreads;
    load();
  });

  $effect(() => {
    const ms = Math.max(1000, Number(intervalMs) || 3000);
    const timer = setInterval(() => {
      if (autoRefresh) load();
    }, ms);
    return () => clearInterval(timer);
  });
</script>

<div class="toolbar">
  <input class="input" style="max-width: 240px;" placeholder="Filter by name or PID…" bind:value={query} />
  <div class="pill-row" role="group" aria-label="View mode">
    <button class={`pill ${grouped && !showThreads ? 'active' : ''}`} onclick={() => { showThreads = false; grouped = true; }}>Grouped</button>
    <button class={`pill ${!grouped && !showThreads ? 'active' : ''}`} onclick={() => { showThreads = false; grouped = false; }}>Flat</button>
  </div>
  <label style="display: inline-flex; align-items: center; gap: 5px; font-size: 12px; color: var(--text-muted); cursor: pointer;">
    <input type="checkbox" bind:checked={showThreads} /> Threads
  </label>
  <label style="display: inline-flex; align-items: center; gap: 5px; font-size: 12px; color: var(--text-muted); cursor: pointer;">
    <input type="checkbox" bind:checked={memAsPct} /> Mem %
  </label>
  <button class="btn sm" onclick={load} disabled={loading}>Refresh</button>
  <label style="display: inline-flex; align-items: center; gap: 5px; font-size: 12px; color: var(--text-muted); cursor: pointer;">
    <input type="checkbox" bind:checked={autoRefresh} /> Auto ({(Math.max(1000, Number(intervalMs) || 3000) / 1000).toFixed(1).replace(/\.0$/, '')}s)
  </label>
  <span class="badge mono" style="margin-left: auto;" title={`${totalProcesses} processes across ${totalThreads} OS threads on ${cpuCount} logical core(s)`}>
    {#if query.trim()}
      {matchedProcs.length} / {showThreads ? totalThreads : totalProcesses}
    {:else}
      {totalProcesses} procs · {totalThreads} thr
    {/if}
  </span>
</div>

{#if err}<div class="alert err">{err}</div>{/if}
{#if msg}<div class="alert ok">{msg}</div>{/if}
{#if pendingKill}
  <div class="alert" style="display:flex;align-items:center;gap:10px;border-color:var(--warn);background:var(--warn-soft);">
    <span style="flex:1;">End task for <strong class="mono">{pendingKill.label}</strong>?</span>
    <button class="btn danger sm" onclick={confirmKill}>End task</button>
    <button class="btn sm" onclick={() => (pendingKill = null)}>Cancel</button>
  </div>
{/if}

<div class="table-wrap" style="max-height: calc(100vh - 188px); overflow-y: auto;">
  <table>
    <thead>
      <tr>
        <th class="sortable" aria-sort={ariaSort('name')} onclick={() => setSort('name')}>Name{sortGlyph('name')}</th>
        <th class="sortable" style="width: 82px;" aria-sort={ariaSort('pid')} onclick={() => setSort('pid')}>PID{sortGlyph('pid')}</th>
        <th class="sortable" style="width: 112px; text-align: right;" aria-sort={ariaSort('cpu_percent')} onclick={() => setSort('cpu_percent')}>
          <div style="font-size: 14px; font-weight: 700; color: var(--text); line-height: 1.15;" class="mono">{totalCpuPct.toFixed(1)}%</div>
          <div style="font-size: 10px;">CPU{sortGlyph('cpu_percent')}</div>
        </th>
        <th class="sortable" style="width: 132px; text-align: right;" aria-sort={ariaSort('memory_bytes')} onclick={() => setSort('memory_bytes')} title={totalMemBytes ? `${fmtBytes(usedMemBytes)} / ${fmtBytes(totalMemBytes)}` : ''}>
          <div style="font-size: 14px; font-weight: 700; color: var(--text); line-height: 1.15;" class="mono">{memPct.toFixed(0)}%</div>
          <div style="font-size: 10px;">Memory{sortGlyph('memory_bytes')}</div>
        </th>
        <th class="sortable" style="width: 78px; text-align: right;" aria-sort={ariaSort('thread_count')} onclick={() => setSort('thread_count')}>Thr{sortGlyph('thread_count')}</th>
        <th style="width: 84px;">Status</th>
        <th style="width: 92px;">Action</th>
      </tr>
    </thead>
    <tbody>
      {#each rows.slice(0, MAX_ROWS) as r (r.key)}
        {@const multi = r.isGroup && r.children.length > 1}
        {@const isOpen = multi && expanded.has(r.key)}
        {@const allProtected = r.children.every((c) => isProtected(c.pid))}
        {@const killableCount = r.children.filter((c) => !isProtected(c.pid)).length}
        <tr>
          <td class="mono" style="white-space: nowrap;">
            {#if multi}
              <button
                class="btn ghost sm"
                style="padding: 1px 5px; margin-right: 4px;"
                aria-label={`${isOpen ? 'Collapse' : 'Expand'} ${r.name}`}
                onclick={() => toggleExpand(r.key)}
              >{isOpen ? '▾' : '▸'}</button>
            {:else if grouped && !showThreads}
              <span style="display:inline-block;width:22px;"></span>
            {/if}
            <strong style="font-weight: 500;">{r.name}</strong>
            {#if multi}
              <span style="color: var(--text-dim); font-size: 11px; margin-left: 4px;">({r.children.length})</span>
            {/if}
          </td>
          <td class="mono" style="color: var(--text-muted);">{multi ? '—' : r.pid}</td>
          <td class="mono" style={`text-align: right; background: ${heatBg(r.cpu_percent, 25)};`}>
            {r.cpu_percent.toFixed(1)}%
          </td>
          <td class="mono" style={`text-align: right; background: ${heatBg(r.memory_percent, 25)};`} title={`${fmtBytes(r.memory_bytes)} (${r.memory_percent.toFixed(1)}%)`}>
            {memAsPct ? `${r.memory_percent.toFixed(1)}%` : fmtBytes(r.memory_bytes)}
          </td>
          <td class="mono" style="text-align: right; color: var(--text-muted);">{r.thread_count}</td>
          <td><span class="badge">{r.status}</span></td>
          <td>
            <button
              class="btn danger sm"
              disabled={allProtected}
              title={allProtected ? 'Protected system process' : killableCount > 1 ? `Send SIGTERM to ${killableCount} processes` : 'Send SIGTERM'}
              onclick={() => requestKill(r)}
            >End task</button>
          </td>
        </tr>
        {#if isOpen}
          {#each r.children as child (child.pid)}
            <tr style="background: var(--surface-elev);">
              <td class="mono" style="padding-left: 38px; color: var(--text-muted); font-size: 12px;">{child.name}</td>
              <td class="mono" style="color: var(--text-dim); font-size: 12px;">{child.pid}</td>
              <td class="mono" style={`text-align: right; font-size: 12px; background: ${heatBg(child.cpu_percent, 25)};`}>
                {child.cpu_percent.toFixed(1)}%
              </td>
              <td class="mono" style={`text-align: right; font-size: 12px; background: ${heatBg(child.memory_percent, 25)};`}>
                {memAsPct ? `${child.memory_percent.toFixed(1)}%` : fmtBytes(child.memory_bytes)}
              </td>
              <td class="mono" style="text-align: right; color: var(--text-dim); font-size: 12px;">{child.thread_count}</td>
              <td><span class="badge" style="font-size: 10px;">{child.status}</span></td>
              <td>
                <button
                  class="btn danger sm"
                  disabled={isProtected(child.pid)}
                  title={isProtected(child.pid) ? 'Protected system process' : 'Send SIGTERM'}
                  onclick={() => requestKill({ name: child.name, children: [child] })}
                >End task</button>
              </td>
            </tr>
          {/each}
        {/if}
      {/each}
    </tbody>
  </table>
</div>
<div style="font-size: 11.5px; color: var(--text-muted); margin-top: 6px; display: flex; justify-content: space-between; gap: 10px;">
  <span>
    {#if rows.length > MAX_ROWS}
      Showing top {MAX_ROWS} of {rows.length} {grouped && !showThreads ? 'groups' : 'entries'} — use the filter box to narrow results.
    {:else}
      Showing {Math.min(rows.length, MAX_ROWS)} {grouped && !showThreads ? 'groups' : showThreads ? 'threads' : 'processes'} ({totalProcesses} total processes · {totalThreads} OS threads · {cpuCount} logical cores)
    {/if}
  </span>
  {#if totalMemBytes}
    <span class="mono">{fmtBytes(usedMemBytes)} / {fmtBytes(totalMemBytes)} RAM used</span>
  {/if}
</div>
