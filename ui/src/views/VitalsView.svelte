<script>
  import { onDestroy, onMount } from 'svelte';
  import { fmtBytes, fmtRate, fmtUptime } from '../lib/api.js';

  let { onStatus = () => {} } = $props();

  let snap = $state(null);
  let err = $state('');
  let cpuHist = $state([]);
  let rxHist = $state([]);
  let txHist = $state([]);
  const MAX_PTS = 40;
  let es;

  function sparkPath(values, maxVal = 100) {
    if (!values.length) return '';
    const w = 240;
    const h = 44;
    const denom = Math.max(maxVal, 1);
    return values
      .map((v, i) => {
        const x = values.length === 1 ? w : (i / (MAX_PTS - 1)) * w;
        const y = h - Math.min(Math.max(v / denom, 0), 1) * (h - 4) - 2;
        return `${i === 0 ? 'M' : 'L'}${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(' ');
  }

  function barTone(pct) {
    if (pct >= 88) return 'err';
    if (pct >= 70) return 'warn';
    return 'ok';
  }

  onMount(() => {
    onStatus('connecting');
    es = new EventSource('/api/vitals/stream', { withCredentials: true });
    es.onopen = () => {
      err = '';
      onStatus('live');
    };
    es.onmessage = (ev) => {
      try {
        const data = JSON.parse(ev.data);
        snap = data;
        cpuHist = [...cpuHist.slice(-(MAX_PTS - 1)), data.cpu_usage_percent || 0];
        rxHist = [...rxHist.slice(-(MAX_PTS - 1)), data.net_rx_bps || 0];
        txHist = [...txHist.slice(-(MAX_PTS - 1)), data.net_tx_bps || 0];
        onStatus('live');
      } catch {
        // skip malformed event
      }
    };
    es.onerror = () => {
      err = 'Telemetry stream interrupted — reconnecting…';
      onStatus('error');
    };
  });

  onDestroy(() => {
    es?.close();
    onStatus('idle');
  });

  const memPct = $derived(snap && snap.memory_total_bytes > 0 ? (snap.memory_used_bytes / snap.memory_total_bytes) * 100 : 0);
  const swapPct = $derived(snap && snap.swap_total_bytes > 0 ? (snap.swap_used_bytes / snap.swap_total_bytes) * 100 : 0);
  const netMax = $derived(Math.max(1024, ...rxHist, ...txHist));
</script>

{#if err}
  <div class="alert err">{err}</div>
{/if}

{#if !snap}
  <div class="empty mono">Waiting for telemetry stream (SSE pauses automatically when tab closes)…</div>
{:else}
  <div class="grid grid-4" style="margin-bottom: 12px;">
    <div class="card">
      <div class="card-head">
        <span class="card-label">CPU</span>
        <span class="badge mono">{snap.core_usage?.length || 0} cores</span>
      </div>
      <div class="metric-val">{snap.cpu_usage_percent.toFixed(1)}%</div>
      <svg viewBox="0 0 240 44" style="width: 100%; height: 40px; margin-top: 8px;" aria-label="CPU history">
        <path d={sparkPath(cpuHist, 100)} fill="none" stroke="var(--accent)" stroke-width="2" />
      </svg>
    </div>

    <div class="card">
      <div class="card-head">
        <span class="card-label">Memory</span>
        <span class="badge mono">{memPct.toFixed(0)}%</span>
      </div>
      <div class="metric-val">{fmtBytes(snap.memory_used_bytes)}</div>
      <div class="metric-sub mono">of {fmtBytes(snap.memory_total_bytes)}</div>
      <div class="bar"><span class={barTone(memPct)} style={`width:${memPct.toFixed(1)}%`}></span></div>
    </div>

    <div class="card">
      <div class="card-head">
        <span class="card-label">Swap</span>
        <span class="badge mono">{swapPct.toFixed(0)}%</span>
      </div>
      <div class="metric-val">{fmtBytes(snap.swap_used_bytes)}</div>
      <div class="metric-sub mono">of {fmtBytes(snap.swap_total_bytes)}</div>
      <div class="bar"><span class={barTone(swapPct)} style={`width:${swapPct.toFixed(1)}%`}></span></div>
    </div>

    <div class="card">
      <div class="card-head">
        <span class="card-label">Uptime</span>
        <span class="badge mono">Load {snap.load_avg[0].toFixed(2)}</span>
      </div>
      <div class="metric-val" style="font-size: 20px;">{fmtUptime(snap.uptime_secs)}</div>
      <div class="metric-sub mono">
        {snap.load_avg.map((v) => v.toFixed(2)).join(' · ')}
      </div>
    </div>
  </div>

  <div class="grid grid-2" style="margin-bottom: 12px;">
    <div class="card">
      <div class="card-head">
        <span class="card-label">Network Throughput</span>
        <span class="mono" style="font-size: 11.5px; color: var(--text-muted);">
          ↓ {fmtRate(snap.net_rx_bps)} · ↑ {fmtRate(snap.net_tx_bps)}
        </span>
      </div>
      <svg viewBox="0 0 240 44" style="width: 100%; height: 64px;" aria-label="Network history">
        <path d={sparkPath(rxHist, netMax)} fill="none" stroke="var(--ok)" stroke-width="2" />
        <path d={sparkPath(txHist, netMax)} fill="none" stroke="var(--accent)" stroke-width="1.6" stroke-dasharray="4 3" />
      </svg>
      <div class="metric-sub mono" style="display: flex; gap: 14px;">
        <span><span style="color: var(--ok);">●</span> RX {fmtRate(snap.net_rx_bps)}</span>
        <span><span style="color: var(--accent);">●</span> TX {fmtRate(snap.net_tx_bps)}</span>
      </div>
    </div>

    <div class="card">
      <div class="card-head">
        <span class="card-label">Per-Core Utilization</span>
      </div>
      <div style="display: grid; grid-template-columns: repeat(auto-fill, minmax(76px, 1fr)); gap: 8px;">
        {#each snap.core_usage || [] as usage, i}
          <div>
            <div style="display: flex; justify-content: space-between; font-size: 11px;" class="mono">
              <span style="color: var(--text-muted);">C{i}</span>
              <span>{usage.toFixed(0)}%</span>
            </div>
            <div class="bar" style="margin-top: 4px; height: 5px;">
              <span class={barTone(usage)} style={`width:${Math.min(usage, 100).toFixed(0)}%`}></span>
            </div>
          </div>
        {/each}
      </div>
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
            {@const used = Math.max(0, d.total_bytes - d.available_bytes)}
            {@const pct = d.total_bytes > 0 ? (used / d.total_bytes) * 100 : 0}
            <div>
              <div style="display: flex; justify-content: space-between; gap: 8px; font-size: 12px;" class="mono">
                <span style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap;">{d.mount_point}</span>
                <span style="color: var(--text-muted); flex-shrink: 0;">{fmtBytes(used)} / {fmtBytes(d.total_bytes)}</span>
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
        <div style="display: grid; grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); gap: 8px;">
          {#each snap.temperatures_c as [label, temp]}
            <div style="background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 8px 10px;">
              <div style="font-size: 11px; color: var(--text-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap;" title={label}>{label}</div>
              <div class="mono" style={`font-size: 16px; font-weight: 600; color: ${temp >= 80 ? 'var(--err)' : temp >= 65 ? 'var(--warn)' : 'var(--ok)'};`}>
                {temp.toFixed(1)} °C
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </div>
  </div>
{/if}
