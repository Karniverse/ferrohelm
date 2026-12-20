<script>
  import { onMount } from 'svelte';
  import { apiFetch, fmtUptime } from '../lib/api.js';

  let { session = {} } = $props();

  let nodes = $state([]);
  let loading = $state(false);
  let err = $state('');
  let msg = $state('');
  let name = $state('');
  let url = $state('');
  let token = $state('');

  async function poll() {
    loading = true;
    err = '';
    try {
      const data = await apiFetch('/api/fleet/poll');
      nodes = data.nodes || [];
    } catch (e) {
      err = e.message;
    } finally {
      loading = false;
    }
  }

  async function addPeer(e) {
    e.preventDefault();
    err = '';
    msg = '';
    try {
      await apiFetch('/api/fleet/peers', {
        method: 'POST',
        json: { name: name.trim(), url: url.trim(), token: token.trim() },
      });
      name = '';
      url = '';
      token = '';
      msg = 'Peer added to Fleet Watch.';
      poll();
    } catch (ex) {
      err = ex.message;
    }
  }

  async function removePeer(id) {
    err = '';
    try {
      await apiFetch(`/api/fleet/peers/${encodeURIComponent(id)}`, { method: 'DELETE' });
      poll();
    } catch (ex) {
      err = ex.message;
    }
  }

  onMount(poll);
</script>

<div class="toolbar">
  <button class="btn primary sm" onclick={poll} disabled={loading}>{loading ? 'Polling…' : 'Poll Fleet Now'}</button>
  <span class="mono" style="font-size:11.5px;color:var(--text-muted);">
    Zero background polling — nodes are queried only while you view or refresh this tab.
  </span>
  <span class="badge mono" style="margin-left:auto;">{nodes.length} node(s)</span>
</div>

{#if err}<div class="alert err">{err}</div>{/if}
{#if msg}<div class="alert ok">{msg}</div>{/if}

{#if session.role === 'admin'}
  <form class="card" onsubmit={addPeer} style="margin-bottom: 14px;">
    <div class="card-head">
      <span class="card-label">Add Remote FerroHelm Node</span>
      <span class="badge mono">Bearer fh_… (viewer token recommended)</span>
    </div>
    <div style="display:flex;gap:8px;flex-wrap:wrap;">
      <input class="input" style="max-width:160px;" bind:value={name} placeholder="Node name" required />
      <input class="input mono" style="flex:1;min-width:210px;" bind:value={url} placeholder="http://192.168.1.10:9090" required />
      <input class="input mono" style="flex:1;min-width:200px;" type="password" bind:value={token} placeholder="Scoped API token (fh_…)" required />
      <button class="btn primary sm" type="submit">Add Node</button>
    </div>
  </form>
{/if}

{#if !nodes.length}
  <div class="card empty">
    No remote nodes added yet. Mint a read-only <strong>viewer</strong> API token in <strong>Security</strong> on any FerroHelm host, then add it above for a unified zero-agent cluster overview.
  </div>
{:else}
  <div class="grid grid-3">
    {#each nodes as n (n.id)}
      <div class="card">
        <div class="card-head">
          <div style="display:flex;align-items:center;gap:8px;min-width:0;">
            <span class={`dot ${n.online ? 'ok' : 'err'}`}></span>
            <strong style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">{n.name}</strong>
          </div>
          <span class={`badge ${n.online ? 'ok' : 'err'}`}>{n.online ? `Score ${n.doctor_score}` : 'offline'}</span>
        </div>
        <div class="mono" style="font-size:11px;color:var(--text-muted);margin-bottom:10px;word-break:break-all;">{n.url}</div>
        {#if n.online}
          <div style="display:grid;grid-template-columns:repeat(2,1fr);gap:8px;font-size:12px;" class="mono">
            <div><span style="color:var(--text-muted);">CPU:</span> <strong>{Number(n.cpu_pct || 0).toFixed(1)}%</strong></div>
            <div><span style="color:var(--text-muted);">RAM:</span> <strong>{Number(n.mem_pct || 0).toFixed(1)}%</strong></div>
            <div><span style="color:var(--text-muted);">RSS:</span> {(Number(n.rss_kb || 0) / 1024).toFixed(2)} MB</div>
            <div><span style="color:var(--text-muted);">Up:</span> {fmtUptime(n.uptime_secs)}</div>
            <div><span style="color:var(--text-muted);">Mods:</span> {n.external_running}/{n.external_installed}</div>
            <div><span style="color:var(--text-muted);">OS:</span> {n.os}/{n.arch}</div>
          </div>
          <div style="display:flex;gap:5px;flex-wrap:wrap;margin-top:10px;">
            <span class={`badge ${n.helper_ok ? 'ok' : 'warn'}`}>helper {n.helper_ok ? 'ok' : 'off'}</span>
            <span class={`badge ${n.audit_ok ? 'ok' : 'err'}`}>audit {n.audit_ok ? 'ok' : 'alert'}</span>
          </div>
        {:else}
          <div class="alert err" style="margin-bottom:8px;font-size:11.5px;">{n.error}</div>
        {/if}
        {#if session.role === 'admin'}
          <div style="margin-top:10px;display:flex;justify-content:flex-end;">
            <button class="btn danger sm" onclick={() => removePeer(n.id)}>Remove</button>
          </div>
        {/if}
      </div>
    {/each}
  </div>
{/if}
