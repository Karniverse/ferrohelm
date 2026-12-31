<script>
  import { apiFetch, fmtBytes, fmtUptime } from '../lib/api.js';

  let { intervalMs = 3000, onOpenLogs = null } = $props();

  function openUnitLogs(unitName) {
    if (!unitName) return;
    if (onOpenLogs) onOpenLogs(unitName);
    else window.location.hash = `#/logs?unit=${encodeURIComponent(unitName)}`;
  }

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
  let nameColWidth = $state(Number(localStorage.getItem('fh-proc-name-w')) || 200);
  let resizing = false;

  function startResize(ev) {
    ev.preventDefault();
    ev.stopPropagation();
    const startX = ev.clientX;
    const startW = nameColWidth;
    resizing = true;
    const onMove = (e) => {
      if (!resizing) return;
      nameColWidth = Math.max(130, Math.min(500, Math.round(startW + (e.clientX - startX))));
    };
    const onUp = () => {
      resizing = false;
      localStorage.setItem('fh-proc-name-w', String(nameColWidth));
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  }

  function resetNameWidth(ev) {
    ev.stopPropagation();
    nameColWidth = 200;
    localStorage.setItem('fh-proc-name-w', '200');
  }

  let err = $state('');
  let msg = $state('');
  let loading = $state(false);
  let autoRefresh = $state(true);
  let pendingKill = $state(null); // { label, pids: number[] }
  let selectedPid = $state(null);
  let detail = $state(null);
  let detailLoading = $state(false);
  let detailErr = $state('');

  async function inspectProcess(pid) {
    if (!pid) return;
    selectedPid = pid;
    detailLoading = true;
    detailErr = '';
    try {
      detail = await apiFetch(`/api/processes/${pid}/details`);
    } catch (e) {
      detail = null;
      detailErr = e.message;
    } finally {
      detailLoading = false;
    }
  }

  function closeInspector() {
    selectedPid = null;
    detail = null;
    detailErr = '';
  }

  async function copyCmdline(text) {
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      msg = 'Copied command line to clipboard.';
    } catch {
      err = 'Clipboard unavailable — select the command line text manually.';
    }
  }

  function safetyBadgeClass(level) {
    if (level === 'critical') return 'err';
    if (level === 'caution') return 'warn';
    if (level === 'service') return 'accent';
    return 'ok';
  }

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

  async function confirmKill(force = false) {
    const target = pendingKill;
    if (!target) return;
    pendingKill = null;
    msg = '';
    err = '';
    let okCount = 0;
    let helperCount = 0;
    let lastErr = '';
    const sigLabel = force ? 'SIGKILL' : 'SIGTERM';
    const qs = force ? '?force=1' : '';
    for (const pid of target.pids) {
      try {
        const res = await apiFetch(`/api/processes/${pid}/kill${qs}`, { method: 'POST' });
        okCount += 1;
        if (res?.via === 'helper') helperCount += 1;
      } catch (e) {
        lastErr = e.message;
      }
    }
    if (okCount > 0) {
      const viaNote = helperCount > 0 ? ' via privileged helper' : '';
      msg = `Sent ${sigLabel} to ${okCount} process(es) (${target.label})${viaNote}.`;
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
      if (autoRefresh && !document.hidden) load();
    }, ms);
    return () => clearInterval(timer);
  });

  $effect(() => {
    const onKey = (e) => {
      if (e.key === 'Escape' && selectedPid !== null) closeInspector();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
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
  <div class="alert" style="display:flex;align-items:center;gap:10px;border-color:var(--warn);background:var(--warn-soft);flex-wrap:wrap;">
    <span style="flex:1;min-width:180px;">End task for <strong class="mono">{pendingKill.label}</strong>?</span>
    <button class="btn danger sm" onclick={() => confirmKill(false)} title="Graceful stop (SIGTERM)">End task</button>
    <button class="btn sm" style="border-color:var(--err);color:var(--err);" onclick={() => confirmKill(true)} title="Immediate stop (SIGKILL) — skips cleanup">Force kill</button>
    <button class="btn sm" onclick={() => (pendingKill = null)}>Cancel</button>
  </div>
{/if}

<div style={`display:grid;gap:12px;grid-template-columns:${selectedPid !== null ? 'minmax(0,1fr) 360px' : 'minmax(0,1fr)'};align-items:start;`} class="proc-layout">
<div class="table-wrap" style="max-height: calc(100vh - 188px); overflow-y: auto;">
  <table style={`table-layout: fixed; width: 100%; min-width: ${nameColWidth + 580}px;`}>
    <colgroup>
      <col style={`width: ${nameColWidth}px;`} />
      <col style="width: 72px;" />
      <col style="width: 78px;" />
      <col style="width: 96px;" />
      <col />
      <col style="width: 52px;" />
      <col style="width: 74px;" />
      <col style="width: 88px;" />
    </colgroup>
    <thead>
      <tr>
        <th
          class="sortable"
          style="position: sticky; top: 0; padding-right: 16px;"
          aria-sort={ariaSort('name')}
          onclick={() => setSort('name')}
          title="Click to sort · Drag divider to resize (double-click to reset)"
        >
          Name{sortGlyph('name')}
          <!-- svelte-ignore a11y_no_static_element_interactions -->
          <span class="col-resizer" onpointerdown={startResize} ondblclick={resetNameWidth} title="Drag to resize · Double-click to reset"></span>
        </th>
        <th class="sortable" style="padding-left: 14px;" aria-sort={ariaSort('pid')} onclick={() => setSort('pid')}>PID{sortGlyph('pid')}</th>
        <th class="sortable" style="text-align: right;" aria-sort={ariaSort('cpu_percent')} onclick={() => setSort('cpu_percent')}>
          <div style="font-size: 13px; font-weight: 700; color: var(--text); line-height: 1.15;" class="mono">{totalCpuPct.toFixed(1)}%</div>
          <div style="font-size: 10px;">CPU{sortGlyph('cpu_percent')}</div>
        </th>
        <th class="sortable" style="text-align: right;" aria-sort={ariaSort('memory_bytes')} onclick={() => setSort('memory_bytes')} title={totalMemBytes ? `${fmtBytes(usedMemBytes)} / ${fmtBytes(totalMemBytes)}` : ''}>
          <div style="font-size: 13px; font-weight: 700; color: var(--text); line-height: 1.15;" class="mono">{memPct.toFixed(0)}%</div>
          <div style="font-size: 10px;">Memory{sortGlyph('memory_bytes')}</div>
        </th>
        <th style="overflow: hidden; white-space: nowrap;">Mem Share</th>
        <th class="sortable" style="text-align: right;" aria-sort={ariaSort('thread_count')} onclick={() => setSort('thread_count')}>Thr{sortGlyph('thread_count')}</th>
        <th>Status</th>
        <th>Action</th>
      </tr>
    </thead>
    <tbody>
      {#each rows.slice(0, MAX_ROWS) as r (r.key)}
        {@const multi = r.isGroup && r.children.length > 1}
        {@const isOpen = multi && expanded.has(r.key)}
        {@const allProtected = r.children.every((c) => isProtected(c.pid))}
        {@const killableCount = r.children.filter((c) => !isProtected(c.pid)).length}
        <tr
          style={`cursor:pointer;${selectedPid === r.pid ? 'background:var(--accent-soft, rgba(224,122,63,0.12));' : ''}`}
          onclick={() => inspectProcess(r.pid)}
          title="Click row to inspect full command line, systemd unit, ports, and safety info"
        >
          <td class="mono" style="white-space: nowrap; overflow: hidden; text-overflow: ellipsis;" title={r.name}>
            {#if multi}
              <button
                class="btn ghost sm"
                style="padding: 1px 5px; margin-right: 4px;"
                aria-label={`${isOpen ? 'Collapse' : 'Expand'} ${r.name}`}
                onclick={(e) => { e.stopPropagation(); toggleExpand(r.key); }}
              >{isOpen ? '▾' : '▸'}</button>
            {:else if grouped && !showThreads}
              <span style="display:inline-block;width:22px;"></span>
            {/if}
            <strong style="font-weight: 500;">{r.name}</strong>
            {#if multi}
              <span style="color: var(--text-dim); font-size: 11px; margin-left: 4px;">({r.children.length})</span>
            {/if}
          </td>
          <td class="mono" style="color: var(--text-muted); padding-left: 14px;">{multi ? '—' : r.pid}</td>
          <td class="mono" style={`text-align: right; background: ${heatBg(r.cpu_percent, 25)};`}>
            {r.cpu_percent.toFixed(1)}%
          </td>
          <td class="mono" style={`text-align: right; background: ${heatBg(r.memory_percent, 25)};`} title={`${fmtBytes(r.memory_bytes)} (${r.memory_percent.toFixed(1)}%)`}>
            {memAsPct ? `${r.memory_percent.toFixed(1)}%` : fmtBytes(r.memory_bytes)}
          </td>
          <td>
            <div style="display: flex; align-items: center; gap: 8px;">
              <div class="bar" style="flex: 1; margin-top: 0; height: 6px;">
                <span class={r.memory_percent >= 20 ? 'err' : r.memory_percent >= 10 ? 'warn' : 'ok'} style={`width: ${Math.min(100, r.memory_percent * 2).toFixed(1)}%;`}></span>
              </div>
              <span class="mono" style="font-size: 10.5px; color: var(--text-dim); width: 34px; text-align: right;">{r.memory_percent.toFixed(1)}%</span>
            </div>
          </td>
          <td class="mono" style="text-align: right; color: var(--text-muted);">{r.thread_count}</td>
          <td><span class="badge">{r.status}</span></td>
          <td>
            <button
              class="btn danger sm"
              disabled={allProtected}
              title={allProtected ? 'Protected system process' : killableCount > 1 ? `Send SIGTERM to ${killableCount} processes` : 'Send SIGTERM'}
              onclick={(e) => { e.stopPropagation(); requestKill(r); }}
            >End task</button>
          </td>
        </tr>
        {#if isOpen}
          {#each r.children as child (child.pid)}
            <tr
              style={`cursor:pointer;background:${selectedPid === child.pid ? 'var(--accent-soft, rgba(224,122,63,0.12))' : 'var(--surface-elev)'};`}
              onclick={() => inspectProcess(child.pid)}
            >
              <td class="mono" style="padding-left: 38px; color: var(--text-muted); font-size: 12px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;" title={child.name}>{child.name}</td>
              <td class="mono" style="color: var(--text-dim); font-size: 12px; padding-left: 14px;">{child.pid}</td>
              <td class="mono" style={`text-align: right; font-size: 12px; background: ${heatBg(child.cpu_percent, 25)};`}>
                {child.cpu_percent.toFixed(1)}%
              </td>
              <td class="mono" style={`text-align: right; font-size: 12px; background: ${heatBg(child.memory_percent, 25)};`}>
                {memAsPct ? `${child.memory_percent.toFixed(1)}%` : fmtBytes(child.memory_bytes)}
              </td>
              <td>
                <div style="display: flex; align-items: center; gap: 8px;">
                  <div class="bar" style="flex: 1; margin-top: 0; height: 4px;">
                    <span class={child.memory_percent >= 20 ? 'err' : child.memory_percent >= 10 ? 'warn' : 'ok'} style={`width: ${Math.min(100, child.memory_percent * 2).toFixed(1)}%;`}></span>
                  </div>
                  <span class="mono" style="font-size: 10px; color: var(--text-dim); width: 34px; text-align: right;">{child.memory_percent.toFixed(1)}%</span>
                </div>
              </td>
              <td class="mono" style="text-align: right; color: var(--text-dim); font-size: 12px;">{child.thread_count}</td>
              <td><span class="badge" style="font-size: 10px;">{child.status}</span></td>
              <td>
                <button
                  class="btn danger sm"
                  disabled={isProtected(child.pid)}
                  title={isProtected(child.pid) ? 'Protected system process' : 'Send SIGTERM'}
                  onclick={(e) => { e.stopPropagation(); requestKill({ name: child.name, children: [child] }); }}
                >End task</button>
              </td>
            </tr>
          {/each}
        {/if}
      {/each}
    </tbody>
  </table>
</div>

{#if selectedPid !== null}
  <aside class="card" style="max-height:calc(100vh - 188px);overflow-y:auto;position:sticky;top:0;padding:12px 14px;" aria-label="Process details">
    <div class="card-head" style="margin-bottom:8px;">
      <span class="card-label">Process Inspector · PID {selectedPid}</span>
      <div style="display:flex;gap:4px;">
        <button class="btn ghost sm" onclick={() => inspectProcess(selectedPid)} disabled={detailLoading} title="Refresh details">↻</button>
        <button class="btn ghost sm" onclick={closeInspector} aria-label="Close inspector">×</button>
      </div>
    </div>
    {#if detailLoading && !detail}
      <div class="mono" style="font-size:12px;color:var(--text-muted);padding:12px 0;">Inspecting PID {selectedPid}…</div>
    {:else if detailErr}
      <div class="alert err">{detailErr}</div>
    {:else if detail}
      <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap;margin-bottom:8px;">
        <strong class="mono" style="font-size:14.5px;word-break:break-all;">{detail.name}</strong>
        <span class="badge mono">{detail.status}</span>
      </div>

      <div class="alert" style={`margin-bottom:10px;border-color:var(--${safetyBadgeClass(detail.safety?.level)});padding:8px 10px;`}>
        <div style="display:flex;align-items:center;gap:6px;margin-bottom:3px;">
          <span class={`badge ${detail.safety?.level === 'safe' ? 'ok' : detail.safety?.level === 'service' ? 'accent' : detail.safety?.level === 'caution' ? 'warn' : ''}`} style={detail.safety?.level === 'critical' ? 'border-color:var(--err);color:var(--err);' : ''}>
            {detail.safety?.label || 'Unknown'}
          </span>
        </div>
        <div style="font-size:11.5px;color:var(--text-muted);line-height:1.35;">{detail.safety?.reason}</div>
      </div>

      <div style="margin-bottom:10px;">
        <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:4px;">
          <span style="font-size:11px;text-transform:uppercase;letter-spacing:0.05em;color:var(--text-muted);">Full Command Line</span>
          {#if detail.cmdline}
            <button class="btn ghost sm" style="padding:1px 6px;font-size:11px;" onclick={() => copyCmdline(detail.cmdline)}>Copy</button>
          {/if}
        </div>
        <pre class="mono" style="margin:0;padding:8px;background:var(--surface-elev);border:1px solid var(--border);border-radius:var(--radius-sm);font-size:11px;white-space:pre-wrap;word-break:break-all;max-height:130px;overflow-y:auto;">{detail.cmdline || '(kernel thread or empty cmdline)'}</pre>
      </div>

      <div style="display:grid;grid-template-columns:96px minmax(0,1fr);gap:5px 8px;font-size:11.5px;margin-bottom:10px;" class="mono">
        <span style="color:var(--text-muted);">User</span>
        <span>{detail.user || '—'}{detail.uid !== null && detail.uid !== undefined ? ` (${detail.uid})` : ''}</span>
        <span style="color:var(--text-muted);">Executable</span>
        <span style="word-break:break-all;">
          {detail.exe || '—'}
          {#if detail.exe_deleted}<span class="badge warn" style="margin-left:4px;">deleted</span>{/if}
        </span>
        <span style="color:var(--text-muted);">Working Dir</span>
        <span style="word-break:break-all;">{detail.cwd || '—'}</span>
        <span style="color:var(--text-muted);">Unit / Cgroup</span>
        <span style="word-break:break-all;">
          {#if detail.systemd_unit}
            {detail.systemd_unit}
            <button
              class="btn ghost sm"
              style="padding:0 5px;font-size:11px;margin-left:4px;vertical-align:baseline;"
              title="Open filtered journald logs"
              onclick={() => openUnitLogs(detail.systemd_unit)}
            >Logs ↗</button>
          {:else}—{/if}
        </span>
        <span style="color:var(--text-muted);">Parent</span>
        <span>
          {#if detail.parent}
            <button class="btn ghost sm" style="padding:0 5px;font-size:11.5px;" onclick={() => inspectProcess(detail.parent.pid)}>
              {detail.parent.name} ({detail.parent.pid})
            </button>
          {:else}—{/if}
        </span>
        <span style="color:var(--text-muted);">Runtime</span>
        <span>{detail.run_time_secs ? fmtUptime(detail.run_time_secs) : '—'}</span>
        <span style="color:var(--text-muted);">Threads / FDs</span>
        <span>{detail.thread_count} thr · {detail.open_fds !== null && detail.open_fds !== undefined ? `${detail.open_fds} FDs` : 'restricted'}</span>
        <span style="color:var(--text-muted);">Memory</span>
        <span>RSS {fmtBytes(detail.memory?.rss_bytes || 0)} · Virt {fmtBytes(detail.memory?.virtual_bytes || 0)}</span>
        <span style="color:var(--text-muted);">Swap / Anon</span>
        <span>{fmtBytes(detail.memory?.swap_bytes || 0)} / {fmtBytes(detail.memory?.anon_bytes || 0)}</span>
        <span style="color:var(--text-muted);">File / Shared</span>
        <span>{fmtBytes(detail.memory?.file_bytes || 0)} / {fmtBytes(detail.memory?.shared_bytes || 0)}</span>
        <span style="color:var(--text-muted);">Disk I/O</span>
        <span>R {fmtBytes(detail.io?.read_bytes || 0)} · W {fmtBytes(detail.io?.write_bytes || 0)}</span>
      </div>

      {#if detail.listening_ports?.length}
        <div style="margin-bottom:10px;">
          <div style="font-size:11px;text-transform:uppercase;letter-spacing:0.05em;color:var(--text-muted);margin-bottom:4px;">Listening Ports</div>
          <div style="display:flex;gap:4px;flex-wrap:wrap;">
            {#each detail.listening_ports as pt}
              <span class="badge accent mono">{pt.proto} :{pt.port}</span>
            {/each}
          </div>
        </div>
      {/if}

      {#if detail.children?.length}
        <div style="margin-bottom:10px;">
          <div style="font-size:11px;text-transform:uppercase;letter-spacing:0.05em;color:var(--text-muted);margin-bottom:4px;">Child Processes ({detail.children.length})</div>
          <div style="display:flex;flex-direction:column;gap:3px;max-height:110px;overflow-y:auto;">
            {#each detail.children as ch (ch.pid)}
              <button class="btn ghost sm" style="justify-content:space-between;font-size:11px;" onclick={() => inspectProcess(ch.pid)}>
                <span class="mono">{ch.name} ({ch.pid})</span>
                <span class="mono" style="color:var(--text-dim);">{fmtBytes(ch.memory_bytes || 0)}</span>
              </button>
            {/each}
          </div>
        </div>
      {/if}

      <div style="display:flex;gap:6px;flex-wrap:wrap;padding-top:8px;border-top:1px solid var(--border);">
        <button
          class="btn danger sm"
          disabled={detail.protected}
          onclick={() => requestKill({ name: detail.name, children: [{ pid: detail.pid }] })}
          title="Opens confirmation banner with End task (SIGTERM) and Force kill (SIGKILL)"
        >End / Force kill…</button>
      </div>
    {/if}
  </aside>
{/if}
</div>

<style>
  @media (max-width: 980px) {
    .proc-layout {
      grid-template-columns: minmax(0, 1fr) !important;
    }
  }
</style>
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
