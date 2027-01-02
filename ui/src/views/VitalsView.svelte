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
  let thermalHist = $state({});
  let selectedThermalId = $state('');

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

    const sensors = Array.isArray(data.thermal_sensors) ? data.thermal_sensors : [];
    if (sensors.length) {
      const next = { ...thermalHist };
      for (const s of sensors) {
        const val = num(s.temp_c);
        const prev = next[s.id];
        if (!prev) {
          next[s.id] = { min: val, max: val, series: [val] };
        } else {
          next[s.id] = {
            min: Math.min(prev.min, val),
            max: Math.max(prev.max, val),
            series: [...prev.series.slice(-(cap - 1)), val],
          };
        }
      }
      thermalHist = next;
    }
  }

  function defaultThresholds(cat) {
    if (cat === 'Storage') return [50, 65];
    if (cat === 'Battery') return [45, 55];
    if (cat === 'GPU') return [75, 90];
    if (cat === 'Board') return [65, 80];
    return [70, 85];
  }

  function thermalTone(s) {
    const t = num(s.temp_c);
    const [dWarn, dCrit] = defaultThresholds(s.category);
    const warn = s.max_c != null ? num(s.max_c) : dWarn;
    const crit = s.crit_c != null ? num(s.crit_c) : dCrit;
    if (t >= crit) return 'err';
    if (t >= warn) return 'warn';
    return 'ok';
  }

  function thermalCeiling(s) {
    const [, dCrit] = defaultThresholds(s.category);
    return s.crit_c != null ? Math.max(num(s.crit_c), 50) : Math.max(dCrit + 10, 65);
  }

  function displayTempVal(c) {
    return tempUnit === 'f' ? (num(c) * 9) / 5 + 32 : num(c);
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

  const CAT_ORDER = ['CPU', 'GPU', 'Storage', 'Board', 'Battery', 'Other'];
  const sensorList = $derived(Array.isArray(snap?.thermal_sensors) && snap.thermal_sensors.length
    ? snap.thermal_sensors
    : (snap?.temperatures_c || []).map(([label, temp_c], i) => ({
        id: `legacy:${i}`,
        label,
        category: 'Other',
        temp_c,
        max_c: null,
        crit_c: null,
        source: 'sysinfo',
      }))
  );
  const groupedThermals = $derived(
    CAT_ORDER
      .map((cat) => ({ cat, items: sensorList.filter((s) => (s.category || 'Other') === cat) }))
      .filter((g) => g.items.length > 0)
  );
  const pinnedSensor = $derived(sensorList.find((s) => s.id === selectedThermalId) || null);
  const pinnedSeries = $derived(
    pinnedSensor ? (thermalHist[pinnedSensor.id]?.series || []).slice(-maxPts).map(displayTempVal) : []
  );
  const fanList = $derived(Array.isArray(snap?.fans) ? snap.fans : []);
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
        <span class="card-label">Cooling Fans</span>
        <span class="badge mono">{fanList.length}</span>
      </div>
      {#if !fanList.length}
        <div style="color: var(--text-muted); font-size: 12.5px;">
          No fan speed sensors exposed on this host (fanless SBC, VM, or Windows without LibreHardwareMonitor / NVIDIA GPU).
        </div>
      {:else}
        <div style="display: grid; grid-template-columns: repeat(auto-fill, minmax(168px, 1fr)); gap: 8px;">
          {#each fanList as fan}
            {@const active = (fan.rpm != null && fan.rpm > 0) || (fan.percent != null && fan.percent > 0)}
            {@const pct = fan.percent != null ? fan.percent : fan.rpm != null ? Math.min(100, (fan.rpm / 3500) * 100) : 0}
            <div style="background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 9px 10px;">
              <div style="display:flex;justify-content:space-between;align-items:center;gap:6px;margin-bottom:3px;">
                <span class="badge" style="font-size:10px;padding:1px 5px;">{fan.category}</span>
                <span class="mono" style="font-size:10px;color:var(--text-dim);">{fan.source}</span>
              </div>
              <div style="font-size: 11px; color: var(--text-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap;" title={fan.label}>{fan.label}</div>
              <div style="display:flex;align-items:baseline;justify-content:space-between;gap:6px;margin-top:3px;">
                <div class="mono" style={`font-size: 16px; font-weight: 600; color: ${active ? 'var(--text)' : 'var(--text-dim)'};`}>
                  {#if fan.rpm != null}
                    {fan.rpm.toLocaleString()} <span style="font-size:11px;font-weight:400;">RPM</span>
                  {:else if fan.percent != null}
                    {fan.percent}%
                  {:else}
                    —
                  {/if}
                </div>
                {#if fan.rpm != null && fan.percent != null}
                  <span class="mono" style="font-size:11px;color:var(--text-muted);">{fan.percent}%</span>
                {:else if fan.rpm === 0}
                  <span style="font-size:10px;color:var(--text-dim);">idle</span>
                {/if}
              </div>
              <div class="bar" style="margin-top: 5px; height: 4px;">
                <span class={active ? 'ok' : ''} style={`width:${Math.max(0, Math.min(100, pct)).toFixed(0)}%`}></span>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </div>
  </div>

  <div class="card" style="margin-top: 12px;">
    <div class="card-head">
      <span class="card-label">Thermals (CPU · GPU · Storage · Board)</span>
      <span style="display:inline-flex;align-items:center;gap:6px;">
        <span style="font-size:11px;color:var(--text-dim);">Click any sensor to graph</span>
        <span class="badge mono">{sensorList.length}</span>
      </span>
    </div>
    {#if !sensorList.length}
      <div style="color: var(--text-muted); font-size: 12.5px;">
        No thermal sensors exposed on this host (common in VMs or restricted Windows accounts without LibreHardwareMonitor / NVIDIA GPU).
      </div>
    {:else}
      <div style="display: flex; flex-direction: column; gap: 12px;">
        {#each groupedThermals as group}
          <div>
            <div style="font-size:10.5px;font-weight:600;text-transform:uppercase;letter-spacing:0.06em;color:var(--text-muted);margin-bottom:6px;">
              {group.cat} ({group.items.length})
            </div>
            <div style="display: grid; grid-template-columns: repeat(auto-fill, minmax(175px, 1fr)); gap: 8px;">
              {#each group.items as s}
                {@const t = num(s.temp_c)}
                {@const tone = thermalTone(s)}
                {@const pct = Math.min(100, Math.max(0, (t / thermalCeiling(s)) * 100))}
                {@const stats = thermalHist[s.id]}
                {@const isSel = selectedThermalId === s.id}
                <button
                  type="button"
                  onclick={() => (selectedThermalId = isSel ? '' : s.id)}
                  style={`text-align:left;cursor:pointer;font:inherit;color:inherit;background: var(--surface-elev); border: 1px solid ${isSel ? 'var(--accent)' : 'var(--border)'}; border-radius: var(--radius-sm); padding: 8px 10px;`}
                >
                  <div style="display:flex;justify-content:space-between;align-items:center;gap:6px;">
                    <span style="font-size: 11px; color: var(--text-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap;" title={s.label}>{s.label}</span>
                    <span class="mono" style="font-size:9.5px;color:var(--text-dim);flex-shrink:0;">{s.source}</span>
                  </div>
                  <div class="mono" style={`font-size: 16px; font-weight: 600; color: var(--${tone}); margin-top:2px;`}>
                    {fmtTemp(t, tempUnit)}
                  </div>
                  <div class="bar" style="margin-top: 5px; height: 4px;">
                    <span class={tone} style={`width:${pct.toFixed(0)}%`}></span>
                  </div>
                  {#if stats}
                    <div class="mono" style="font-size:10px;color:var(--text-dim);margin-top:4px;display:flex;justify-content:space-between;">
                      <span>min {fmtTemp(stats.min, tempUnit)}</span>
                      <span>max {fmtTemp(stats.max, tempUnit)}</span>
                    </div>
                  {/if}
                </button>
              {/each}
            </div>
          </div>
        {/each}
      </div>

      {#if pinnedSensor}
        <div style="margin-top:14px;padding-top:12px;border-top:1px solid var(--border);">
          <div class="card-head" style="margin-bottom:6px;">
            <span class="card-label">{pinnedSensor.label} ({pinnedSensor.category})</span>
            <button type="button" class="btn sm ghost" onclick={() => (selectedThermalId = '')}>Close chart</button>
          </div>
          <SmoothChart
            series={[{ label: pinnedSensor.label, color: 'var(--accent)', data: pinnedSeries, fill: true }]}
            timestamps={winTs.slice(-pinnedSeries.length)}
            height={140}
            fixedMax={null}
            minMax={tempUnit === 'f' ? 140 : 65}
            unit={tempUnit === 'f' ? '°F' : '°C'}
            ariaLabel={`Live temperature chart for ${pinnedSensor.label}`}
          />
        </div>
      {/if}
    {/if}
  </div>
{/if}
