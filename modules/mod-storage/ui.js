export function mount(container, ctx) {
  let disposed = false;
  let showVirtual = false;
  let lastData = null;
  const collapsedDisks = new Set();

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');

  const VIRTUAL_FS = new Set([
    'tmpfs', 'devtmpfs', 'devpts', 'proc', 'sysfs', 'cgroup', 'cgroup2',
    'overlay', 'debugfs', 'tracefs', 'securityfs', 'pstore', 'bpf',
    'configfs', 'ramfs', 'mqueue', 'hugetlbfs', 'fusectl',
  ]);

  const isVirtualMount = (v) => {
    if (typeof v.virtual === 'boolean') return v.virtual;
    const fs = String(v.fs_type || '').toLowerCase();
    const m = String(v.mount || '');
    const dev = String(v.device || '');
    if (VIRTUAL_FS.has(fs)) return true;
    if (dev.startsWith('/dev/')) return false;
    return dev === 'udev' || dev === 'none' || /^\/(dev|run|sys|proc)(\/|$)/.test(m);
  };

  const fmtBus = (bus, rot, media) => {
    const parts = [];
    if (bus) parts.push(String(bus).toUpperCase());
    if (media && String(media).toLowerCase() !== 'unspecified') {
      parts.push(String(media));
    } else if (rot === true) {
      parts.push('HDD');
    } else if (rot === false) {
      parts.push('SSD');
    }
    return parts.join(' · ');
  };

  const suggestedMountCmd = (u) => {
    const p = String(u.path || '');
    const fs = String(u.fstype || '').trim();
    if (!fs || !/^\/dev\/[A-Za-z0-9._/-]+$/.test(p) || p.includes('..')) return '';
    const slug = String(u.label || u.name || 'drive')
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-+|-+$/g, '')
      .slice(0, 32) || 'drive';
    return `sudo mkdir -p /mnt/${slug} && sudo mount ${p} /mnt/${slug}`;
  };

  const countUnmountedChildren = (node) => {
    let count = 0;
    for (const c of node.children || []) {
      if (c.unmounted) count += 1;
      count += countUnmountedChildren(c);
    }
    return count;
  };

  const renderVolumeRow = (v, muted = false) => {
    const total = Number(v.total_bytes || 0);
    const used = Number(v.used_bytes || 0);
    const pct = total > 0 ? Math.min(100, (used / total) * 100) : 0;
    const tone = pct >= 88 ? 'err' : pct >= 70 ? 'warn' : 'ok';
    return `<div style="${muted ? 'opacity:0.76;' : ''}">
      <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap;font-size:12px;" class="mono">
        <span style="display:inline-flex;align-items:center;gap:6px;flex-wrap:wrap;">
          <strong>${esc(v.mount)}</strong>
          ${v.label ? `<span style="color:var(--text-muted);">${esc(v.label)}</span>` : ''}
          ${v.fs_type ? `<span class="badge">${esc(v.fs_type)}</span>` : ''}
          ${v.device && v.device !== v.mount ? `<span style="color:var(--text-dim);font-size:11px;">${esc(v.device)}</span>` : ''}
          ${v.health ? `<span class="badge ${v.health === 'Healthy' ? 'ok' : 'warn'}">${esc(v.health)}</span>` : ''}
        </span>
        <span style="color:var(--text-muted);">${ctx.fmtBytes(used)} / ${ctx.fmtBytes(total)} (${pct.toFixed(1)}%)</span>
      </div>
      <div class="bar" style="margin-top:4px;"><span class="${muted ? '' : tone}" style="width:${pct.toFixed(1)}%"></span></div>
    </div>`;
  };

  const renderTreeChild = (c, depth = 0) => {
    const mps = Array.isArray(c.mountpoints) && c.mountpoints.length
      ? c.mountpoints
      : c.mountpoint
        ? [c.mountpoint]
        : [];
    const fs = String(c.fstype || '').trim();
    const isSwap = fs.toLowerCase() === 'swap';
    const hasKids = Array.isArray(c.children) && c.children.length > 0;

    let statusBadge = '<span class="badge">Unused</span>';
    if (isSwap) {
      statusBadge = `<span class="badge">${mps.length ? `Swap · ${esc(mps.join(', '))}` : 'Swap'}</span>`;
    } else if (mps.length) {
      statusBadge = `<span class="badge ok">Mounted &rarr; ${esc(mps.join(', '))}</span>`;
    } else if (c.unmounted) {
      statusBadge = '<span class="badge warn">Unmounted</span>';
    } else if (hasKids) {
      statusBadge = `<span class="badge">${c.children.length} child${c.children.length === 1 ? '' : 'ren'}</span>`;
    }

    const indentPx = 18 + depth * 18;
    const rowHtml = `<div style="display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;padding:7px 12px 7px ${indentPx}px;border-top:1px solid var(--border);font-size:12px;">
      <div style="display:flex;align-items:center;gap:8px;flex-wrap:wrap;min-width:0;">
        <span style="color:var(--text-dim);font-family:var(--mono);">&lfloor;</span>
        <span class="mono" style="font-weight:500;">${esc(c.path || c.name || 'part')}</span>
        ${c.label ? `<span style="color:var(--text);font-weight:500;">${esc(c.label)}</span>` : ''}
        ${fs ? `<span class="badge info">${esc(fs)}</span>` : '<span class="badge">unformatted</span>'}
        ${c.dev_type && c.dev_type !== 'part' ? `<span class="badge">${esc(c.dev_type)}</span>` : ''}
      </div>
      <div style="display:flex;align-items:center;gap:8px;flex-wrap:wrap;">
        <span class="mono" style="color:var(--text-muted);">${ctx.fmtBytes(Number(c.size_bytes ?? c.size ?? 0))}</span>
        ${statusBadge}
      </div>
    </div>`;

    const nestedHtml = hasKids
      ? c.children.map((kid) => renderTreeChild(kid, depth + 1)).join('')
      : '';
    return rowHtml + nestedHtml;
  };

  const render = () => {
    if (disposed || !lastData) return;
    const data = lastData;
    const allVols = Array.isArray(data.volumes) ? data.volumes : [];
    const realVols = allVols.filter((v) => !isVirtualMount(v));
    const virtualVols = allVols.filter((v) => isVirtualMount(v));
    const unmounted = Array.isArray(data.unmounted) ? data.unmounted : [];
    const devs = Array.isArray(data.devices) ? data.devices : [];
    const copyCmds = [];

    const unmountedRows = unmounted.map((u) => {
      const parentBus = [
        u.parent_disk || '',
        fmtBus(u.bus, u.rotational, null),
      ].filter(Boolean).join(' · ') || '—';
      const cmd = suggestedMountCmd(u);
      let cmdHtml = '';
      if (cmd) {
        const idx = copyCmds.push(cmd) - 1;
        cmdHtml = `<div style="display:flex;align-items:center;gap:8px;margin-top:4px;flex-wrap:wrap;">
          <code class="mono" style="font-size:11px;color:var(--text-dim);background:var(--surface-elev);border:1px solid var(--border);border-radius:4px;padding:2px 6px;" title="Read-only mount command example (not executed automatically)">${esc(cmd)}</code>
          <button type="button" class="btn sm ghost" data-copy-idx="${idx}" style="font-size:11px;padding:2px 6px;">Copy</button>
        </div>`;
      } else if (data.source === 'windows-storage') {
        cmdHtml = `<div style="margin-top:3px;font-size:11px;color:var(--text-dim);">Read-only info — manage drive letters in Disk Management (diskmgmt.msc).</div>`;
      }
      const fsLabel = u.fstype ? `<span class="badge info">${esc(u.fstype)}</span>` : '<span class="badge">unformatted</span>';
      return `<tr>
        <td>
          <div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap;">
            <span class="mono" style="font-weight:600;">${esc(u.path || u.name || 'device')}</span>
            ${u.dev_type && u.dev_type !== 'part' ? `<span class="badge">${esc(u.dev_type)}</span>` : ''}
          </div>
          ${cmdHtml}
        </td>
        <td style="font-weight:${u.label ? '600' : '400'};color:${u.label ? 'var(--text)' : 'var(--text-dim)'};">${esc(u.label || '—')}</td>
        <td>${fsLabel}</td>
        <td class="mono">${ctx.fmtBytes(Number(u.size_bytes ?? u.size ?? 0))}</td>
        <td class="mono" style="color:var(--text-muted);" title="${esc(u.model || '')}">${esc(parentBus)}</td>
        <td><span class="badge warn">Unmounted</span></td>
      </tr>`;
    }).join('');

    const diskCards = devs.length
      ? devs.map((d, idx) => {
          const diskKey = String(d.path || d.name || d.FriendlyName || `disk-${idx}`);
          const children = Array.isArray(d.children) ? d.children : [];
          const expanded = !collapsedDisks.has(diskKey);
          const unmountedKids = countUnmountedChildren(d);
          const meta = fmtBus(d.bus, d.rotational, d.MediaType);
          const sizeBytes = Number(d.size_bytes ?? d.Size ?? d.size ?? 0);
          const title = d.FriendlyName || d.model || d.name || 'disk';
          const pathLabel = d.path || (d.name ? `/dev/${d.name}` : '');
          const statusText = d.HealthStatus || d.state || '';
          const statusOk = statusText === 'Healthy' || statusText === 'running';
          const directMps = Array.isArray(d.mountpoints) && d.mountpoints.length
            ? d.mountpoints
            : d.mountpoint
              ? [d.mountpoint]
              : [];

          let bodyHtml = '';
          if (expanded) {
            if (children.length) {
              bodyHtml = children.map((c) => renderTreeChild(c, 0)).join('');
            } else if (directMps.length) {
              bodyHtml = `<div style="padding:7px 12px 7px 18px;border-top:1px solid var(--border);font-size:12px;display:flex;justify-content:space-between;align-items:center;gap:8px;">
                <span class="mono" style="color:var(--text-muted);">${esc(d.fstype || 'raw disk')}</span>
                <span class="badge ok">Mounted &rarr; ${esc(directMps.join(', '))}</span>
              </div>`;
            } else if (d.unmounted) {
              bodyHtml = `<div style="padding:7px 12px 7px 18px;border-top:1px solid var(--border);font-size:12px;display:flex;justify-content:space-between;align-items:center;gap:8px;">
                <span class="mono" style="color:var(--text-muted);">${esc(d.fstype || 'raw disk')}${d.label ? ` · ${esc(d.label)}` : ''}</span>
                <span class="badge warn">Unmounted</span>
              </div>`;
            } else {
              bodyHtml = `<div style="padding:7px 12px 7px 18px;border-top:1px solid var(--border);font-size:12px;color:var(--text-dim);">No partitions reported.</div>`;
            }
          }

          return `<div style="border:1px solid var(--border);border-radius:var(--radius-sm);background:var(--surface);overflow:hidden;">
            <button type="button" data-disk-toggle="${esc(diskKey)}" aria-expanded="${expanded ? 'true' : 'false'}" style="border:0;margin:0;color:var(--text);font:inherit;text-align:left;box-sizing:border-box;width:100%;display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;padding:9px 12px;background:var(--surface-elev);cursor:pointer;">
              <span style="display:inline-flex;align-items:center;gap:8px;flex-wrap:wrap;min-width:0;">
                <span class="mono" style="color:var(--text-muted);width:12px;display:inline-block;">${expanded ? '&#9662;' : '&#9656;'}</span>
                <strong style="font-size:13px;">${esc(title)}</strong>
                ${pathLabel && pathLabel !== title ? `<span class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(pathLabel)}</span>` : ''}
                ${meta ? `<span class="badge">${esc(meta)}</span>` : ''}
                ${d.dev_type && d.dev_type !== 'disk' ? `<span class="badge">${esc(d.dev_type)}</span>` : ''}
              </span>
              <span style="display:inline-flex;align-items:center;gap:8px;flex-wrap:wrap;">
                <span class="mono" style="font-size:12px;color:var(--text-muted);">${ctx.fmtBytes(sizeBytes)}</span>
                ${children.length ? `<span class="badge mono">${children.length} part${children.length === 1 ? '' : 's'}</span>` : ''}
                ${unmountedKids > 0 ? `<span class="badge warn mono">${unmountedKids} unmounted</span>` : ''}
                ${statusText ? `<span class="badge ${statusOk ? 'ok' : ''}">${esc(statusText)}</span>` : ''}
              </span>
            </button>
            ${bodyHtml}
          </div>`;
        }).join('')
      : '<div class="empty">No physical disks reported.</div>';

    container.innerHTML = `
      <div class="toolbar">
        <button type="button" class="btn sm" data-refresh>Refresh</button>
        <span class="badge mono">${realVols.length} mounted</span>
        ${unmounted.length ? `<span class="badge warn mono">${unmounted.length} unmounted</span>` : ''}
        <span class="badge ok mono" style="margin-left:auto;">${esc(data.source)} · pid ${esc(data.pid)}</span>
      </div>

      <div class="card" style="margin-bottom:12px;">
        <div class="card-head">
          <span class="card-label">Volumes &amp; Mounts</span>
          <span class="badge mono">${realVols.length}</span>
        </div>
        <div style="display:flex;flex-direction:column;gap:10px;">
          ${realVols.length ? realVols.map((v) => renderVolumeRow(v, false)).join('') : '<div class="empty">No physical volumes mounted.</div>'}
        </div>
        ${virtualVols.length ? `
          <div style="margin-top:12px;padding-top:10px;border-top:1px solid var(--border);">
            <button type="button" class="btn sm ghost" data-toggle-virtual aria-expanded="${showVirtual ? 'true' : 'false'}">
              ${showVirtual ? 'Hide' : 'Show'} virtual/tmpfs mounts (${virtualVols.length})
            </button>
            ${showVirtual ? `<div style="display:flex;flex-direction:column;gap:10px;margin-top:10px;">${virtualVols.map((v) => renderVolumeRow(v, true)).join('')}</div>` : ''}
          </div>
        ` : ''}
      </div>

      <div class="card" style="margin-bottom:12px;${unmounted.length ? 'border-left:3px solid var(--warn);' : ''}">
        <div class="card-head">
          <span class="card-label">Unmounted Partitions &amp; Drives</span>
          <span class="badge ${unmounted.length ? 'warn' : ''} mono">${unmounted.length}</span>
        </div>
        ${unmounted.length ? `
          <div class="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>Device</th>
                  <th>Label</th>
                  <th>Filesystem</th>
                  <th>Size</th>
                  <th>Parent / Bus</th>
                  <th>Status</th>
                </tr>
              </thead>
              <tbody>${unmountedRows}</tbody>
            </table>
          </div>
        ` : '<div class="empty" style="padding:18px 16px;">All detected partitions are currently mounted.</div>'}
      </div>

      <div class="card" style="margin-bottom:12px;">
        <div class="card-head">
          <span class="card-label">Physical Disks &amp; Partition Tree</span>
          <span class="badge mono">${devs.length}</span>
        </div>
        <div style="display:flex;flex-direction:column;gap:8px;">
          ${diskCards}
        </div>
      </div>

      ${data.fstab ? `<div class="card"><div class="card-head"><span class="card-label">/etc/fstab</span></div><pre class="mono" style="margin:0;font-size:12px;overflow-x:auto;color:var(--text-muted);">${esc(data.fstab)}</pre></div>` : ''}
    `;

    container.querySelector('[data-refresh]')?.addEventListener('click', load);
    container.querySelector('[data-toggle-virtual]')?.addEventListener('click', () => {
      showVirtual = !showVirtual;
      render();
    });
    container.querySelectorAll('[data-disk-toggle]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const key = btn.getAttribute('data-disk-toggle');
        if (!key) return;
        if (collapsedDisks.has(key)) collapsedDisks.delete(key);
        else collapsedDisks.add(key);
        render();
      });
    });
    container.querySelectorAll('[data-copy-idx]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const idx = Number(btn.getAttribute('data-copy-idx'));
        const cmd = copyCmds[idx];
        if (!cmd) return;
        try {
          await navigator.clipboard.writeText(cmd);
          const prev = btn.textContent;
          btn.textContent = 'Copied';
          setTimeout(() => { if (!disposed) btn.textContent = prev; }, 1400);
        } catch {
          btn.textContent = 'Select code';
          setTimeout(() => { if (!disposed) btn.textContent = 'Copy'; }, 1400);
        }
      });
    });
  };

  async function load() {
    container.innerHTML = '<div class="empty mono">Querying storage…</div>';
    try {
      const data = await ctx.apiFetch('/api/m/storage/overview');
      if (disposed) return;
      lastData = data;
      render();
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }

  load();
  return () => { disposed = true; container.innerHTML = ''; };
}
