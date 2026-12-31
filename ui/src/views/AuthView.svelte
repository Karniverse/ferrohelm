<script>
  import { onMount } from 'svelte';
  import { apiFetch, fmtDateTime } from '../lib/api.js';

  let { session, onLogout = () => {}, onTotpChanged = () => {} } = $props();

  let currentPassword = $state('');
  let newPassword = $state('');
  let msg = $state('');
  let err = $state('');
  let busy = $state(false);

  // Audit
  let audit = $state([]);
  let auditFilter = $state('');
  let chainStatus = $state(null);

  // Sessions & API Tokens
  let sessions = $state([]);
  let pendingRevokeScope = $state(''); // '' | 'mine' | 'all'
  let tokens = $state([]);
  let newTokName = $state('');
  let newTokRole = $state('viewer');
  let newTokDays = $state(90);
  let mintedToken = $state('');

  // Users (Admin only)
  let users = $state([]);
  let osUsers = $state([]);
  let osUsersSupported = $state(false);
  let newUser = $state({ username: '', password: '', role: 'operator', os_user: '', os_file_rw: false });

  // TOTP 2FA
  let totpSetup = $state(null);
  let totpCode = $state('');
  let recoveryCodes = $state([]);
  let disablePw = $state('');
  let disableCode = $state('');

  const filteredAudit = $derived(
    auditFilter.trim()
      ? audit.filter((ev) => {
          const q = auditFilter.toLowerCase();
          return (
            (ev.actor || '').toLowerCase().includes(q) ||
            (ev.action || '').toLowerCase().includes(q) ||
            (ev.detail || '').toLowerCase().includes(q)
          );
        })
      : audit,
  );

  async function loadAll() {
    const tasks = [
      apiFetch('/api/auth/audit').then((d) => (audit = d.events || [])).catch(() => {}),
      apiFetch('/api/auth/sessions').then((d) => (sessions = d.sessions || [])).catch(() => {}),
      apiFetch('/api/auth/tokens').then((d) => (tokens = d.tokens || [])).catch(() => {}),
    ];
    if (session.role === 'admin') {
      tasks.push(apiFetch('/api/auth/users').then((d) => (users = d.users || [])).catch(() => {}));
      tasks.push(
        apiFetch('/api/auth/os-users')
          .then((d) => {
            osUsersSupported = Boolean(d.supported);
            osUsers = d.users || [];
          })
          .catch(() => {}),
      );
    }
    await Promise.all(tasks);
  }

  async function verifyChain() {
    err = '';
    try {
      chainStatus = await apiFetch('/api/auth/audit/verify');
    } catch (ex) {
      err = ex.message;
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
      msg = 'Password updated; active sessions revoked. Please sign in again.';
      setTimeout(onLogout, 1200);
    } catch (ex) {
      err = ex.message;
    } finally {
      busy = false;
    }
  }

  async function startTotp() {
    err = '';
    msg = '';
    recoveryCodes = [];
    try {
      totpSetup = await apiFetch('/api/auth/totp/setup', { method: 'POST' });
    } catch (ex) {
      err = ex.message;
    }
  }

  async function confirmTotp(e) {
    e.preventDefault();
    err = '';
    msg = '';
    try {
      const res = await apiFetch('/api/auth/totp/confirm', { method: 'POST', json: { code: totpCode } });
      recoveryCodes = res.recovery_codes || [];
      totpSetup = null;
      totpCode = '';
      msg = '2FA enabled. Save these single-use recovery codes somewhere safe!';
      onTotpChanged(true);
      loadAll();
    } catch (ex) {
      err = ex.message;
    }
  }

  async function disableTotp(e) {
    e.preventDefault();
    err = '';
    msg = '';
    try {
      await apiFetch('/api/auth/totp/disable', {
        method: 'POST',
        json: { current_password: disablePw, code: disableCode },
      });
      disablePw = '';
      disableCode = '';
      recoveryCodes = [];
      msg = '2FA disabled.';
      onTotpChanged(false);
      loadAll();
    } catch (ex) {
      err = ex.message;
    }
  }

  async function revokeSess(id) {
    err = '';
    try {
      await apiFetch(`/api/auth/sessions/${encodeURIComponent(id)}`, { method: 'DELETE' });
      loadAll();
    } catch (ex) {
      err = ex.message;
    }
  }

  async function confirmRevokeOthers() {
    const scope = pendingRevokeScope || 'mine';
    pendingRevokeScope = '';
    err = '';
    msg = '';
    try {
      const res = await apiFetch('/api/auth/sessions/revoke-others', {
        method: 'POST',
        json: { scope },
      });
      msg = `Revoked ${res.revoked ?? 0} other session(s).`;
      await loadAll();
    } catch (ex) {
      err = ex.message;
    }
  }

  async function createToken(e) {
    e.preventDefault();
    err = '';
    msg = '';
    mintedToken = '';
    try {
      const res = await apiFetch('/api/auth/tokens', {
        method: 'POST',
        json: { name: newTokName.trim(), role: newTokRole, expires_days: Number(newTokDays) || 0 },
      });
      mintedToken = res.token;
      newTokName = '';
      msg = 'API token minted — copy it now; it will not be shown again.';
      loadAll();
    } catch (ex) {
      err = ex.message;
    }
  }

  async function delToken(id) {
    err = '';
    try {
      await apiFetch(`/api/auth/tokens/${encodeURIComponent(id)}`, { method: 'DELETE' });
      loadAll();
    } catch (ex) {
      err = ex.message;
    }
  }

  async function addUser(e) {
    e.preventDefault();
    err = '';
    msg = '';
    try {
      await apiFetch('/api/auth/users', {
        method: 'POST',
        json: {
          username: newUser.username.trim(),
          password: newUser.password,
          role: newUser.role,
          os_user: newUser.os_user || '',
          os_file_rw: Boolean(newUser.os_user && newUser.os_file_rw),
        },
      });
      newUser = { username: '', password: '', role: 'operator', os_user: '', os_file_rw: false };
      msg = 'User created.';
      loadAll();
    } catch (ex) {
      err = ex.message;
    }
  }

  async function updateUserOsLink(u, os_user, os_file_rw) {
    roleBusyId = u.id;
    err = '';
    msg = '';
    try {
      await apiFetch(`/api/auth/users/${encodeURIComponent(u.id)}`, {
        method: 'PATCH',
        json: { os_user: os_user || '', os_file_rw: Boolean(os_user && os_file_rw) },
      });
      msg = os_user
        ? `Linked "${u.username}" to OS user "${os_user}" (${os_file_rw ? 'Read + Write' : 'Read-only'}). Existing sessions revoked.`
        : `Unlinked OS user from "${u.username}". Existing sessions revoked.`;
      await loadAll();
    } catch (ex) {
      err = ex.message;
      await loadAll();
    } finally {
      roleBusyId = '';
    }
  }

  let resetTarget = $state(null); // { id, username }
  let resetPassword = $state('');
  let resetBusy = $state(false);
  let roleBusyId = $state('');

  async function updateUserRole(u, role) {
    if (u.role === role) return;
    roleBusyId = u.id;
    err = '';
    msg = '';
    try {
      await apiFetch(`/api/auth/users/${encodeURIComponent(u.id)}`, {
        method: 'PATCH',
        json: { role },
      });
      msg = `Updated "${u.username}" role to ${role} (existing sessions & API tokens revoked).`;
      await loadAll();
    } catch (ex) {
      err = ex.message;
      await loadAll();
    } finally {
      roleBusyId = '';
    }
  }

  async function submitResetPassword(e) {
    e.preventDefault();
    if (!resetTarget) return;
    resetBusy = true;
    err = '';
    msg = '';
    try {
      await apiFetch(`/api/auth/users/${encodeURIComponent(resetTarget.id)}`, {
        method: 'PATCH',
        json: { password: resetPassword },
      });
      msg = `Password reset for "${resetTarget.username}" (existing sessions & API tokens revoked).`;
      resetTarget = null;
      resetPassword = '';
      await loadAll();
    } catch (ex) {
      err = ex.message;
    } finally {
      resetBusy = false;
    }
  }

  async function toggleDisableUser(u) {
    err = '';
    try {
      await apiFetch(`/api/auth/users/${encodeURIComponent(u.id)}`, {
        method: 'PATCH',
        json: { disabled: !u.disabled },
      });
      loadAll();
    } catch (ex) {
      err = ex.message;
    }
  }

  async function removeUser(u) {
    err = '';
    try {
      await apiFetch(`/api/auth/users/${encodeURIComponent(u.id)}`, { method: 'DELETE' });
      loadAll();
    } catch (ex) {
      err = ex.message;
    }
  }

  onMount(loadAll);
</script>

{#if err}<div class="alert err">{err}</div>{/if}
{#if msg}<div class="alert ok">{msg}</div>{/if}

<div class="grid grid-2" style="margin-bottom: 14px;">
  <div class="card">
    <div class="card-head">
      <span class="card-label">Current Session &amp; 2FA (TOTP)</span>
      <div style="display: flex; gap: 6px;">
        <span class="badge accent mono">{session.role || 'admin'}</span>
        <span class={`badge ${session.totp_enabled ? 'ok' : 'warn'}`}>
          {session.totp_enabled ? '2FA ON' : '2FA OFF'}
        </span>
      </div>
    </div>
    <div class="mono" style="font-size: 13px; margin-bottom: 4px;">User: <strong>{session.username}</strong></div>
    <div class="mono" style="font-size: 11.5px; color: var(--text-muted); margin-bottom: 12px;">
      Signed in: {fmtDateTime(session.created_at_ms)}
    </div>

    {#if !session.totp_enabled && !totpSetup}
      <div style="display: flex; gap: 8px; flex-wrap: wrap;">
        <button class="btn primary sm" onclick={startTotp}>Enable TOTP 2FA</button>
        <button class="btn danger sm" onclick={onLogout}>Sign out</button>
      </div>
    {:else if totpSetup}
      <div style="background: var(--surface-elev); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 10px; margin-bottom: 10px;">
        <div style="font-size: 12px; color: var(--text-muted); margin-bottom: 4px;">Add to your authenticator app (Base32):</div>
        <div class="mono" style="font-size: 12.5px; word-break: break-all; margin-bottom: 6px;"><strong>{totpSetup.secret_base32}</strong></div>
        <div class="mono" style="font-size: 10.5px; color: var(--text-dim); word-break: break-all;">{totpSetup.otpauth_uri}</div>
      </div>
      <form onsubmit={confirmTotp} style="display: flex; gap: 6px;">
        <input class="input mono" bind:value={totpCode} placeholder="6-digit code" inputmode="numeric" required />
        <button class="btn primary sm" type="submit">Confirm</button>
        <button class="btn sm" type="button" onclick={() => (totpSetup = null)}>Cancel</button>
      </form>
    {:else}
      <form onsubmit={disableTotp} style="display: flex; gap: 6px; flex-wrap: wrap;">
        <input class="input" style="max-width: 150px;" type="password" bind:value={disablePw} placeholder="Password" required />
        <input class="input mono" style="max-width: 120px;" bind:value={disableCode} placeholder="6-digit code" required />
        <button class="btn danger sm" type="submit">Disable 2FA</button>
      </form>
    {/if}

    {#if recoveryCodes.length}
      <div style="margin-top: 10px; background: var(--surface-elev); border: 1px solid var(--warn); border-radius: var(--radius-sm); padding: 10px;">
        <div style="font-size: 11.5px; color: var(--warn); font-weight: 600; margin-bottom: 6px;">Single-use recovery codes (shown once):</div>
        <div class="mono" style="display: grid; grid-template-columns: repeat(2, 1fr); gap: 4px; font-size: 12px;">
          {#each recoveryCodes as rc}<span>{rc}</span>{/each}
        </div>
      </div>
    {/if}
  </div>

  <form class="card" onsubmit={changePassword}>
    <div class="card-head">
      <span class="card-label">Change Password</span>
      <span class="badge ok">Argon2id</span>
    </div>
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

<div class="grid grid-2" style="margin-bottom: 14px;">
  <div class="card">
    <div class="card-head">
      <span class="card-label">Active Sessions ({sessions.length})</span>
      <div style="display:flex;gap:5px;flex-wrap:wrap;">
        {#if sessions.some((s) => !s.is_current && s.username === session.username)}
          <button class="btn danger sm" onclick={() => (pendingRevokeScope = 'mine')}>Sign out others</button>
        {/if}
        {#if session.role === 'admin' && sessions.some((s) => !s.is_current && s.username !== session.username)}
          <button class="btn danger sm" onclick={() => (pendingRevokeScope = 'all')}>Revoke all others</button>
        {/if}
        <button class="btn sm" onclick={loadAll}>Refresh</button>
      </div>
    </div>
    {#if pendingRevokeScope}
      <div class="alert" style="display:flex;align-items:center;gap:8px;flex-wrap:wrap;border-color:var(--warn);background:var(--warn-soft);margin-bottom:8px;">
        <span style="flex:1;font-size:12px;">
          {pendingRevokeScope === 'all'
            ? 'Sign out ALL other active sessions across every user? (Your current session stays active.)'
            : 'Sign out all other active sessions for your account? (Your current session stays active.)'}
        </span>
        <button class="btn danger sm" onclick={confirmRevokeOthers}>Confirm</button>
        <button class="btn sm" onclick={() => (pendingRevokeScope = '')}>Cancel</button>
      </div>
    {/if}
    <div class="table-wrap">
      <table>
        <thead><tr><th>User / Device</th><th>IP</th><th>Last Seen</th><th>Action</th></tr></thead>
        <tbody>
          {#if !sessions.length}
            <tr><td colspan="4" class="empty">No active sessions.</td></tr>
          {:else}
            {#each sessions as s (s.id)}
              <tr>
                <td>
                  <div class="mono">{s.username} <span class="badge">{s.role}</span></div>
                  {#if s.ua}
                    <div style="font-size:10.5px;color:var(--text-dim);margin-top:2px;" title={s.ua}>{s.ua}</div>
                  {/if}
                </td>
                <td class="mono" style="font-size: 11.5px; color: var(--text-muted);">{s.ip}</td>
                <td class="mono" style="font-size: 11px; color: var(--text-muted);" title={s.created_at_ms ? `Created: ${fmtDateTime(s.created_at_ms)}` : ''}>{fmtDateTime(s.last_seen_ms)}</td>
                <td>
                  {#if s.is_current}
                    <span class="badge ok">current</span>
                  {:else}
                    <button class="btn danger sm" onclick={() => revokeSess(s.id)}>Revoke</button>
                  {/if}
                </td>
              </tr>
            {/each}
          {/if}
        </tbody>
      </table>
    </div>
  </div>

  <div class="card">
    <div class="card-head">
      <span class="card-label">API Tokens ({tokens.length})</span>
      <span class="badge mono">Bearer fh_…</span>
    </div>
    {#if session.role !== 'viewer'}
      <form onsubmit={createToken} style="display: flex; gap: 6px; flex-wrap: wrap; margin-bottom: 10px;">
        <input class="input" style="flex: 1; min-width: 120px;" bind:value={newTokName} placeholder="Token name" required />
        <select class="select" style="width: 105px;" bind:value={newTokRole}>
          <option value="viewer">viewer</option>
          <option value="operator">operator</option>
          {#if session.role === 'admin'}<option value="admin">admin</option>{/if}
        </select>
        <input class="input mono" style="width: 72px;" type="number" min="0" max="3650" bind:value={newTokDays} title="Days until expiry (0=never)" />
        <button class="btn primary sm" type="submit">Mint</button>
      </form>
    {/if}
    {#if mintedToken}
      <div class="alert ok mono" style="word-break: break-all; font-size: 11.5px;">{mintedToken}</div>
    {/if}
    <div class="table-wrap">
      <table>
        <thead><tr><th>Name</th><th>Prefix</th><th>Role</th><th>Del</th></tr></thead>
        <tbody>
          {#if !tokens.length}
            <tr><td colspan="4" class="empty">No API tokens created.</td></tr>
          {:else}
            {#each tokens as t (t.id)}
              <tr>
                <td>{t.name}</td>
                <td class="mono" style="font-size: 11.5px;">{t.prefix}…</td>
                <td><span class="badge">{t.role}</span></td>
                <td><button class="btn danger sm" onclick={() => delToken(t.id)}>Del</button></td>
              </tr>
            {/each}
          {/if}
        </tbody>
      </table>
    </div>
  </div>
</div>

{#if session.role === 'admin'}
  <div class="card" style="margin-bottom: 14px;">
    <div class="card-head">
      <span class="card-label">Users &amp; RBAC ({users.length})</span>
      <span class="badge accent">admin / operator / viewer</span>
    </div>
    <form onsubmit={addUser} autocomplete="off" style="display: flex; gap: 6px; flex-wrap: wrap; margin-bottom: 10px;">
      <input class="input" style="max-width: 160px;" name="fh-new-user" autocomplete="off" bind:value={newUser.username} placeholder="Username" required />
      <input class="input" style="max-width: 180px;" name="fh-new-pass" type="password" autocomplete="new-password" minlength="8" bind:value={newUser.password} placeholder="Password (8+ chars)" required />
      <select class="select" style="max-width: 120px;" bind:value={newUser.role}>
        <option value="viewer">viewer</option>
        <option value="operator">operator</option>
        <option value="admin">admin</option>
      </select>
      {#if osUsersSupported}
        <select class="select mono" style="max-width: 150px;" bind:value={newUser.os_user} title="Link to a non-root local Linux user (uid >= 1000; root is blocked)">
          <option value="">No OS user</option>
          {#each osUsers as ou (ou.username)}
            <option value={ou.username}>{ou.username} ({ou.uid})</option>
          {/each}
        </select>
        <select class="select" style="max-width: 130px;" bind:value={newUser.os_file_rw} disabled={!newUser.os_user}>
          <option value={false}>Read-only</option>
          <option value={true}>Read + Write</option>
        </select>
      {/if}
      <button class="btn primary sm" type="submit">Add User</button>
    </form>
    {#if osUsersSupported}
      <div style="font-size:11.5px;color:var(--text-muted);margin-bottom:8px;">
        Optional OS user link lets <strong>Files</strong> browse/download/edit that regular user's home directory via <code class="mono">ferrohelm-helper</code> dropped to their UID/GID. <code class="mono">root</code> and system accounts (<code class="mono">uid &lt; 1000</code>) are always blocked.
      </div>
    {/if}
    {#if resetTarget}
      <form onsubmit={submitResetPassword} autocomplete="off" class="alert" style="display:flex;align-items:center;gap:8px;flex-wrap:wrap;border-color:var(--accent);background:var(--accent-soft);margin-bottom:10px;">
        <span style="font-size:12.5px;">Reset password for <strong class="mono">{resetTarget.username}</strong>:</span>
        <input class="input" style="max-width:210px;" type="password" autocomplete="new-password" minlength="8" bind:value={resetPassword} placeholder="New password (8+ chars)" required />
        <button class="btn primary sm" type="submit" disabled={resetBusy}>{resetBusy ? 'Saving…' : 'Set Password'}</button>
        <button class="btn sm" type="button" onclick={() => { resetTarget = null; resetPassword = ''; }}>Cancel</button>
      </form>
    {/if}
    <div class="table-wrap">
      <table>
        <thead><tr><th>User</th><th>Role</th>{#if osUsersSupported}<th>OS User</th><th>File Access</th>{/if}<th>2FA</th><th>Status</th><th>Actions</th></tr></thead>
        <tbody>
          {#each users as u (u.id)}
            <tr>
              <td class="mono">{u.username}</td>
              <td>
                <select
                  class="select mono"
                  style="padding: 3px 6px; font-size: 11.5px; width: 108px;"
                  aria-label={`Role for ${u.username}`}
                  value={u.role}
                  disabled={roleBusyId === u.id}
                  onchange={(e) => updateUserRole(u, e.currentTarget.value)}
                >
                  <option value="viewer">viewer</option>
                  <option value="operator">operator</option>
                  <option value="admin">admin</option>
                </select>
              </td>
              {#if osUsersSupported}
                <td>
                  <select
                    class="select mono"
                    style="padding: 3px 6px; font-size: 11.5px; width: 132px;"
                    aria-label={`OS user for ${u.username}`}
                    value={u.os_user || ''}
                    disabled={roleBusyId === u.id}
                    title="Non-root local user (uid >= 1000). root is blocked."
                    onchange={(e) => updateUserOsLink(u, e.currentTarget.value, Boolean(u.os_file_rw))}
                  >
                    <option value="">None</option>
                    {#each osUsers as ou (ou.username)}
                      <option value={ou.username}>{ou.username}</option>
                    {/each}
                  </select>
                </td>
                <td>
                  <select
                    class="select"
                    style="padding: 3px 6px; font-size: 11.5px; width: 120px;"
                    aria-label={`File access for ${u.username}`}
                    value={u.os_file_rw ? 'rw' : 'ro'}
                    disabled={roleBusyId === u.id || !u.os_user || u.role === 'viewer'}
                    title={!u.os_user ? 'Link an OS user first' : u.role === 'viewer' ? 'Viewer role is always read-only' : 'Controls read-only vs read+write access for linked OS user files'}
                    onchange={(e) => updateUserOsLink(u, u.os_user || '', e.currentTarget.value === 'rw')}
                  >
                    <option value="ro">Read-only</option>
                    <option value="rw">Read + Write</option>
                  </select>
                </td>
              {/if}
              <td><span class={`badge ${u.totp_enabled ? 'ok' : ''}`}>{u.totp_enabled ? 'on' : 'off'}</span></td>
              <td><span class={`badge ${u.disabled ? 'err' : 'ok'}`}>{u.disabled ? 'disabled' : 'active'}</span></td>
              <td style="display: flex; gap: 5px; flex-wrap: wrap;">
                <button class="btn sm" onclick={() => { resetTarget = { id: u.id, username: u.username }; resetPassword = ''; }}>Reset PW</button>
                <button class="btn sm" onclick={() => toggleDisableUser(u)}>{u.disabled ? 'Enable' : 'Disable'}</button>
                <button class="btn danger sm" onclick={() => removeUser(u)}>Delete</button>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  </div>
{/if}

<div class="card">
  <div class="card-head">
    <span class="card-label">Tamper-Evident Security Audit Log (SHA-256 Chain)</span>
    <div style="display: flex; gap: 6px; flex-wrap: wrap; align-items: center;">
      <input class="input mono" style="max-width: 160px; padding: 4px 8px; font-size: 12px;" bind:value={auditFilter} placeholder="Filter…" aria-label="Filter audit events" />
      <button class="btn sm" onclick={verifyChain}>Verify Chain</button>
      <a class="btn sm" href="/api/auth/audit/export?format=json" download="ferrohelm-audit.json">JSON</a>
      <a class="btn sm" href="/api/auth/audit/export?format=csv" download="ferrohelm-audit.csv">CSV</a>
      <button class="btn sm" onclick={loadAll}>Refresh</button>
    </div>
  </div>
  {#if chainStatus}
    <div class={`alert ${chainStatus.ok ? 'ok' : 'err'}`}>
      {chainStatus.ok
        ? `Audit hash chain verified intact (${chainStatus.verified_count} events).`
        : `Audit chain error: ${chainStatus.error}`}
    </div>
  {/if}
  <div class="table-wrap" style="max-height: 360px; overflow-y: auto;">
    <table>
      <thead>
        <tr>
          <th style="width: 165px;">Time</th>
          <th style="width: 120px;">Actor</th>
          <th style="width: 160px;">Event</th>
          <th>Detail</th>
          <th style="width: 110px;">Hash</th>
        </tr>
      </thead>
      <tbody>
        {#if !filteredAudit.length}
          <tr><td colspan="5" class="empty">No matching events.</td></tr>
        {:else}
          {#each filteredAudit as ev}
            <tr>
              <td class="mono" style="font-size: 11.5px; color: var(--text-muted);">{fmtDateTime(ev.timestamp_unix_ms)}</td>
              <td class="mono">{ev.actor}</td>
              <td><span class="badge accent">{ev.action}</span></td>
              <td class="mono" style="font-size: 12px; color: var(--text-muted);">{ev.detail}</td>
              <td class="mono" style="font-size: 10.5px; color: var(--text-dim);" title={ev.hash}>{(ev.hash || '').slice(0, 10)}</td>
            </tr>
          {/each}
        {/if}
      </tbody>
    </table>
  </div>
</div>
