<script>
  import { onMount } from 'svelte';
  import { apiFetch, fmtDateTime } from '../lib/api.js';

  let { session, onLogout = () => {} } = $props();

  let currentPassword = $state('');
  let newPassword = $state('');
  let msg = $state('');
  let err = $state('');
  let audit = $state([]);
  let busy = $state(false);

  async function loadAudit() {
    try {
      const data = await apiFetch('/api/auth/audit');
      audit = data.events || [];
    } catch {
      // ignore if endpoint disabled
    }
  }

  async function changePassword(e) {
    e.preventDefault();
    busy = true;
    err = '';
    msg = '';
    try {
      await apiFetch('/api/auth/password', {
        method: 'POST',
        json: { current_password: currentPassword, new_password: newPassword },
      });
      currentPassword = '';
      newPassword = '';
      msg = 'Password updated (stored as Argon2id hash).';
      loadAudit();
    } catch (ex) {
      err = ex.message;
    } finally {
      busy = false;
    }
  }

  onMount(loadAudit);
</script>

<div class="grid grid-2" style="margin-bottom: 14px;">
  <div class="card">
    <div class="card-head">
      <span class="card-label">Active Session</span>
      <span class="badge ok">Argon2id</span>
    </div>
    <div class="mono" style="font-size: 13px; margin-bottom: 6px;">User: <strong>{session.username}</strong></div>
    <div class="mono" style="font-size: 12px; color: var(--text-muted); margin-bottom: 14px;">
      Signed in: {fmtDateTime(session.created_at_ms)}
    </div>
    <button class="btn danger sm" onclick={onLogout}>Sign out</button>
  </div>

  <form class="card" onsubmit={changePassword}>
    <div class="card-head">
      <span class="card-label">Change Password</span>
    </div>
    {#if err}<div class="alert err">{err}</div>{/if}
    {#if msg}<div class="alert ok">{msg}</div>{/if}
    <div class="field">
      <label for="cur-pw">Current password</label>
      <input id="cur-pw" class="input" type="password" bind:value={currentPassword} required />
    </div>
    <div class="field">
      <label for="new-pw">New password (min 8 chars)</label>
      <input id="new-pw" class="input" type="password" minlength="8" bind:value={newPassword} required />
    </div>
    <button class="btn primary sm" type="submit" disabled={busy}>
      {busy ? 'Updating…' : 'Update Password'}
    </button>
  </form>
</div>

<div class="card">
  <div class="card-head">
    <span class="card-label">Security Audit Log (In-Memory Ring Buffer)</span>
    <button class="btn sm" onclick={loadAudit}>Refresh</button>
  </div>
  <div class="table-wrap">
    <table>
      <thead>
        <tr>
          <th style="width: 170px;">Time</th>
          <th style="width: 120px;">Actor</th>
          <th style="width: 160px;">Event</th>
          <th>Detail</th>
        </tr>
      </thead>
      <tbody>
        {#if !audit.length}
          <tr><td colspan="4" class="empty">No events recorded yet.</td></tr>
        {:else}
          {#each audit as ev}
            <tr>
              <td class="mono" style="font-size: 11.5px; color: var(--text-muted);">{fmtDateTime(ev.timestamp_unix_ms)}</td>
              <td class="mono">{ev.actor}</td>
              <td><span class="badge accent">{ev.action}</span></td>
              <td class="mono" style="font-size: 12px; color: var(--text-muted);">{ev.detail}</td>
            </tr>
          {/each}
        {/if}
      </tbody>
    </table>
  </div>
</div>
