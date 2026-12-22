<script>
  import { onDestroy, onMount } from 'svelte';
  import { apiFetch, fmtBytes, fmtRate, fmtTemp, fmtUptime } from '../lib/api.js';
  import SmoothChart from '../lib/SmoothChart.svelte';

  let { onStatus = () => {}, intervalMs = 1500, tempUnit = 'c', defaultChartPoints = 60 } = $props();

  let snap = $state(null);
  let err = $state('');
  let transport = $state('connecting');
  let maxPts = $state(60);

  $effect(() => {
    const n = Number(defaultChartPoints);
    if (n === 30 || n === 60 || n === 120) maxPts = n;
  });

  let tsHist = $state([]);
  let cpuHist = $state([]);
  let memHist = $state([]);
  let swapHist = $state([]);
  let rxHist = $state([]);
  let txHist = $state([]);

  let es;
  let pollTimer;
  let stallTimer;
  let disposed = false;

  const num = (v) => (Number.isFinite(Number(v)) ? Number(v) : 0);

  function applySample(data) {
    if (!data || typeof data !== 'object') return;
    snap = data;
    const cap = 180;
    const ts = num(data.timestamp_unix_ms) || Date.now();
    const mp = data.memory_total_bytes > 0 ? (num(data.memory_used_bytes) / num(data.memory_total_bytes)) * 100 : 0;
    const sp = data.swap_total_bytes > 0 ? (num(data.swap_used_bytes) / num(data.swap_total_bytes)) * 100 : 0;

    tsHist = [...tsHist.slice(-(cap - 1)), ts];
    cpuHist = [...cpuHist.slice(-(cap - 1)), num(data.cpu_usage_percent)];
    memHist = [...memHist.slice(-(cap - 1)), mp];
    swapHist = [...swapHist.slice(-(cap - 1)), sp];
    rxHist = [...rxHist.slice(-(cap - 1)), num(data.net_rx_bps)];
    txHist = [...txHist.slice(-(cap - 1)), num(data.net_tx_bps)];
  }

  function barTone(pct) {
    if (pct >= 88) return 'err';
    if (pct >= 70) return 'warn';
    return 'ok';
  }

  function startPolling() {
    if (disposed || pollTimer) return;
    transport = 'poll';
    onStatus('live');
    err = '';
    const ms = Math.max(500, num(intervalMs) || 1500);
    const tick = async () => {
      try {
        const data = await apiFetch('/api/vitals/snapshot');
        if (!disposed) {
          applySample(data);
          err = '';
          onStatus('live');
        }
      } catch (e) {
        if (!disposed) {
          err = `Telemetry error: ${e.message}`;
          onStatus('error');
        }
      }
    };
    tick();
    pollTimer = setInterval(tick, ms);
  }

  function stopPolling() {
    if (pollTimer) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
  }

  function startSse() {
    if (disposed) return;
    transport = 'connecting';
    onStatus('connecting');
    let gotMsg = false;
    es = new EventSource('/api/vitals/stream', { withCredentials: true });

    stallTimer = setTimeout(() => {
      if (!gotMsg && !disposed) {
        es?.close();
        es = null;
        startPolling();
      }
    }, 4000);

    es.onopen = () => {
      if (!disposed && !pollTimer) err = '';
    };
    es.onmessage = (ev) => {
      if (disposed) return;
      try {
        const data = JSON.parse(ev.data);
        gotMsg = true;
        clearTimeout(stallTimer);
        stopPolling();
        transport = 'sse';
        err = '';
        applySample(data);
        onStatus('live');
      } catch {
        // skip malformed event
      }
    };
    es.onerror = () => {
      if (disposed) return;
      clearTimeout(stallTimer);
      es?.close();
      es = null;
      startPolling();
    };
  }

  onMount(async () => {
    try {
      const initial = await apiFetch('/api/vitals/snapshot');
      if (!disposed) {
        applySample(initial);
        onStatus('live');
      }
    } catch {
      // let SSE / fallback report error
    }
    startSse();
  });

  onDestroy(() => {
    disposed = true;
    clearTimeout(stallTimer);
    stopPolling();
    es?.close();
    onStatus('idle');
  });

  const memPct = $derived(snap && snap.memory_total_bytes > 0 ? (num(snap.memory_used_bytes) / num(snap.memory_total_bytes)) * 100 : 0);
  const swapPct = $derived(snap && snap.swap_total_bytes > 0 ? (num(snap.swap_used_bytes) / num(snap.swap_total_bytes)) * 100 : 0);
  const winTs = $derived(tsHist.slice(-maxPts));
  const winCpu = $derived(cpuHist.slice(-maxPts));
  const winMem = $derived(memHist.slice(-maxPts));
  const winSwap = $derived(swapHist.slice(-maxPts));
  const winRx = $derived(rxHist.slice(-maxPts));
  const winTx = $derived(txHist.slice(-maxPts));
</script>

{#if err}
  <div class="alert err">{err}</div>
{/if}

{#if !snap}
  <div class="empty mono">Waiting for telemetry stream…</div>
{:else}
  <div class="toolbar">
    <div style="display:inline-flex;gap:4px;" role="group" aria-label="Chart window size">
      {#each [30, 60, 120] as n}
        <button class={`btn sm ${maxPts === n ? 'primary' : ''}`} onclick={() => (maxPts = n)}>{n} pts</button>
      {/each}
    </div>
    <span class="mono" style="font-size:11.5px;color:var(--text-muted);">
      Hover any chart for exact timestamp &amp; values
    </span>
    <span class="badge ok mono" style="margin-left:auto;">
      {transport === 'sse' ? 'LIVE · SSE' : transport === 'poll' ? 'LIVE · POLL FALLBACK' : 'SYNCING'}
    </span>
  </div>

  <div class="grid grid-4" style="margin-bottom: 12px;">
    <div class="card">
      <div class="card-head">
        <span class="card-label">CPU</span>
        <span class="badge mono">{snap.core_usage?.length || 0} cores</span>
      </div>
      <div class="metric-val">{num(snap.cpu_usage_percent).toFixed(1)}%</div>
      <div class="bar"><span class={barTone(num(snap.cpu_usage_percent))} style={`width:${Math.min(num(snap.cpu_usage_percent), 100).toFixed(1)}%`}></span></div>
    </div>

    <div class="card">
      <div class="card-head">
        <span class="card-label">Memory</span>
        <span class="badge mono">{memPct.toFixed(1)}%</span>
      </div>
      <div class="metric-val">{fmtBytes(snap.memory_used_bytes)}</div>
      <div class="metric-sub mono">of {fmtBytes(snap.memory_total_bytes)}</div>
      <div class="bar"><span class={barTone(memPct)} style={`width:${memPct.toFixed(1)}%`}></span></div>
    </div>

    <div class="card">
      <div class="card-head">
        <span class="card-label">Swap</span>
        <span class="badge mono">{swapPct.toFixed(1)}%</span>
      </div>
      <div class="metric-val">{fmtBytes(snap.swap_used_bytes)}</div>
      <div class="metric-sub mono">of {fmtBytes(snap.swap_total_bytes)}</div>
      <div class="bar"><span class={barTone(swapPct)} style={`width:${swapPct.toFixed(1)}%`}></span></div>
    </div>

    <div class="card">
      <div class="card-head">
        <span class="card-label">Uptime</span>
        <span class="badge mono">Load {num(snap.load_avg?.[0]).toFixed(2)}</span>
      </div>
      <div class="metric-val" style="font-size: 20px;">{fmtUptime(snap.uptime_secs)}</div>
      <div class="metric-sub mono">
        {(snap.load_avg || [0, 0, 0]).map((v) => num(v).toFixed(2)).join(' · ')}
      </div>
    </div>
  </div>

  <div class="card" style="margin-bottom: 12px;">
    <div class="card-head">
      <span class="card-label">CPU Utilization (%)</span>
      <span class="badge accent mono">{num(snap.cpu_usage_percent).toFixed(1)}%</span>
    </div>
    <SmoothChart
      series={[{ label: 'CPU', color: 'var(--accent)', data: winCpu, fill: true }]}
      timestamps={winTs}
      height={176}
      fixedMax={100}
      unit="%"
      ariaLabel="Smooth CPU utilization chart"
    />
  </div>

  <div class="grid grid-2" style="margin-bottom: 12px;">
    <div class="card">
      <div class="card-head">
        <span class="card-label">Memory &amp; Swap (%)</span>
        <span class="mono" style="font-size: 11.5px; color: var(--text-muted);">
          <span style="color: var(--ok);">●</span> RAM {memPct.toFixed(1)}% ·
          <span style="color: var(--warn);">●</span> Swap {swapPct.toFixed(1)}%
        </span>
      </div>
      <SmoothChart
        series={[
          { label: 'RAM', color: 'var(--ok)', data: winMem, fill: true },
          { label: 'Swap', color: 'var(--warn)', data: winSwap, fill: false, dashed: true },
        ]}
        timestamps={winTs}
        height={160}
        fixedMax={100}
        unit="%"
        ariaLabel="Smooth memory and swap utilization chart"
      />
    </div>

    <div class="card">
      <div class="card-head">
        <span class="card-label">Network Throughput</span>
        <span class="mono" style="font-size: 11.5px; color: var(--text-muted);">
          <span style="color: var(--ok);">●</span> ↓ {fmtRate(snap.net_rx_bps)} ·
          <span style="color: var(--accent);">●</span> ↑ {fmtRate(snap.net_tx_bps)}
        </span>
      </div>
      <SmoothChart
        series={[
          { label: 'RX', color: 'var(--ok)', data: winRx, fill: true },
          { label: 'TX', color: 'var(--accent)', data: winTx, fill: false, dashed: true },
        ]}
        timestamps={winTs}
        height={160}
        fixedMax={null}
        minMax={2048}
        unit="bps"
        ariaLabel="Smooth network throughput chart"
      />
    </div>
  </div>

  <div class="card" style="margin-bottom: 12px;">
    <div class="card-head">
      <span class="card-label">Per-Core Utilization</span>
      <span class="badge mono">{snap.core_usage?.length || 0} logical threads</span>
    </div>
    <div style="display: grid; grid-template-columns: repeat(auto-fill, minmax(96px, 1fr)); gap: 10px;">
      {#each snap.core_usage || [] as usage, i}
        <div style="background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 7px 9px;">
          <div style="display: flex; justify-content: space-between; font-size: 11px;" class="mono">
            <span style="color: var(--text-muted);">C{i}</span>
            <strong>{num(usage).toFixed(0)}%</strong>
          </div>
          <div class="bar" style="margin-top: 5px; height: 5px;">
            <span class={barTone(num(usage))} style={`width:${Math.min(num(usage), 100).toFixed(0)}%`}></span>
          </div>
        </div>
      {/each}
    </div>
  </div>

  <div class="grid grid-2">
    <div class="card">
      <div class="card-head">
        <span class="card-label">Storage Mounts</span>
        <span class="badge mono">{snap.disks?.length || 0}</span>
      </div>
      {#if !snap.disks?.length}
        <div style="color: var(--text-muted); font-size: 12.5px;">No disks reported.</div>
      {:else}
        <div style="display: flex; flex-direction: column; gap: 10px;">
          {#each snap.disks as d}
            {@const used = Math.max(0, num(d.total_bytes) - num(d.available_bytes))}
            {@const pct = num(d.total_bytes) > 0 ? (used / num(d.total_bytes)) * 100 : 0}
            <div>
              <div style="display: flex; justify-content: space-between; gap: 8px; font-size: 12px;" class="mono">
                <span style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap;">{d.mount_point}</span>
                <span style="color: var(--text-muted); flex-shrink: 0;">{fmtBytes(used)} / {fmtBytes(d.total_bytes)} ({pct.toFixed(0)}%)</span>
              </div>
              <div class="bar" style="margin-top: 4px;">
                <span class={barTone(pct)} style={`width:${pct.toFixed(1)}%`}></span>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </div>

    <div class="card">
      <div class="card-head">
        <span class="card-label">Thermals</span>
        <span class="badge mono">{snap.temperatures_c?.length || 0}</span>
      </div>
      {#if !snap.temperatures_c?.length}
        <div style="color: var(--text-muted); font-size: 12.5px;">
          No thermal sensors exposed on this host (common in VMs or restricted Windows accounts).
        </div>
      {:else}
        <div style="display: grid; grid-template-columns: repeat(auto-fill, minmax(155px, 1fr)); gap: 8px;">
          {#each snap.temperatures_c as [label, temp]}
            {@const t = num(temp)}
            {@const pct = Math.min(100, Math.max(0, (t / 105) * 100))}
            <div style="background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 8px 10px;">
              <div style="font-size: 11px; color: var(--text-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap;" title={label}>{label}</div>
              <div class="mono" style={`font-size: 16px; font-weight: 600; color: ${t >= 80 ? 'var(--err)' : t >= 65 ? 'var(--warn)' : 'var(--ok)'};`}>
                {fmtTemp(t, tempUnit)}
              </div>
              <div class="bar" style="margin-top: 5px; height: 4px;">
                <span class={t >= 80 ? 'err' : t >= 65 ? 'warn' : 'ok'} style={`width:${pct.toFixed(0)}%`}></span>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </div>
  </div>
{/if}
