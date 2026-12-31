<script>
  import { onMount } from 'svelte';
  import { apiFetch, fmtBytes, fmtUptime } from '../lib/api.js';

  let specs = $state(null);
  let loading = $state(true);
  let err = $state('');
  let copied = $state('');

  async function load() {
    loading = true;
    err = '';
    try {
      specs = await apiFetch('/api/system/specs');
    } catch (e) {
      err = e.message;
    } finally {
      loading = false;
    }
  }

  function toMarkdown(s) {
    if (!s) return '';
    return [
      `# System Specifications — ${s.os?.hostname || 'host'}`,
      `- **OS:** ${s.os?.pretty_name || ''} (${s.os?.arch || ''})`,
      `- **Kernel:** ${s.os?.kernel || ''}`,
      `- **Hardware:** ${s.hardware?.vendor || ''} ${s.hardware?.product || ''}${s.hardware?.soc ? ` · SoC: ${s.hardware.soc}` : ''}`.trim(),
      `- **CPU:** ${s.cpu?.model || ''} (${s.cpu?.physical_cores || 0}C / ${s.cpu?.logical_threads || 0}T, max ${s.cpu?.max_mhz || 0} MHz)`,
      `- **Memory:** ${fmtBytes(s.memory?.total_bytes || 0)} (swap ${fmtBytes(s.memory?.swap_total_bytes || 0)})`,
      `- **Virtualization:** ${s.os?.virtualization || 'bare-metal'}`,
      `- **FerroHelm:** v${s.security?.ferrohelm_version || '0.1.0'}`,
    ].join('\n');
  }

  async function copyText(label, text) {
    try {
      await navigator.clipboard.writeText(text);
      copied = label;
      setTimeout(() => (copied = ''), 2000);
    } catch {
      copied = 'Clipboard unavailable';
    }
  }

  onMount(load);
</script>

<div class="toolbar">
  <button class="btn sm" onclick={load} disabled={loading}>{loading ? 'Refreshing…' : 'Refresh'}</button>
  <button class="btn sm" disabled={!specs} onclick={() => copyText('Copied Markdown summary.', toMarkdown(specs))}>Copy Markdown</button>
  <button class="btn sm" disabled={!specs} onclick={() => copyText('Copied specs JSON.', JSON.stringify(specs, null, 2))}>Copy JSON</button>
  {#if specs?.source}
    <span class="badge ok mono" style="margin-left: auto;">{specs.source}</span>
  {/if}
</div>

{#if err}<div class="alert err">{err}</div>{/if}
{#if copied}<div class="alert ok">{copied}</div>{/if}

{#if loading && !specs}
  <div class="empty mono">Collecting hardware &amp; OS specifications…</div>
{:else if specs}
  <div class="card" style="margin-bottom: 14px;">
    <div style="display:flex;align-items:center;justify-content:space-between;flex-wrap:wrap;gap:12px;">
      <div>
        <div class="card-label">Host Identity</div>
        <div style="font-size: 20px; font-weight: 700; letter-spacing: -0.02em; margin-top: 2px;">
          {specs.os?.hostname || 'host'}
        </div>
        <div class="mono" style="font-size: 12px; color: var(--text-muted); margin-top: 2px;">
          {specs.os?.pretty_name} · Kernel {specs.os?.kernel} · {specs.os?.arch}
        </div>
      </div>
      <div style="display:flex;gap:6px;flex-wrap:wrap;">
        <span class="badge accent mono">{specs.os?.virtualization && specs.os.virtualization !== 'none' ? specs.os.virtualization : 'bare-metal'}</span>
        {#if specs.os?.timezone}<span class="badge mono">{specs.os.timezone}</span>{/if}
        {#if specs.os?.uptime_secs}<span class="badge ok mono">up {fmtUptime(specs.os.uptime_secs)}</span>{/if}
      </div>
    </div>
  </div>

  <div class="grid grid-2" style="margin-bottom: 14px;">
    <div class="card">
      <div class="card-head">
        <span class="card-label">Processor (CPU)</span>
        <span class="badge mono">{specs.cpu?.physical_cores || 0}C / {specs.cpu?.logical_threads || 0}T</span>
      </div>
      <div style="font-weight: 600; font-size: 13.5px; margin-bottom: 10px;">
        {specs.cpu?.model || 'Unknown CPU'}
      </div>
      <div style="display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:8px;font-size:12px;" class="mono">
        <div><span style="color:var(--text-muted);">Vendor:</span> {specs.cpu?.vendor || '—'}</div>
        <div><span style="color:var(--text-muted);">Governor:</span> {specs.cpu?.governor || '—'}</div>
        <div><span style="color:var(--text-muted);">Current:</span> {specs.cpu?.current_mhz ? `${specs.cpu.current_mhz} MHz` : '—'}</div>
        <div><span style="color:var(--text-muted);">Max:</span> {specs.cpu?.max_mhz ? `${specs.cpu.max_mhz} MHz` : '—'}</div>
        <div><span style="color:var(--text-muted);">Cache:</span> {specs.cpu?.cache || '—'}</div>
      </div>
      {#if specs.cpu?.flags?.length}
        <div style="display:flex;gap:4px;flex-wrap:wrap;margin-top:10px;">
          {#each specs.cpu.flags as f}
            <span class="badge mono">{f}</span>
          {/each}
        </div>
      {/if}
    </div>

    <div class="card">
      <div class="card-head">
        <span class="card-label">
          {specs.hardware?.firmware_kind === 'Device Tree' ? 'Hardware & Device Tree (SBC)' : 'Hardware & Firmware (DMI)'}
        </span>
        <span class="badge mono">{specs.hardware?.firmware_kind || specs.hardware?.bios_vendor || 'UEFI/BIOS'}</span>
      </div>
      <div style="display:grid;grid-template-columns:130px 1fr;gap:6px 10px;font-size:12.5px;" class="mono">
        <span style="color:var(--text-muted);">Manufacturer</span><span>{specs.hardware?.vendor || '—'}</span>
        <span style="color:var(--text-muted);">{specs.hardware?.firmware_kind === 'Device Tree' ? 'Board Model' : 'Product'}</span><span>{specs.hardware?.product || specs.hardware?.board || '—'}</span>
        {#if specs.hardware?.firmware_kind === 'Device Tree'}
          <span style="color:var(--text-muted);">SoC / Platform</span><span>{specs.hardware?.soc || '—'}</span>
          <span style="color:var(--text-muted);">Compatible</span>
          <span style="font-size:11.5px;word-break:break-word;">{specs.hardware?.compatible?.length ? specs.hardware.compatible.join(', ') : '—'}</span>
        {:else}
          <span style="color:var(--text-muted);">Board</span><span>{specs.hardware?.board || '—'}</span>
          <span style="color:var(--text-muted);">BIOS Version</span><span>{specs.hardware?.bios_version || '—'}</span>
          <span style="color:var(--text-muted);">BIOS Date</span><span>{specs.hardware?.bios_date || '—'}</span>
        {/if}
      </div>
    </div>

    <div class="card">
      <div class="card-head">
        <span class="card-label">Memory &amp; Swap</span>
        <span class="badge mono">{fmtBytes(specs.memory?.total_bytes || 0)}</span>
      </div>
      <div style="display:grid;grid-template-columns:140px 1fr;gap:6px 10px;font-size:12.5px;" class="mono">
        <span style="color:var(--text-muted);">Total RAM</span><span>{fmtBytes(specs.memory?.total_bytes || 0)}</span>
        <span style="color:var(--text-muted);">Available RAM</span><span>{fmtBytes(specs.memory?.available_bytes || 0)}</span>
        <span style="color:var(--text-muted);">Total Swap</span><span>{fmtBytes(specs.memory?.swap_total_bytes || 0)}</span>
        <span style="color:var(--text-muted);">Free Swap</span><span>{fmtBytes(specs.memory?.swap_free_bytes || 0)}</span>
        <span style="color:var(--text-muted);">HugePages</span><span>{specs.memory?.hugepages_total ?? 0} ({specs.memory?.hugepage_size_kb ?? 0} KB)</span>
      </div>
    </div>

    <div class="card">
      <div class="card-head">
        <span class="card-label">Security &amp; Runtime</span>
        <span class="badge ok mono">v{specs.security?.ferrohelm_version}</span>
      </div>
      <div style="display:grid;grid-template-columns:140px 1fr;gap:6px 10px;font-size:12.5px;" class="mono">
        <span style="color:var(--text-muted);">AppArmor</span><span>{specs.security?.apparmor || 'n/a'}</span>
        <span style="color:var(--text-muted);">SELinux</span><span>{specs.security?.selinux || 'n/a'}</span>
        <span style="color:var(--text-muted);">Core RSS / Vm</span>
        <span>{specs.security?.ferrohelm_rss_kb ? `${(specs.security.ferrohelm_rss_kb / 1024).toFixed(2)} MB` : '—'} / {specs.security?.ferrohelm_vm_kb ? `${(specs.security.ferrohelm_vm_kb / 1024).toFixed(1)} MB` : '—'}</span>
        <span style="color:var(--text-muted);">GPU / DRI</span>
        <span>{specs.security?.dri_devices?.length ? specs.security.dri_devices.join(', ') : 'None exposed'}</span>
      </div>
    </div>
  </div>

  <div class="grid grid-2">
    <div class="card">
      <div class="card-head">
        <span class="card-label">Block Storage Devices ({specs.storage?.length || 0})</span>
      </div>
      <div class="table-wrap">
        <table>
          <thead><tr><th>Device</th><th>Type</th><th>Model</th><th>Size</th></tr></thead>
          <tbody>
            {#if !specs.storage?.length}
              <tr><td colspan="4" class="empty">No physical block devices reported.</td></tr>
            {:else}
              {#each specs.storage as d (d.name)}
                <tr>
                  <td class="mono">/dev/{d.name}</td>
                  <td><span class="badge accent">{d.kind}</span></td>
                  <td class="mono" style="font-size:12px;">{d.model || '—'}</td>
                  <td class="mono">{fmtBytes(d.size_bytes)}</td>
                </tr>
              {/each}
            {/if}
          </tbody>
        </table>
      </div>
    </div>

    <div class="card">
      <div class="card-head">
        <span class="card-label">Network Adapters ({specs.network?.length || 0})</span>
      </div>
      <div class="table-wrap">
        <table>
          <thead><tr><th>NIC</th><th>State</th><th>Speed</th><th>MTU</th><th>Driver</th></tr></thead>
          <tbody>
            {#if !specs.network?.length}
              <tr><td colspan="5" class="empty">No non-loopback interfaces reported.</td></tr>
            {:else}
              {#each specs.network as n (n.name)}
                <tr>
                  <td class="mono">{n.name}</td>
                  <td><span class={`badge ${n.state === 'up' ? 'ok' : ''}`}>{n.state || '—'}</span></td>
                  <td class="mono">{n.speed_mbps ? `${n.speed_mbps} Mbps` : '—'}</td>
                  <td class="mono">{n.mtu || '—'}</td>
                  <td class="mono" style="font-size:11.5px;color:var(--text-muted);">{n.driver || '—'}</td>
                </tr>
              {/each}
            {/if}
          </tbody>
        </table>
      </div>
    </div>
  </div>
{/if}
