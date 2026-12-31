export function mount(container, ctx) {
  let disposed = false;
  let busy = false;
  let notice = '';
  let err = '';
  let lastData = null;

  let sambaForm = null; // { old_name, name, path, comment, read_only, guest_ok, browseable, valid_users, create_mask, directory_mask }
  let nfsForm = null; // { old_path, old_client, path, client, rw, sync, no_subtree_check, root_squash, extra_opts }
  let confirmDelete = null; // { kind: 'samba', name } | { kind: 'nfs', path, client }

  let rawOpen = false;
  let rawTarget = 'samba';
  let rawEditor = null; // { target, path, content, loading }

  const isAdmin = (ctx.role || 'viewer') === 'admin';

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');

  const isYes = (v) => /^(yes|true|1|on)$/i.test(String(v ?? '').trim());

  function writeAttr(helperNeeded = true) {
    if (!isAdmin) return 'disabled title="Admin role required"';
    if (helperNeeded && !lastData?.helper_available) {
      return 'disabled title="Requires ferrohelm-helper"';
    }
    if (busy) return 'disabled';
    return '';
  }

  function parseNfsOptions(optsRaw) {
    const tokens = String(optsRaw ?? '')
      .split(',')
      .map((t) => t.trim())
      .filter(Boolean);
    let rw = false;
    let sync = true;
    let no_subtree_check = true;
    let root_squash = true;
    const extras = [];
    for (const tok of tokens) {
      if (tok === 'rw') rw = true;
      else if (tok === 'ro') rw = false;
      else if (tok === 'sync') sync = true;
      else if (tok === 'async') sync = false;
      else if (tok === 'no_subtree_check') no_subtree_check = true;
      else if (tok === 'subtree_check') no_subtree_check = false;
      else if (tok === 'root_squash') root_squash = true;
      else if (tok === 'no_root_squash') root_squash = false;
      else extras.push(tok);
    }
    return { rw, sync, no_subtree_check, root_squash, extra_opts: extras.join(',') };
  }

  function openRawTab(target, forceReload = false) {
    rawTarget = target;
    if (!rawOpen) return;
    if (!forceReload && rawEditor && rawEditor.target === target && !rawEditor.loading) {
      render();
      return;
    }
    loadRawConfig(target);
  }

  async function loadRawConfig(target) {
    rawEditor = { target, path: target === 'samba' ? '/etc/samba/smb.conf' : '/etc/exports', content: '', loading: true };
    render();
    try {
      const res = await ctx.apiFetch(`/api/m/shares/config?target=${encodeURIComponent(target)}`);
      if (disposed) return;
      rawEditor = { target: res.target, path: res.path, content: res.content || '', loading: false };
    } catch (ex) {
      if (disposed) return;
      rawEditor = { target, path: target === 'samba' ? '/etc/samba/smb.conf' : '/etc/exports', content: '', loading: false };
      err = ex.message;
    }
    render();
  }

  function renderSambaForm() {
    if (!sambaForm) return '';
    const f = sambaForm;
    const editing = Boolean(f.old_name);
    const dis = writeAttr();
    const inputStyle = 'width:100%;box-sizing:border-box;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:6px;padding:6px 8px;font-size:12px;';
    const labelStyle = 'display:block;font-size:11px;color:var(--text-muted);margin-bottom:4px;';
    return `
      <div class="card" style="padding:12px;margin-top:10px;border:1px solid var(--border);background:var(--bg);">
        <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:10px;">
          <strong style="font-size:12.5px;">${editing ? `Edit Share: ${esc(f.old_name)}` : 'Add Samba Share'}</strong>
          <button class="btn sm" data-smb-cancel ${busy ? 'disabled' : ''}>Cancel</button>
        </div>
        <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(170px,1fr));gap:10px;margin-bottom:10px;">
          <div>
            <label style="${labelStyle}">Share Name</label>
            <input type="text" class="mono" data-smb-field="name" value="${esc(f.name)}" placeholder="media" maxlength="64" style="${inputStyle}" ${isAdmin && !busy ? '' : 'disabled'}>
          </div>
          <div>
            <label style="${labelStyle}">Directory Path</label>
            <input type="text" class="mono" data-smb-field="path" value="${esc(f.path)}" placeholder="/srv/media" style="${inputStyle}" ${isAdmin && !busy ? '' : 'disabled'}>
          </div>
          <div>
            <label style="${labelStyle}">Comment (optional)</label>
            <input type="text" data-smb-field="comment" value="${esc(f.comment)}" placeholder="Media library" maxlength="256" style="${inputStyle}" ${isAdmin && !busy ? '' : 'disabled'}>
          </div>
          <div>
            <label style="${labelStyle}">Valid Users (optional)</label>
            <input type="text" class="mono" data-smb-field="valid_users" value="${esc(f.valid_users)}" placeholder="alice bob @staff" style="${inputStyle}" ${isAdmin && !busy ? '' : 'disabled'}>
          </div>
          <div>
            <label style="${labelStyle}">Create Mask (optional)</label>
            <input type="text" class="mono" data-smb-field="create_mask" value="${esc(f.create_mask)}" placeholder="0664" maxlength="4" style="${inputStyle}" ${isAdmin && !busy ? '' : 'disabled'}>
          </div>
          <div>
            <label style="${labelStyle}">Directory Mask (optional)</label>
            <input type="text" class="mono" data-smb-field="directory_mask" value="${esc(f.directory_mask)}" placeholder="0775" maxlength="4" style="${inputStyle}" ${isAdmin && !busy ? '' : 'disabled'}>
          </div>
        </div>
        <div style="display:flex;gap:14px;flex-wrap:wrap;align-items:center;margin-bottom:12px;font-size:12px;">
          <label style="display:flex;gap:6px;align-items:center;cursor:pointer;">
            <input type="checkbox" data-smb-check="read_only" ${f.read_only ? 'checked' : ''} ${isAdmin && !busy ? '' : 'disabled'}> Read-only
          </label>
          <label style="display:flex;gap:6px;align-items:center;cursor:pointer;">
            <input type="checkbox" data-smb-check="guest_ok" ${f.guest_ok ? 'checked' : ''} ${isAdmin && !busy ? '' : 'disabled'}> Allow Guest
          </label>
          <label style="display:flex;gap:6px;align-items:center;cursor:pointer;">
            <input type="checkbox" data-smb-check="browseable" ${f.browseable ? 'checked' : ''} ${isAdmin && !busy ? '' : 'disabled'}> Browseable
          </label>
        </div>
        <div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap;">
          <button class="btn primary sm" data-smb-save ${dis}>${busy ? 'Saving…' : 'Save &amp; Validate (testparm)'}</button>
          <button class="btn sm" data-smb-cancel ${busy ? 'disabled' : ''}>Cancel</button>
          <span style="font-size:11px;color:var(--text-muted);">Validates with testparm and auto-rolls back on error.</span>
        </div>
      </div>
    `;
  }

  function renderNfsForm() {
    if (!nfsForm) return '';
    const f = nfsForm;
    const editing = Boolean(f.old_path && f.old_client);
    const dis = writeAttr();
    const inputStyle = 'width:100%;box-sizing:border-box;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:6px;padding:6px 8px;font-size:12px;';
    const labelStyle = 'display:block;font-size:11px;color:var(--text-muted);margin-bottom:4px;';
    return `
      <div class="card" style="padding:12px;margin-top:10px;border:1px solid var(--border);background:var(--bg);">
        <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:10px;">
          <strong style="font-size:12.5px;">${editing ? `Edit Export: ${esc(f.old_path)} (${esc(f.old_client)})` : 'Add NFS Export'}</strong>
          <button class="btn sm" data-nfs-cancel ${busy ? 'disabled' : ''}>Cancel</button>
        </div>
        <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(180px,1fr));gap:10px;margin-bottom:10px;">
          <div>
            <label style="${labelStyle}">Export Path</label>
            <input type="text" class="mono" data-nfs-field="path" value="${esc(f.path)}" placeholder="/srv/share" style="${inputStyle}" ${isAdmin && !busy ? '' : 'disabled'}>
          </div>
          <div>
            <label style="${labelStyle}">Client / CIDR</label>
            <input type="text" class="mono" data-nfs-field="client" value="${esc(f.client)}" placeholder="192.168.1.0/24 or *" style="${inputStyle}" ${isAdmin && !busy ? '' : 'disabled'}>
          </div>
          <div>
            <label style="${labelStyle}">Extra Safe Flags (optional)</label>
            <input type="text" class="mono" data-nfs-field="extra_opts" value="${esc(f.extra_opts)}" placeholder="all_squash,anonuid=1000" style="${inputStyle}" ${isAdmin && !busy ? '' : 'disabled'}>
          </div>
        </div>
        <div style="display:flex;gap:14px;flex-wrap:wrap;align-items:center;margin-bottom:12px;font-size:12px;">
          <label style="display:flex;gap:6px;align-items:center;cursor:pointer;">
            <input type="checkbox" data-nfs-check="rw" ${f.rw ? 'checked' : ''} ${isAdmin && !busy ? '' : 'disabled'}> Read/Write
          </label>
          <label style="display:flex;gap:6px;align-items:center;cursor:pointer;">
            <input type="checkbox" data-nfs-check="sync" ${f.sync ? 'checked' : ''} ${isAdmin && !busy ? '' : 'disabled'}> sync
          </label>
          <label style="display:flex;gap:6px;align-items:center;cursor:pointer;">
            <input type="checkbox" data-nfs-check="no_subtree_check" ${f.no_subtree_check ? 'checked' : ''} ${isAdmin && !busy ? '' : 'disabled'}> no_subtree_check
          </label>
          <label style="display:flex;gap:6px;align-items:center;cursor:pointer;">
            <input type="checkbox" data-nfs-check="root_squash" ${f.root_squash ? 'checked' : ''} ${isAdmin && !busy ? '' : 'disabled'}> root_squash
          </label>
        </div>
        <div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap;">
          <button class="btn primary sm" data-nfs-save ${dis}>${busy ? 'Saving…' : 'Save Export'}</button>
          <button class="btn sm" data-nfs-cancel ${busy ? 'disabled' : ''}>Cancel</button>
          <span style="font-size:11px;color:var(--text-muted);">Tokens validated against safe /etc/exports allowlist.</span>
        </div>
      </div>
    `;
  }

  function renderRawSection() {
    const dis = writeAttr();
    return `
      <div class="card" style="padding:12px;margin-top:14px;">
        <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap;">
          <button class="btn sm" data-raw-toggle>${rawOpen ? 'Hide' : 'Show'} Raw Config (Advanced)</button>
          ${rawOpen ? `
            <div style="display:flex;gap:6px;align-items:center;">
              <button class="btn sm ${rawTarget === 'samba' ? 'primary' : ''}" data-raw-tab="samba" ${busy ? 'disabled' : ''}>smb.conf</button>
              <button class="btn sm ${rawTarget === 'nfs' ? 'primary' : ''}" data-raw-tab="nfs" ${busy ? 'disabled' : ''}>/etc/exports</button>
            </div>
          ` : ''}
        </div>
        ${rawOpen ? `
          <div style="margin-top:10px;">
            <div class="toolbar" style="margin-bottom:8px;">
              <span class="mono" style="font-size:12px;"><strong>${esc(rawTarget)}</strong> · ${esc(rawEditor?.path || (rawTarget === 'samba' ? '/etc/samba/smb.conf' : '/etc/exports'))}</span>
              <span style="margin-left:auto;display:flex;gap:6px;">
                <button class="btn sm" data-raw-reload ${busy ? 'disabled' : ''}>Reload File</button>
                <button class="btn primary sm" data-raw-save ${dis}>${busy ? 'Saving…' : `Save${rawTarget === 'samba' ? ' w/ testparm Rollback' : ''}`}</button>
              </span>
            </div>
            ${rawEditor?.loading
              ? '<div class="empty mono">Loading config…</div>'
              : '<textarea data-raw-text class="mono" spellcheck="false" style="width:100%;box-sizing:border-box;min-height:240px;resize:vertical;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:6px;padding:10px;font-size:12px;line-height:1.45;"></textarea>'
            }
          </div>
        ` : ''}
      </div>
    `;
  }

  function render() {
    if (disposed || !lastData) return;
    const data = lastData;
    const isWin = data.source === 'windows-smb';
    const smbShares = data.samba?.shares || [];
    const nfsExports = data.nfs?.exports || [];
    const wAttr = writeAttr();

    container.innerHTML = `
      <div class="toolbar">
        <button class="btn sm" data-refresh ${busy ? 'disabled' : ''}>Refresh</button>
        <span style="margin-left:auto;display:flex;gap:6px;align-items:center;flex-wrap:wrap;">
          ${isAdmin ? '' : '<span class="badge">viewer read-only</span>'}
          ${isWin ? '' : (data.helper_available ? '<span class="badge ok">helper connected</span>' : '<span class="badge">helper read-only</span>')}
          <span class="badge ok mono">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}
      ${isWin ? `
        <div class="table-wrap"><table>
          <thead><tr><th>Name</th><th>Path</th><th>Description</th><th>Users</th></tr></thead>
          <tbody>
            ${(data.smb_shares || []).length ? data.smb_shares.map((s) => `<tr>
              <td class="mono">${esc(s.Name)}</td>
              <td class="mono" style="font-size:12px;">${esc(s.Path)}</td>
              <td style="font-size:12px;color:var(--text-muted);">${esc(s.Description)}</td>
              <td class="mono">${esc(s.CurrentUsers)}</td>
            </tr>`).join('') : '<tr><td colspan="4" class="empty">No SMB shares found.</td></tr>'}
          </tbody>
        </table></div>
      ` : `
        <div style="display:flex;flex-direction:column;gap:14px;">
          <div class="card" style="padding:12px;">
            <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap;margin-bottom:6px;">
              <div>
                <strong>Samba Shares (SMB/CIFS)</strong>
                <div class="mono" style="font-size:11px;color:var(--text-muted);">
                  ${esc(data.samba?.config_path)} ${data.samba?.config_exists ? '· present' : '· missing'}
                </div>
              </div>
              <div style="display:flex;gap:6px;align-items:center;flex-wrap:wrap;">
                <span class="badge ${data.samba?.active_state === 'active' ? 'ok' : ''}">${esc(data.samba?.installed ? data.samba.active_state : 'not installed')}</span>
                <button class="btn primary sm" data-smb-add ${wAttr}>+ Add Share</button>
                ${data.samba?.installed ? `<button class="btn sm" data-reload="samba" ${wAttr}>Reload</button>` : ''}
              </div>
            </div>
            <div class="table-wrap"><table>
              <thead><tr><th>Share</th><th>Path</th><th>Flags</th><th>Users / Masks</th><th style="width:155px;text-align:right;">Actions</th></tr></thead>
              <tbody>
                ${smbShares.length ? smbShares.map((s, i) => {
                  const confirming = confirmDelete?.kind === 'samba' && confirmDelete.name === s.name;
                  const meta = [
                    s.valid_users ? `users: ${s.valid_users}` : '',
                    s.create_mask ? `create: ${s.create_mask}` : '',
                    s.directory_mask ? `dir: ${s.directory_mask}` : '',
                  ].filter(Boolean).join(' · ');
                  return `<tr>
                    <td class="mono"><strong>${esc(s.name)}</strong></td>
                    <td class="mono" style="font-size:11.5px;">${esc(s.path)}${s.comment ? `<div style="font-family:inherit;color:var(--text-muted);font-size:11px;">${esc(s.comment)}</div>` : ''}</td>
                    <td style="font-size:11px;white-space:nowrap;">
                      <span class="badge ${isYes(s.read_only) ? '' : 'ok'}">${isYes(s.read_only) ? 'RO' : 'RW'}</span>
                      ${isYes(s.guest_ok) ? '<span class="badge">guest</span>' : ''}
                      ${s.browseable ? `<span class="badge">${isYes(s.browseable) ? 'browse' : 'hidden'}</span>` : ''}
                    </td>
                    <td class="mono" style="font-size:11px;color:var(--text-muted);">${meta ? esc(meta) : '—'}</td>
                    <td style="text-align:right;white-space:nowrap;">
                      ${confirming ? `
                        <button class="btn primary sm" data-smb-del-confirm="${i}" ${wAttr}>Confirm</button>
                        <button class="btn sm" data-del-cancel ${busy ? 'disabled' : ''}>Cancel</button>
                      ` : `
                        <button class="btn sm" data-smb-edit="${i}" ${wAttr}>Edit</button>
                        <button class="btn sm" data-smb-del="${i}" ${wAttr}>Delete</button>
                      `}
                    </td>
                  </tr>`;
                }).join('') : '<tr><td colspan="5" class="empty">No Samba shares configured.</td></tr>'}
              </tbody>
            </table></div>
            ${renderSambaForm()}
          </div>

          <div class="card" style="padding:12px;">
            <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap;margin-bottom:6px;">
              <div>
                <strong>NFS Exports</strong>
                <div class="mono" style="font-size:11px;color:var(--text-muted);">
                  ${esc(data.nfs?.config_path)} ${data.nfs?.config_exists ? '· present' : '· missing'}
                </div>
              </div>
              <div style="display:flex;gap:6px;align-items:center;flex-wrap:wrap;">
                <span class="badge ${data.nfs?.active_state === 'active' ? 'ok' : ''}">${esc(data.nfs?.installed ? data.nfs.active_state : 'not installed')}</span>
                <button class="btn primary sm" data-nfs-add ${wAttr}>+ Add Export</button>
                ${data.nfs?.installed ? `<button class="btn sm" data-reload="nfs" ${wAttr}>Reload</button>` : ''}
              </div>
            </div>
            <div class="table-wrap"><table>
              <thead><tr><th>Export Path</th><th>Client / CIDR</th><th>Options</th><th style="width:155px;text-align:right;">Actions</th></tr></thead>
              <tbody>
                ${nfsExports.length ? nfsExports.map((x, i) => {
                  const confirming = confirmDelete?.kind === 'nfs' && confirmDelete.path === x.path && confirmDelete.client === x.client;
                  return `<tr>
                    <td class="mono"><strong>${esc(x.path)}</strong></td>
                    <td class="mono" style="font-size:11.5px;">${esc(x.client || '—')}</td>
                    <td class="mono" style="font-size:11px;color:var(--text-muted);">${esc(x.options || '—')}</td>
                    <td style="text-align:right;white-space:nowrap;">
                      ${confirming ? `
                        <button class="btn primary sm" data-nfs-del-confirm="${i}" ${wAttr}>Confirm</button>
                        <button class="btn sm" data-del-cancel ${busy ? 'disabled' : ''}>Cancel</button>
                      ` : `
                        <button class="btn sm" data-nfs-edit="${i}" ${wAttr}>Edit</button>
                        <button class="btn sm" data-nfs-del="${i}" ${wAttr}>Delete</button>
                      `}
                    </td>
                  </tr>`;
                }).join('') : '<tr><td colspan="4" class="empty">No NFS exports configured.</td></tr>'}
              </tbody>
            </table></div>
            ${renderNfsForm()}
          </div>
        </div>
        ${renderRawSection()}
      `}
    `;

    // Bind input state without re-rendering so focus stays intact
    container.querySelectorAll('[data-smb-field]').forEach((el) => {
      el.addEventListener('input', () => {
        if (sambaForm) sambaForm[el.dataset.smbField] = el.value;
      });
    });
    container.querySelectorAll('[data-smb-check]').forEach((el) => {
      el.addEventListener('change', () => {
        if (sambaForm) sambaForm[el.dataset.smbCheck] = el.checked;
      });
    });
    container.querySelectorAll('[data-nfs-field]').forEach((el) => {
      el.addEventListener('input', () => {
        if (nfsForm) nfsForm[el.dataset.nfsField] = el.value;
      });
    });
    container.querySelectorAll('[data-nfs-check]').forEach((el) => {
      el.addEventListener('change', () => {
        if (nfsForm) nfsForm[el.dataset.nfsCheck] = el.checked;
      });
    });

    const ta = container.querySelector('[data-raw-text]');
    if (ta && rawEditor) {
      ta.value = rawEditor.content;
      ta.readOnly = !isAdmin || busy;
      ta.addEventListener('input', () => {
        if (rawEditor) rawEditor.content = ta.value;
      });
    }

    container.querySelector('[data-refresh]')?.addEventListener('click', () => {
      if (busy) return;
      err = '';
      notice = '';
      load();
    });

    // Samba CRUD bindings
    container.querySelector('[data-smb-add]')?.addEventListener('click', () => {
      if (!isAdmin || !lastData?.helper_available || busy) return;
      err = '';
      notice = '';
      confirmDelete = null;
      sambaForm = {
        old_name: '',
        name: '',
        path: '',
        comment: '',
        read_only: true,
        guest_ok: false,
        browseable: true,
        valid_users: '',
        create_mask: '',
        directory_mask: '',
      };
      render();
    });
    container.querySelectorAll('[data-smb-edit]').forEach((b) => {
      b.addEventListener('click', () => {
        if (!isAdmin || !lastData?.helper_available || busy) return;
        const s = smbShares[Number(b.dataset.smbEdit)];
        if (!s) return;
        err = '';
        notice = '';
        confirmDelete = null;
        sambaForm = {
          old_name: s.name || '',
          name: s.name || '',
          path: s.path || '',
          comment: s.comment || '',
          read_only: s.read_only ? isYes(s.read_only) : false,
          guest_ok: isYes(s.guest_ok),
          browseable: s.browseable ? isYes(s.browseable) : true,
          valid_users: s.valid_users || '',
          create_mask: s.create_mask || '',
          directory_mask: s.directory_mask || '',
        };
        render();
      });
    });
    container.querySelectorAll('[data-smb-cancel]').forEach((b) => {
      b.addEventListener('click', () => {
        if (busy) return;
        sambaForm = null;
        render();
      });
    });
    container.querySelector('[data-smb-save]')?.addEventListener('click', async () => {
      if (!sambaForm || !isAdmin || !lastData?.helper_available || busy) return;
      err = '';
      notice = '';
      busy = true;
      const payload = { ...sambaForm };
      if (!payload.old_name) delete payload.old_name;
      render();
      try {
        const res = await ctx.apiFetch('/api/m/shares/samba/share', { method: 'POST', json: payload });
        if (disposed) return;
        sambaForm = null;
        notice = `Saved Samba share "${res.name}" and validated with testparm${res.backup ? ` (backup: ${res.backup})` : ''}. Click Reload to apply.`;
        if (res.overview) {
          lastData = res.overview;
          ctx.onRefreshModules?.();
        } else {
          busy = false;
          await load();
          return;
        }
        if (rawOpen && rawTarget === 'samba') {
          busy = false;
          await loadRawConfig('samba');
          return;
        }
      } catch (ex) {
        if (!disposed) err = ex.message;
      } finally {
        busy = false;
        if (!disposed) render();
      }
    });
    container.querySelectorAll('[data-smb-del]').forEach((b) => {
      b.addEventListener('click', () => {
        if (!isAdmin || !lastData?.helper_available || busy) return;
        const s = smbShares[Number(b.dataset.smbDel)];
        if (!s) return;
        confirmDelete = { kind: 'samba', name: s.name };
        render();
      });
    });
    container.querySelectorAll('[data-smb-del-confirm]').forEach((b) => {
      b.addEventListener('click', async () => {
        if (!isAdmin || !lastData?.helper_available || busy) return;
        const s = smbShares[Number(b.dataset.smbDelConfirm)];
        if (!s) return;
        err = '';
        notice = '';
        busy = true;
        render();
        try {
          const res = await ctx.apiFetch('/api/m/shares/samba/share/delete', { method: 'POST', json: { name: s.name } });
          if (disposed) return;
          confirmDelete = null;
          if (sambaForm?.old_name === s.name) sambaForm = null;
          notice = `Deleted Samba share "${res.name}" and validated with testparm${res.backup ? ` (backup: ${res.backup})` : ''}. Click Reload to apply.`;
          if (res.overview) {
            lastData = res.overview;
            ctx.onRefreshModules?.();
          } else {
            busy = false;
            await load();
            return;
          }
          if (rawOpen && rawTarget === 'samba') {
            busy = false;
            await loadRawConfig('samba');
            return;
          }
        } catch (ex) {
          if (!disposed) err = ex.message;
        } finally {
          busy = false;
          if (!disposed) render();
        }
      });
    });

    // NFS CRUD bindings
    container.querySelector('[data-nfs-add]')?.addEventListener('click', () => {
      if (!isAdmin || !lastData?.helper_available || busy) return;
      err = '';
      notice = '';
      confirmDelete = null;
      nfsForm = {
        old_path: '',
        old_client: '',
        path: '',
        client: '',
        rw: false,
        sync: true,
        no_subtree_check: true,
        root_squash: true,
        extra_opts: '',
      };
      render();
    });
    container.querySelectorAll('[data-nfs-edit]').forEach((b) => {
      b.addEventListener('click', () => {
        if (!isAdmin || !lastData?.helper_available || busy) return;
        const x = nfsExports[Number(b.dataset.nfsEdit)];
        if (!x) return;
        err = '';
        notice = '';
        confirmDelete = null;
        const parsed = parseNfsOptions(x.options);
        nfsForm = {
          old_path: x.path || '',
          old_client: x.client || '',
          path: x.path || '',
          client: x.client || '',
          ...parsed,
        };
        render();
      });
    });
    container.querySelectorAll('[data-nfs-cancel]').forEach((b) => {
      b.addEventListener('click', () => {
        if (busy) return;
        nfsForm = null;
        render();
      });
    });
    container.querySelector('[data-nfs-save]')?.addEventListener('click', async () => {
      if (!nfsForm || !isAdmin || !lastData?.helper_available || busy) return;
      err = '';
      notice = '';
      busy = true;
      const payload = { ...nfsForm };
      if (!payload.old_path || !payload.old_client) {
        delete payload.old_path;
        delete payload.old_client;
      }
      render();
      try {
        const res = await ctx.apiFetch('/api/m/shares/nfs/export', { method: 'POST', json: payload });
        if (disposed) return;
        nfsForm = null;
        notice = `Saved NFS export "${res.export_path}" for "${res.client}"${res.backup ? ` (backup: ${res.backup})` : ''}. Click Reload to apply.`;
        if (res.overview) {
          lastData = res.overview;
          ctx.onRefreshModules?.();
        } else {
          busy = false;
          await load();
          return;
        }
        if (rawOpen && rawTarget === 'nfs') {
          busy = false;
          await loadRawConfig('nfs');
          return;
        }
      } catch (ex) {
        if (!disposed) err = ex.message;
      } finally {
        busy = false;
        if (!disposed) render();
      }
    });
    container.querySelectorAll('[data-nfs-del]').forEach((b) => {
      b.addEventListener('click', () => {
        if (!isAdmin || !lastData?.helper_available || busy) return;
        const x = nfsExports[Number(b.dataset.nfsDel)];
        if (!x) return;
        confirmDelete = { kind: 'nfs', path: x.path, client: x.client };
        render();
      });
    });
    container.querySelectorAll('[data-nfs-del-confirm]').forEach((b) => {
      b.addEventListener('click', async () => {
        if (!isAdmin || !lastData?.helper_available || busy) return;
        const x = nfsExports[Number(b.dataset.nfsDelConfirm)];
        if (!x) return;
        err = '';
        notice = '';
        busy = true;
        render();
        try {
          const res = await ctx.apiFetch('/api/m/shares/nfs/export/delete', {
            method: 'POST',
            json: { path: x.path, client: x.client },
          });
          if (disposed) return;
          confirmDelete = null;
          if (nfsForm?.old_path === x.path && nfsForm?.old_client === x.client) nfsForm = null;
          notice = `Deleted NFS export "${res.export_path}" for "${res.client}"${res.backup ? ` (backup: ${res.backup})` : ''}. Click Reload to apply.`;
          if (res.overview) {
            lastData = res.overview;
            ctx.onRefreshModules?.();
          } else {
            busy = false;
            await load();
            return;
          }
          if (rawOpen && rawTarget === 'nfs') {
            busy = false;
            await loadRawConfig('nfs');
            return;
          }
        } catch (ex) {
          if (!disposed) err = ex.message;
        } finally {
          busy = false;
          if (!disposed) render();
        }
      });
    });

    container.querySelectorAll('[data-del-cancel]').forEach((b) => {
      b.addEventListener('click', () => {
        if (busy) return;
        confirmDelete = null;
        render();
      });
    });

    // Reload daemon bindings
    container.querySelectorAll('[data-reload]').forEach((b) => {
      b.addEventListener('click', async () => {
        if (!isAdmin || !lastData?.helper_available || busy) return;
        const target = b.dataset.reload;
        err = '';
        notice = '';
        busy = true;
        render();
        try {
          await ctx.apiFetch('/api/m/shares/reload', { method: 'POST', json: { target } });
          if (disposed) return;
          notice = `Reload requested for ${target}.`;
          busy = false;
          await load();
        } catch (ex) {
          if (!disposed) {
            err = ex.message;
            busy = false;
            render();
          }
        }
      });
    });

    // Raw config (Advanced) bindings
    container.querySelector('[data-raw-toggle]')?.addEventListener('click', () => {
      if (busy) return;
      rawOpen = !rawOpen;
      if (rawOpen) {
        openRawTab(rawTarget, !rawEditor || rawEditor.target !== rawTarget);
      } else {
        render();
      }
    });
    container.querySelectorAll('[data-raw-tab]').forEach((b) => {
      b.addEventListener('click', () => {
        if (busy) return;
        err = '';
        notice = '';
        openRawTab(b.dataset.rawTab, false);
      });
    });
    container.querySelector('[data-raw-reload]')?.addEventListener('click', () => {
      if (busy) return;
      err = '';
      notice = '';
      loadRawConfig(rawTarget);
    });
    container.querySelector('[data-raw-save]')?.addEventListener('click', async () => {
      if (!rawEditor || !isAdmin || !lastData?.helper_available || busy) return;
      err = '';
      notice = '';
      busy = true;
      const payload = { target: rawEditor.target, content: rawEditor.content };
      render();
      try {
        const res = await ctx.apiFetch('/api/m/shares/config', { method: 'POST', json: payload });
        if (disposed) return;
        notice = `Saved ${res.path}${res.backup ? ` (backup: ${res.backup})` : ''}. Click Reload to apply.`;
        busy = false;
        await load();
      } catch (ex) {
        if (!disposed) {
          err = ex.message;
          busy = false;
          render();
        }
      }
    });
  }

  async function load() {
    try {
      const next = await ctx.apiFetch('/api/m/shares/overview');
      if (disposed) return;
      lastData = next;
      render();
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }

  load();
  return () => { disposed = true; container.innerHTML = ''; };
}
