export function mount(container, ctx) {
  let disposed = false;
  let activeTab = 'overview'; // 'overview' | 'partitions' | 'health'
  let showVirtual = false;
  let lastData = null;
  let selectedDiskPath = '';
  let selectedSeg = null; // { kind: 'part'|'free', diskPath, path, name, number, size_bytes, start_bytes, end_bytes, fstype, label, uuid, mountpoints, protected, readonly, flags, parttypename, fsavail, fsuse_pct }
  let layoutCache = new Map(); // diskPath -> { loading, data }
  let smartCache = new Map(); // diskPath -> { loading, data, error }
  let revealSerial = false;
  let pendingSelfTest = null; // null | 'short' | 'long'
  let notice = null; // { kind: 'ok'|'err', msg }
  let busy = false;
  let modal = null; // null | { kind: 'format'|'delete'|'create', seg, confirmText, fsType, label, sizeMiB, error }
  const collapsedDisks = new Set();

  const isAdmin = !ctx.role || ctx.role === 'admin';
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

  const FS_COLORS = {
    ext4: { bg: '#2f6f9f', border: '#55a0d8', label: 'ext4' },
    ext3: { bg: '#2f6f9f', border: '#55a0d8', label: 'ext3' },
    ext2: { bg: '#2f6f9f', border: '#55a0d8', label: 'ext2' },
    btrfs: { bg: '#2d7a64', border: '#4cc39f', label: 'btrfs' },
    xfs: { bg: '#6e529e', border: '#9c7bd6', label: 'xfs' },
    ntfs: { bg: '#3e5e96', border: '#6d92d6', label: 'ntfs' },
    ntfs3: { bg: '#3e5e96', border: '#6d92d6', label: 'ntfs3' },
    vfat: { bg: '#9e7528', border: '#d9aa4c', label: 'fat32/vfat' },
    fat32: { bg: '#9e7528', border: '#d9aa4c', label: 'fat32' },
    fat16: { bg: '#9e7528', border: '#d9aa4c', label: 'fat16' },
    exfat: { bg: '#a36028', border: '#dc8b4a', label: 'exfat' },
    swap: { bg: '#8a3c48', border: '#cc6070', label: 'swap' },
    'linux-swap(v1)': { bg: '#8a3c48', border: '#cc6070', label: 'swap' },
    crypto_luks: { bg: '#5a446e', border: '#8f72aa', label: 'LUKS' },
    free: { bg: 'transparent', border: 'var(--border)', label: 'unallocated' },
    other: { bg: '#4e5866', border: '#7b8799', label: 'other' },
  };

  const fsStyle = (fstype, isFree) => {
    if (isFree) return FS_COLORS.free;
    const key = String(fstype || '').toLowerCase();
    return FS_COLORS[key] || (key.includes('swap') ? FS_COLORS.swap : FS_COLORS.other);
  };

  const isVirtualMount = (v) => {
    if (typeof v.virtual === 'boolean') return v.virtual;
    const fs = String(v.fs_type || '').toLowerCase();
    const m = String(v.mount || '');
    const dev = String(v.device || '');
    if (VIRTUAL_FS.has(fs)) return true;
    if (dev.startsWith('/dev/')) return false;
    return dev === 'udev' || dev === 'none' || /^\/(dev|run|sys|proc)(\/|$)/.test(m);
  };

  const isProtectedMp = (mp) => {
    const clean = mp && mp.length > 1 ? mp.replace(/\/+$/, '') : mp || '';
    return ['/', '/boot', '/boot/efi', '/efi', '/var', '/usr', '/etc', '/home', '/lib', '/lib64', '/bin', '/sbin', '/opt', '/root', '/run', '/dev', '/proc', '/sys', '/snap'].includes(clean)
      || /^\/(boot|usr|etc|lib|lib64|bin|sbin|run|dev|proc|sys)\//.test(clean)
      || clean.startsWith('/var/lib/ferrohelm');
  };

  const fmtBus = (bus, rot, media) => {
    const parts = [];
    if (bus) parts.push(String(bus).toUpperCase());
    if (media && String(media).toLowerCase() !== 'unspecified') parts.push(String(media));
    else if (rot === true) parts.push('HDD');
    else if (rot === false) parts.push('SSD');
    return parts.join(' · ');
  };

  const slugForPart = (p) =>
    String(p?.label || p?.name || 'drive')
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-+|-+$/g, '')
      .slice(0, 32) || 'drive';

  const suggestedMountCmd = (u) => {
    const p = String(u.path || '');
    const fs = String(u.fstype || '').trim();
    if (!fs || !/^\/dev\/[A-Za-z0-9._/-]+$/.test(p) || p.includes('..')) return '';
    return `sudo mkdir -p /mnt/${slugForPart(u)} && sudo mount ${p} /mnt/${slugForPart(u)}`;
  };

  const countUnmountedChildren = (node) => {
    let count = 0;
    for (const c of node.children || []) {
      if (c.unmounted) count += 1;
      count += countUnmountedChildren(c);
    }
    return count;
  };

  const isWholeBlockDev = (path) => /^\/dev\/(sd[a-z]+|vd[a-z]+|xvd[a-z]+|nvme\d+n\d+|mmcblk\d+)$/.test(String(path || ''));

  const getTempUnit = () => {
    try {
      const p = JSON.parse(localStorage.getItem('fh-ui-prefs') || '{}');
      return p.temp_unit === 'f' ? 'f' : 'c';
    } catch {
      return 'c';
    }
  };

  const fmtTemp = (c) => {
    if (c === null || c === undefined || !Number.isFinite(Number(c))) return '—';
    const cv = Number(c);
    if (getTempUnit() === 'f') return `${Math.round((cv * 9) / 5 + 32)}°F`;
    return `${cv}°C`;
  };

  const fmtHours = (h) => {
    if (h === null || h === undefined || !Number.isFinite(Number(h))) return '—';
    const hrs = Math.max(0, Math.floor(Number(h)));
    if (hrs < 48) return `${hrs.toLocaleString()} h`;
    const days = Math.floor(hrs / 24);
    if (days < 365) return `${hrs.toLocaleString()} h (${days} d)`;
    const yrs = (days / 365.25).toFixed(1);
    return `${hrs.toLocaleString()} h (${yrs} yr)`;
  };

  async function ensureSmart(diskPath, force = false) {
    if (!diskPath) return;
    if (!force && (smartCache.get(diskPath)?.loading || smartCache.get(diskPath)?.data)) return;
    smartCache.set(diskPath, { loading: true, data: null, error: '' });
    if (activeTab === 'health') render();
    try {
      const res = await ctx.apiFetch(`/api/m/storage/smart?device=${encodeURIComponent(diskPath)}`);
      if (disposed) return;
      smartCache.set(diskPath, { loading: false, data: res, error: '' });
      if (activeTab === 'health') render();
    } catch (e) {
      if (!disposed) {
        smartCache.set(diskPath, { loading: false, data: null, error: e.message || 'SMART query failed' });
        if (activeTab === 'health') render();
      }
    }
  }

  async function startSelfTest(diskPath, kind) {
    if (busy || !diskPath) return;
    busy = true;
    notice = null;
    pendingSelfTest = null;
    render();
    try {
      const res = await ctx.apiFetch('/api/m/storage/smart/selftest', {
        method: 'POST',
        body: JSON.stringify({ device: diskPath, kind }),
      });
      if (disposed) return;
      notice = { kind: 'ok', msg: `Started ${kind} SMART self-test on ${diskPath}.${res?.output ? ' Check back after completion.' : ''}` };
      smartCache.delete(diskPath);
      await ensureSmart(diskPath, true);
    } catch (e) {
      if (!disposed) notice = { kind: 'err', msg: e.message || 'Failed to start self-test' };
    } finally {
      if (!disposed) {
        busy = false;
        render();
      }
    }
  }

  const renderHealthGauge = (score, status) => {
    const valid = score !== null && score !== undefined && Number.isFinite(Number(score));
    const pct = valid ? Math.max(0, Math.min(100, Number(score))) : 0;
    const r = 34;
    const circ = 2 * Math.PI * r;
    const dash = valid ? (pct / 100) * circ : 0;
    const col = status === 'good' ? 'var(--ok, #34c77b)' : status === 'caution' ? 'var(--warn, #e5a93b)' : status === 'bad' ? 'var(--err, #e05d5d)' : 'var(--text-dim)';
    const lbl = status === 'good' ? 'GOOD' : status === 'caution' ? 'CAUTION' : status === 'bad' ? 'BAD' : 'N/A';
    return `<div style="position:relative;width:88px;height:88px;flex:0 0 88px;">
      <svg width="88" height="88" viewBox="0 0 88 88" aria-label="Health score ${valid ? `${pct}%` : 'unavailable'}">
        <circle cx="44" cy="44" r="${r}" fill="none" stroke="var(--border)" stroke-width="8" />
        <circle cx="44" cy="44" r="${r}" fill="none" stroke="${col}" stroke-width="8" stroke-linecap="round" stroke-dasharray="${dash.toFixed(1)} ${circ.toFixed(1)}" transform="rotate(-90 44 44)" />
      </svg>
      <div style="position:absolute;inset:0;display:flex;flex-direction:column;align-items:center;justify-content:center;line-height:1.1;">
        <span class="mono" style="font-size:19px;font-weight:700;color:${col};">${valid ? `${pct}%` : '—'}</span>
        <span style="font-size:9px;font-weight:700;letter-spacing:0.06em;color:var(--text-muted);margin-top:2px;">${lbl}</span>
      </div>
    </div>`;
  };

  const renderHealthTab = (devs, isLinux, helperOk) => {
    const physicalDisks = devs.filter((d) => d.dev_type === 'disk' || (Array.isArray(d.children) && d.children.length));
    if (!physicalDisks.length) {
      return '<div class="card"><div class="empty">No physical disks reported.</div></div>';
    }
    if (!selectedDiskPath || !physicalDisks.some((d) => String(d.path || d.name) === selectedDiskPath)) {
      selectedDiskPath = String(physicalDisks[0].path || physicalDisks[0].name || '');
    }
    const activeDisk = physicalDisks.find((d) => String(d.path || d.name) === selectedDiskPath) || physicalDisks[0];
    const dp = String(activeDisk.path || activeDisk.name || '');

    if (!smartCache.has(dp) && (!isLinux || helperOk)) {
      ensureSmart(dp);
    }
    const entry = smartCache.get(dp);

    const diskPills = physicalDisks
      .map((d) => {
        const p = String(d.path || d.name || '');
        const act = p === dp;
        const cached = smartCache.get(p)?.data;
        const dot = cached?.health_status === 'good' ? 'var(--ok, #34c77b)'
          : cached?.health_status === 'caution' ? 'var(--warn, #e5a93b)'
          : cached?.health_status === 'bad' ? 'var(--err, #e05d5d)' : '';
        return `<button type="button" class="btn sm ${act ? 'primary' : ''}" data-sel-health-disk="${esc(p)}" style="display:inline-flex;align-items:center;gap:6px;">
          ${dot ? `<span style="width:7px;height:7px;border-radius:50%;background:${dot};display:inline-block;"></span>` : ''}
          <span class="mono">${esc(p)}</span>
          ${cached?.health_score != null ? `<span style="opacity:0.85;font-size:11px;" class="mono">${esc(cached.health_score)}%</span>` : ''}
          ${cached?.temperature_c != null ? `<span style="opacity:0.75;font-size:11px;" class="mono">${esc(fmtTemp(cached.temperature_c))}</span>` : ''}
        </button>`;
      })
      .join('');

    if (isLinux && !helperOk) {
      return `<div style="display:flex;gap:6px;flex-wrap:wrap;margin-bottom:10px;">${diskPills}</div>
        <div class="alert err">SMART diagnostics require <code>ferrohelm-helper</code> running on Linux (root raw-device access).</div>`;
    }
    if (entry?.loading) {
      return `<div style="display:flex;gap:6px;flex-wrap:wrap;margin-bottom:10px;">${diskPills}</div>
        <div class="card"><div class="empty mono">Reading SMART health from ${esc(dp)}…</div></div>`;
    }
    if (entry?.error) {
      return `<div style="display:flex;gap:6px;flex-wrap:wrap;margin-bottom:10px;">${diskPills}</div>
        <div class="alert err">${esc(entry.error)}</div>`;
    }
    const h = entry?.data;
    if (!h) {
      return `<div style="display:flex;gap:6px;flex-wrap:wrap;margin-bottom:10px;">${diskPills}</div>
        <div class="card"><div class="empty">Select a disk to inspect SMART health.</div></div>`;
    }

    const tempVal = h.temperature_c;
    const tempBadge = tempVal == null ? ''
      : tempVal >= 55 ? `<span class="badge err mono">${esc(fmtTemp(tempVal))}</span>`
      : tempVal >= 45 ? `<span class="badge warn mono">${esc(fmtTemp(tempVal))}</span>`
      : `<span class="badge ok mono">${esc(fmtTemp(tempVal))}</span>`;
    const serialShown = h.serial ? (revealSerial ? h.serial : '••••••••••••') : '—';
    const crit = h.critical || {};
    const isNvme = String(h.protocol || '').toUpperCase() === 'NVME';

    const metricCard = (label, val, tone = '') => {
      const col = tone === 'crit' ? 'var(--err, #e05d5d)' : tone === 'warn' ? 'var(--warn, #e5a93b)' : tone === 'ok' ? 'var(--ok, #34c77b)' : 'var(--text)';
      return `<div class="card" style="padding:10px 12px;border-color:${tone === 'crit' ? 'var(--err, #e05d5d)' : tone === 'warn' ? 'var(--warn, #e5a93b)' : 'var(--border)'};">
        <div style="font-size:10.5px;color:var(--text-muted);text-transform:uppercase;letter-spacing:0.04em;">${esc(label)}</div>
        <div class="mono" style="font-size:16px;font-weight:700;margin-top:3px;color:${col};">${esc(val)}</div>
      </div>`;
    };

    const critCards = [];
    if (isNvme) {
      const pu = crit.percentage_used ?? 0;
      const sp = crit.available_spare_pct;
      const sth = crit.available_spare_thresh ?? 10;
      const me = crit.media_errors ?? 0;
      const cw = crit.critical_warning ?? 0;
      const us = crit.unsafe_shutdowns ?? 0;
      critCards.push(metricCard('Wear Used', `${pu}%`, pu >= 90 ? 'crit' : pu >= 70 ? 'warn' : 'ok'));
      if (sp != null) critCards.push(metricCard('Available Spare', `${sp}%`, sp <= sth ? 'crit' : sp <= sth + 15 ? 'warn' : 'ok'));
      critCards.push(metricCard('Media Errors', Number(me).toLocaleString(), me > 0 ? 'crit' : 'ok'));
      critCards.push(metricCard('Critical Warning', `0x${Number(cw).toString(16)}`, cw !== 0 ? 'crit' : 'ok'));
      critCards.push(metricCard('Unsafe Shutdowns', Number(us).toLocaleString(), ''));
    } else if (h.backend === 'smartctl') {
      const rs = crit.reallocated_sectors ?? 0;
      const ru = crit.reported_uncorrectable ?? 0;
      const ct = crit.command_timeout ?? 0;
      const ps = crit.pending_sectors ?? 0;
      const ou = crit.offline_uncorrectable ?? 0;
      const crc = crit.udma_crc_errors ?? 0;
      critCards.push(metricCard('Reallocated (5)', Number(rs).toLocaleString(), rs > 0 ? 'warn' : 'ok'));
      critCards.push(metricCard('Uncorrectable (187)', Number(ru).toLocaleString(), ru > 0 ? 'warn' : 'ok'));
      critCards.push(metricCard('Cmd Timeouts (188)', Number(ct).toLocaleString(), ct > 0 ? 'warn' : 'ok'));
      critCards.push(metricCard('Pending (197)', Number(ps).toLocaleString(), ps > 0 ? 'crit' : 'ok'));
      critCards.push(metricCard('Offline Uncorr (198)', Number(ou).toLocaleString(), ou > 0 ? 'crit' : 'ok'));
      critCards.push(metricCard('UDMA CRC (199)', Number(crc).toLocaleString(), crc > 0 ? 'warn' : 'ok'));
      if (crit.percentage_used != null) {
        const pu = crit.percentage_used;
        critCards.push(metricCard('SSD Wear Used', `${pu}%`, pu >= 90 ? 'crit' : pu >= 70 ? 'warn' : 'ok'));
      }
    } else {
      if (crit.percentage_used != null) critCards.push(metricCard('Wear Used', `${crit.percentage_used}%`, crit.percentage_used >= 90 ? 'crit' : crit.percentage_used >= 70 ? 'warn' : 'ok'));
      if (crit.reported_uncorrectable != null) critCards.push(metricCard('Uncorrected Reads', Number(crit.reported_uncorrectable).toLocaleString(), crit.reported_uncorrectable > 0 ? 'crit' : 'ok'));
      if (crit.read_errors_total != null) critCards.push(metricCard('Total Read Errors', Number(crit.read_errors_total).toLocaleString(), crit.read_errors_total > 0 ? 'warn' : 'ok'));
      if (crit.write_errors_total != null) critCards.push(metricCard('Total Write Errors', Number(crit.write_errors_total).toLocaleString(), crit.write_errors_total > 0 ? 'warn' : 'ok'));
    }

    const attrs = Array.isArray(h.attributes) ? h.attributes : [];
    const attrTable = attrs.length
      ? `<div class="card" style="margin-bottom:12px;">
          <div class="card-head">
            <span class="card-label">SMART Attributes</span>
            <span class="badge mono">${attrs.length}</span>
          </div>
          <div class="table-wrap">
            <table>
              <thead><tr><th style="width:46px;">ID</th><th>Attribute</th><th>Status</th><th>Current</th><th>Worst</th><th>Thresh</th><th>Raw Value</th></tr></thead>
              <tbody>
                ${attrs.map((a) => {
                  const rowBg = a.status === 'crit' ? 'background:rgba(224,93,93,0.12);' : a.status === 'warn' ? 'background:rgba(229,169,59,0.10);' : '';
                  const badge = a.status === 'crit' ? '<span class="badge err">Crit</span>' : a.status === 'warn' ? '<span class="badge warn">Warn</span>' : '<span class="badge ok">OK</span>';
                  return `<tr style="${rowBg}">
                    <td class="mono" style="color:var(--text-muted);">${esc(a.id)}</td>
                    <td class="mono" style="font-weight:500;">${esc(a.name)}</td>
                    <td>${badge}</td>
                    <td class="mono">${esc(a.value)}</td>
                    <td class="mono" style="color:var(--text-muted);">${esc(a.worst)}</td>
                    <td class="mono" style="color:var(--text-muted);">${esc(a.thresh)}</td>
                    <td class="mono">${esc(a.raw_str || a.raw_value)}</td>
                  </tr>`;
                }).join('')}
              </tbody>
            </table>
          </div>
        </div>`
      : '';

    const selftests = Array.isArray(h.selftests) ? h.selftests : [];
    const canTest = isLinux && h.supports_selftest && isAdmin;
    const selftestCard = (h.supports_selftest || selftests.length)
      ? `<div class="card">
          <div class="card-head" style="flex-wrap:wrap;gap:8px;">
            <span class="card-label">SMART Self-Tests</span>
            <div style="display:flex;gap:6px;flex-wrap:wrap;">
              ${canTest ? `
                <button type="button" class="btn sm" data-req-test="short" ${busy ? 'disabled' : ''}>Run Short (~2m)</button>
                <button type="button" class="btn sm" data-req-test="long" ${busy ? 'disabled' : ''}>Run Extended</button>
              ` : !isAdmin && h.supports_selftest ? '<span class="badge warn">Admin required</span>' : ''}
            </div>
          </div>
          ${pendingSelfTest ? `<div style="display:flex;align-items:center;gap:8px;flex-wrap:wrap;padding:8px 10px;margin-bottom:10px;border:1px solid var(--warn, #e5a93b);border-radius:6px;font-size:12px;">
            <span>Start non-destructive <strong>${esc(pendingSelfTest)}</strong> self-test on <code class="mono">${esc(dp)}</code>?</span>
            <button type="button" class="btn primary sm" data-confirm-test="${esc(pendingSelfTest)}" ${busy ? 'disabled' : ''}>Confirm Start</button>
            <button type="button" class="btn sm ghost" data-cancel-test>Cancel</button>
          </div>` : ''}
          ${selftests.length ? `<div class="table-wrap"><table>
            <thead><tr><th style="width:42px;">#</th><th>Type</th><th>Result</th><th>Life Hours</th></tr></thead>
            <tbody>${selftests.map((t) => `<tr>
              <td class="mono" style="color:var(--text-muted);">${esc(t.num)}</td>
              <td>${esc(t.type_desc)}</td>
              <td><span class="badge ${String(t.status || '').toLowerCase().includes('without error') || String(t.status || '').toLowerCase().includes('success') ? 'ok' : ''}">${esc(t.status)}</span></td>
              <td class="mono">${t.lifetime_hours != null ? `${Number(t.lifetime_hours).toLocaleString()} h` : '—'}</td>
            </tr>`).join('')}</tbody>
          </table></div>` : '<div style="font-size:12px;color:var(--text-muted);">No self-test entries logged yet.</div>'}
        </div>`
      : '';

    const installBanner = h.install_hint && !h.smartctl_installed
      ? `<div class="card" style="margin-bottom:12px;border-left:3px solid var(--warn);padding:10px 14px;display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;">
          <div style="font-size:12px;">
            <strong>Basic health mode (${esc(h.backend)}).</strong> Install <code>smartmontools</code> for full CrystalDiskInfo/Sentinel SMART attributes &amp; self-tests:
            <code class="mono" style="margin-left:6px;padding:2px 6px;border-radius:4px;background:var(--surface-elev);border:1px solid var(--border);">${esc(h.install_hint)}</code>
          </div>
          <button type="button" class="btn sm ghost" data-copy-hint="${esc(h.install_hint)}">Copy</button>
        </div>`
      : '';

    const passedBadge = h.smart_passed === true ? '<span class="badge ok">SMART PASSED</span>'
      : h.smart_passed === false ? '<span class="badge err">SMART FAILED</span>'
      : '<span class="badge">Health Unknown</span>';

    return `
      <div style="display:flex;gap:6px;flex-wrap:wrap;align-items:center;margin-bottom:10px;">
        ${diskPills}
        <button type="button" class="btn sm ghost" data-refresh-smart style="margin-left:auto;">Refresh Drive</button>
      </div>
      ${installBanner}
      <div class="card" style="margin-bottom:12px;">
        <div style="display:flex;gap:18px;align-items:center;flex-wrap:wrap;">
          ${renderHealthGauge(h.health_score, h.health_status)}
          <div style="flex:1 1 240px;min-width:0;">
            <div style="display:flex;align-items:center;gap:8px;flex-wrap:wrap;">
              <strong style="font-size:17px;">${esc(h.model || activeDisk.model || dp)}</strong>
              ${passedBadge}
              ${tempBadge}
              ${h.via_sat_bridge ? '<span class="badge info">USB SAT bridge</span>' : ''}
            </div>
            <div class="mono" style="font-size:12px;color:var(--text-muted);margin-top:6px;display:flex;gap:14px;flex-wrap:wrap;">
              <span>Device: <strong style="color:var(--text);">${esc(dp)}</strong></span>
              ${h.protocol ? `<span>Interface: ${esc(h.protocol)}</span>` : ''}
              ${h.is_ssd === true ? '<span>Type: SSD</span>' : h.rotation_rate ? `<span>${esc(h.rotation_rate)} RPM</span>` : ''}
              ${h.capacity_bytes ? `<span>Size: ${ctx.fmtBytes(h.capacity_bytes)}</span>` : ''}
              ${h.firmware ? `<span>FW: ${esc(h.firmware)}</span>` : ''}
              <span>Serial: <strong>${esc(serialShown)}</strong>${h.serial ? ` <button type="button" class="btn sm ghost" data-toggle-serial style="padding:1px 6px;font-size:10.5px;">${revealSerial ? 'Hide' : 'Reveal'}</button>` : ''}</span>
            </div>
          </div>
        </div>
        <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(145px,1fr));gap:8px;margin-top:14px;">
          ${metricCard('Temperature', fmtTemp(h.temperature_c), tempVal >= 55 ? 'crit' : tempVal >= 45 ? 'warn' : '')}
          ${metricCard('Power-On Time', fmtHours(h.power_on_hours), '')}
          ${h.power_cycles != null ? metricCard('Power Cycles', Number(h.power_cycles).toLocaleString(), '') : ''}
          ${h.bytes_written != null ? metricCard('Host Written (TBW)', ctx.fmtBytes(h.bytes_written), '') : ''}
          ${h.bytes_read != null ? metricCard('Host Read', ctx.fmtBytes(h.bytes_read), '') : ''}
        </div>
      </div>
      ${critCards.length ? `<div class="card" style="margin-bottom:12px;">
        <div class="card-head"><span class="card-label">Critical Health Indicators</span><span class="badge mono">${esc(h.backend)}</span></div>
        <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(140px,1fr));gap:8px;">${critCards.join('')}</div>
      </div>` : ''}
      ${attrTable}
      ${selftestCard}
    `;
  };

  const diskPartPath = (diskPath, num) => {
    if (/\/(nvme|mmcblk)/.test(diskPath)) return `${diskPath}p${num}`;
    return `${diskPath}${num}`;
  };

  const flattenParts = (node, out = []) => {
    for (const c of node?.children || []) {
      out.push(c);
      flattenParts(c, out);
    }
    return out;
  };

  const findFstabMatch = (seg) => {
    const entries = Array.isArray(lastData?.fstab_entries) ? lastData.fstab_entries : [];
    const mps = Array.isArray(seg?.mountpoints) ? seg.mountpoints : [];
    return entries.find((e) => (seg?.uuid && e.uuid && e.uuid === seg.uuid) || mps.includes(e.target)) || null;
  };

  const buildDiskSegments = (disk) => {
    const diskPath = String(disk.path || '');
    const cached = layoutCache.get(diskPath)?.data;
    const kids = Array.isArray(disk.children) ? disk.children : [];
    const byPath = new Map();
    for (const k of flattenParts(disk)) {
      if (k.path) byPath.set(k.path, k);
    }

    if (cached?.ok && Array.isArray(cached.segments) && cached.segments.length) {
      return {
        source: 'parted',
        pttype: cached.pttype || disk.pttype || '',
        totalBytes: Number(cached.size_bytes || disk.size_bytes || 0),
        segments: cached.segments.map((s) => {
          if (s.kind === 'free') {
            return {
              kind: 'free',
              diskPath,
              path: `${diskPath}:free:${s.start_bytes}`,
              name: 'Unallocated',
              number: null,
              start_bytes: Number(s.start_bytes || 0),
              end_bytes: Number(s.end_bytes || 0),
              size_bytes: Number(s.size_bytes || 0),
              fstype: 'free',
              label: '',
              uuid: '',
              mountpoints: [],
              protected: false,
              flags: [],
            };
          }
          const partPath = s.number ? diskPartPath(diskPath, s.number) : '';
          const ls = byPath.get(partPath) || {};
          const mps = Array.isArray(ls.mountpoints) ? ls.mountpoints : ls.mountpoint ? [ls.mountpoint] : [];
          return {
            kind: 'part',
            diskPath,
            path: partPath || ls.path || '',
            name: ls.name || partPath.split('/').pop() || `p${s.number}`,
            number: s.number,
            start_bytes: Number(s.start_bytes || 0),
            end_bytes: Number(s.end_bytes || 0),
            size_bytes: Number(s.size_bytes || ls.size_bytes || 0),
            fstype: ls.fstype || s.fs || '',
            label: ls.label || s.name || '',
            uuid: ls.uuid || '',
            mountpoints: mps,
            protected: Boolean(ls.protected) || mps.some(isProtectedMp),
            readonly: Boolean(ls.readonly),
            parttypename: ls.parttypename || '',
            fsavail: ls.fsavail || null,
            fsuse_pct: ls.fsuse_pct || null,
            flags: Array.isArray(s.flags) ? s.flags : [],
          };
        }),
      };
    }

    // Fallback: build segments directly from lsblk / Windows Get-Partition
    const segs = kids.map((k) => {
      const mps = Array.isArray(k.mountpoints) ? k.mountpoints : k.mountpoint ? [k.mountpoint] : [];
      return {
        kind: 'part',
        diskPath,
        path: k.path || '',
        name: k.name || k.path?.split('/').pop() || 'part',
        number: null,
        start_bytes: Number(k.start_bytes || 0),
        end_bytes: 0,
        size_bytes: Number(k.size_bytes ?? k.size ?? 0),
        fstype: k.fstype || '',
        label: k.label || '',
        uuid: k.uuid || '',
        mountpoints: mps,
        protected: Boolean(k.protected) || mps.some(isProtectedMp),
        readonly: Boolean(k.readonly),
        parttypename: k.parttypename || '',
        fsavail: k.fsavail || null,
        fsuse_pct: k.fsuse_pct || null,
        flags: [],
      };
    });
    const usedBytes = segs.reduce((acc, s) => acc + s.size_bytes, 0);
    const totalBytes = Math.max(Number(disk.size_bytes || 0), usedBytes);
    if (totalBytes > usedBytes + 16 * 1024 * 1024) {
      segs.push({
        kind: 'free',
        diskPath,
        path: `${diskPath}:free:tail`,
        name: 'Unallocated (estimated)',
        number: null,
        start_bytes: 0,
        end_bytes: 0,
        size_bytes: totalBytes - usedBytes,
        fstype: 'free',
        label: '',
        uuid: '',
        mountpoints: [],
        protected: false,
        flags: [],
        estimated: true,
      });
    }
    return { source: cached?.source || 'lsblk', pttype: disk.pttype || '', totalBytes, segments: segs };
  };

  const visualPercents = (segs) => {
    const total = segs.reduce((a, s) => a + Math.max(0, s.size_bytes), 0) || 1;
    const minPct = segs.length > 10 ? 3.5 : 5;
    const raw = segs.map((s) => Math.max(minPct, (Math.max(0, s.size_bytes) / total) * 100));
    const sum = raw.reduce((a, b) => a + b, 0) || 1;
    return raw.map((p) => (p / sum) * 100);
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
      : c.mountpoint ? [c.mountpoint] : [];
    const fs = String(c.fstype || '').trim();
    const isSwap = fs.toLowerCase() === 'swap';
    const hasKids = Array.isArray(c.children) && c.children.length > 0;
    let statusBadge = '<span class="badge">Unused</span>';
    if (isSwap) statusBadge = `<span class="badge">${mps.length ? `Swap · ${esc(mps.join(', '))}` : 'Swap'}</span>`;
    else if (mps.length) statusBadge = `<span class="badge ok">Mounted &rarr; ${esc(mps.join(', '))}</span>`;
    else if (c.unmounted) statusBadge = '<span class="badge warn">Unmounted</span>';
    else if (hasKids) statusBadge = `<span class="badge">${c.children.length} child${c.children.length === 1 ? '' : 'ren'}</span>`;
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
    return rowHtml + (hasKids ? c.children.map((kid) => renderTreeChild(kid, depth + 1)).join('') : '');
  };

  async function ensureLayout(diskPath) {
    if (!diskPath || !isWholeBlockDev(diskPath) || !lastData?.helper_available) return;
    if (layoutCache.get(diskPath)?.loading) return;
    layoutCache.set(diskPath, { loading: true, data: layoutCache.get(diskPath)?.data || null });
    try {
      const res = await ctx.apiFetch(`/api/m/storage/layout?device=${encodeURIComponent(diskPath)}`);
      if (disposed) return;
      layoutCache.set(diskPath, { loading: false, data: res });
      if (activeTab === 'partitions') render();
    } catch {
      if (!disposed) layoutCache.set(diskPath, { loading: false, data: null });
    }
  }

  async function postAction(endpoint, payload, okMsg) {
    if (busy) return;
    busy = true;
    notice = null;
    render();
    try {
      await ctx.apiFetch(`/api/m/storage${endpoint}`, {
        method: 'POST',
        body: JSON.stringify(payload),
      });
      if (disposed) return;
      modal = null;
      notice = { kind: 'ok', msg: okMsg };
      selectedSeg = null;
      layoutCache.clear();
      await load();
    } catch (e) {
      if (!disposed) {
        if (modal) modal.error = e.message || 'Operation failed';
        else notice = { kind: 'err', msg: e.message || 'Operation failed' };
      }
    } finally {
      if (!disposed) {
        busy = false;
        render();
      }
    }
  }

  const renderInspector = (isLinux, helperOk) => {
    if (!selectedSeg) return '';
    const s = selectedSeg;
    const isFree = s.kind === 'free';
    const isMounted = s.mountpoints && s.mountpoints.length > 0;
    const isSwap = String(s.fstype || '').toLowerCase().includes('swap');
    const isRealPart = !isFree && /^\/dev\/(sd[a-z]+\d+|vd[a-z]+\d+|xvd[a-z]+\d+|nvme\d+n\d+p\d+|mmcblk\d+p\d+)$/.test(s.path);
    const canManage = isLinux && helperOk && isAdmin;
    const lockReason = !isLinux
      ? 'Read-only on Windows (use diskmgmt.msc).'
      : !isAdmin
        ? 'Admin role required for storage actions.'
        : !helperOk
          ? 'Privileged helper socket is offline.'
          : '';
    const fstabEntry = !isFree ? findFstabMatch(s) : null;
    const defaultMount = `/mnt/${slugForPart(s)}`;

    const row = (label, val) =>
      val ? `<div style="display:flex;justify-content:space-between;gap:10px;padding:4px 0;border-bottom:1px solid var(--border);font-size:12px;"><span style="color:var(--text-muted);">${label}</span><span class="mono" style="text-align:right;word-break:break-all;">${val}</span></div>` : '';

    let actionsHtml = '';
    if (isFree) {
      const canCreate = canManage && !s.estimated && s.end_bytes > s.start_bytes + 2 * 1024 * 1024;
      actionsHtml = `
        <div style="margin-top:12px;">
          <p style="font-size:12px;color:var(--text-muted);margin:0 0 10px;">
            ${s.estimated
              ? 'Estimated trailing space (connect privileged helper with parted installed to probe exact byte boundaries).'
              : 'Exact unallocated gap reported by parted. Creating a partition leaves existing data untouched.'}
          </p>
          <button type="button" class="btn primary sm" data-open-create ${!canCreate || busy ? 'disabled' : ''}>+ Create Partition…</button>
          ${lockReason ? `<div style="font-size:11px;color:var(--text-dim);margin-top:6px;">${esc(lockReason)}</div>` : ''}
        </div>`;
    } else {
      const mountForm = !isMounted && !isSwap && s.fstype && isRealPart
        ? `<div style="margin-top:12px;padding-top:10px;border-top:1px solid var(--border);">
            <div style="font-size:11px;color:var(--text-muted);text-transform:uppercase;margin-bottom:6px;">Mount Partition</div>
            <div style="display:flex;gap:6px;">
              <input class="input mono" data-mount-target value="${esc(defaultMount)}" placeholder="/mnt/data" ${!canManage || busy ? 'disabled' : ''} />
              <button type="button" class="btn primary sm" data-do-mount ${!canManage || busy ? 'disabled' : ''}>Mount</button>
            </div>
            <div style="font-size:10.5px;color:var(--text-dim);margin-top:4px;">Allowed targets: /mnt/…, /media/…, /srv/…</div>
          </div>`
        : '';

      const unmountBox = isMounted && !s.protected
        ? `<div style="margin-top:12px;padding-top:10px;border-top:1px solid var(--border);">
            <div style="font-size:11px;color:var(--text-muted);text-transform:uppercase;margin-bottom:6px;">Unmount</div>
            <button type="button" class="btn sm" data-do-unmount="${esc(s.mountpoints[0])}" ${!canManage || busy ? 'disabled' : ''}>Unmount ${esc(s.mountpoints[0])}</button>
          </div>`
        : '';

      const fstabBox = isRealPart && s.uuid && !s.protected && !isSwap
        ? `<div style="margin-top:12px;padding-top:10px;border-top:1px solid var(--border);">
            <div style="font-size:11px;color:var(--text-muted);text-transform:uppercase;margin-bottom:6px;">Persistent Mount (/etc/fstab)</div>
            ${fstabEntry
              ? `<div style="font-size:11.5px;margin-bottom:6px;" class="mono">Mounted at <strong>${esc(fstabEntry.target)}</strong> (${esc(fstabEntry.options)})</div>
                 <button type="button" class="btn sm danger" data-do-fstab-rm="${esc(s.uuid)}" ${!canManage || busy ? 'disabled' : ''}>Remove from fstab</button>`
              : `<div style="display:flex;flex-direction:column;gap:6px;">
                   <input class="input mono" data-fstab-target value="${esc(s.mountpoints[0] || defaultMount)}" placeholder="/mnt/data" ${!canManage || busy ? 'disabled' : ''} />
                   <input class="input mono" data-fstab-opts value="defaults,nofail,noatime" placeholder="defaults,nofail,noatime" ${!canManage || busy ? 'disabled' : ''} />
                   <button type="button" class="btn sm" data-do-fstab-add ${!canManage || busy ? 'disabled' : ''}>Add to /etc/fstab (w/ verify)</button>
                 </div>`}
          </div>`
        : '';

      const labelBox = isRealPart && !isMounted && s.fstype
        ? `<div style="margin-top:12px;padding-top:10px;border-top:1px solid var(--border);">
            <div style="font-size:11px;color:var(--text-muted);text-transform:uppercase;margin-bottom:6px;">Filesystem Label</div>
            <div style="display:flex;gap:6px;">
              <input class="input mono" data-new-label value="${esc(s.label || '')}" placeholder="e.g. Media" ${!canManage || busy ? 'disabled' : ''} />
              <button type="button" class="btn sm" data-do-label ${!canManage || busy ? 'disabled' : ''}>Set</button>
            </div>
          </div>`
        : '';

      const dangerLocked = !canManage || busy || isMounted || s.protected || !isRealPart;
      const dangerWhy = s.protected
        ? 'Protected OS partition — Format & Delete are hard-blocked.'
        : isMounted
          ? 'Unmount this partition first before formatting or deleting.'
          : !isRealPart
            ? 'Not a numbered physical partition.'
            : lockReason;

      const dangerBox = `<div style="margin-top:14px;padding-top:10px;border-top:1px solid var(--border);">
        <div style="font-size:11px;color:var(--err, #e05d5d);text-transform:uppercase;margin-bottom:6px;font-weight:600;">Danger Zone</div>
        <div style="display:flex;gap:8px;flex-wrap:wrap;">
          <button type="button" class="btn danger sm" data-open-format ${dangerLocked ? 'disabled' : ''}>Format…</button>
          <button type="button" class="btn danger sm" data-open-delete ${dangerLocked ? 'disabled' : ''}>Delete Partition…</button>
        </div>
        ${dangerWhy ? `<div style="font-size:11px;color:var(--text-dim);margin-top:6px;">${esc(dangerWhy)}</div>` : ''}
      </div>`;

      actionsHtml = mountForm + unmountBox + fstabBox + labelBox + dangerBox;
    }

    return `<aside data-part-aside class="card" style="position:sticky;top:12px;min-width:0;">
      <div class="card-head">
        <span class="card-label">${isFree ? 'Unallocated Space' : 'Partition Inspector'}</span>
        <button type="button" class="btn sm ghost" data-close-aside aria-label="Close inspector">&times;</button>
      </div>
      <div style="display:flex;align-items:center;gap:8px;flex-wrap:wrap;margin-bottom:8px;">
        <strong class="mono" style="font-size:14px;">${esc(isFree ? s.name : s.path || s.name)}</strong>
        ${s.protected ? '<span class="badge err">Protected OS</span>' : ''}
        ${!isFree && isMounted ? '<span class="badge ok">Mounted</span>' : ''}
        ${!isFree && !isMounted && !isSwap ? '<span class="badge warn">Unmounted</span>' : ''}
      </div>
      <div>
        ${row('Disk', esc(s.diskPath))}
        ${!isFree ? row('Filesystem', esc(s.fstype || 'unformatted')) : ''}
        ${!isFree && s.label ? row('Label', esc(s.label)) : ''}
        ${row('Size', ctx.fmtBytes(s.size_bytes))}
        ${s.fsavail ? row('Available', `${ctx.fmtBytes(s.fsavail)}${s.fsuse_pct ? ` (${esc(s.fsuse_pct)} used)` : ''}`) : ''}
        ${!isFree && s.mountpoints?.length ? row('Mountpoint', esc(s.mountpoints.join(', '))) : ''}
        ${!isFree && s.uuid ? row('UUID', esc(s.uuid)) : ''}
        ${s.parttypename ? row('Type', esc(s.parttypename)) : ''}
        ${s.flags?.length ? row('Flags', esc(s.flags.join(', '))) : ''}
        ${s.start_bytes ? row('Start', `${ctx.fmtBytes(s.start_bytes)}`) : ''}
        ${s.end_bytes ? row('End', `${ctx.fmtBytes(s.end_bytes)}`) : ''}
      </div>
      ${actionsHtml}
    </aside>`;
  };

  const renderModal = () => {
    if (!modal) return '';
    const s = modal.seg;
    const expected = String(s.path || '').split('/').pop() || s.name;
    const match = modal.confirmText === expected;

    if (modal.kind === 'create') {
      const mib = 1024 * 1024;
      const maxMiB = Math.max(2, Math.floor((s.end_bytes - s.start_bytes) / mib));
      return `<div data-modal-backdrop style="position:fixed;inset:0;z-index:200;background:rgba(0,0,0,0.6);display:flex;align-items:center;justify-content:center;padding:16px;">
        <div class="card" role="dialog" aria-modal="true" style="width:100%;max-width:440px;padding:18px;">
          <div class="card-head" style="margin-bottom:10px;">
            <span class="card-label">Create Partition on ${esc(s.diskPath)}</span>
            <button type="button" class="btn sm ghost" data-modal-cancel>&times;</button>
          </div>
          <div style="font-size:12px;color:var(--text-muted);margin-bottom:12px;">
            Unallocated range: <span class="mono">${ctx.fmtBytes(s.size_bytes)}</span> (${maxMiB.toLocaleString()} MiB max). Aligned to 1 MiB boundaries.
          </div>
          ${modal.error ? `<div class="alert err" style="margin-bottom:10px;">${esc(modal.error)}</div>` : ''}
          <div style="display:flex;flex-direction:column;gap:10px;">
            <div>
              <label style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:4px;">Size (MiB)</label>
              <input type="number" min="2" max="${maxMiB}" class="input mono" data-modal-size value="${esc(modal.sizeMiB)}" />
            </div>
            <div>
              <label style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:4px;">Partition Type Hint</label>
              <select class="select" data-modal-fs>
                <option value="ext4" ${modal.fsType === 'ext4' ? 'selected' : ''}>ext4 (Linux)</option>
                <option value="btrfs" ${modal.fsType === 'btrfs' ? 'selected' : ''}>btrfs</option>
                <option value="xfs" ${modal.fsType === 'xfs' ? 'selected' : ''}>xfs</option>
                <option value="exfat" ${modal.fsType === 'exfat' ? 'selected' : ''}>exfat / FAT</option>
                <option value="vfat" ${modal.fsType === 'vfat' ? 'selected' : ''}>vfat (FAT32)</option>
                <option value="swap" ${modal.fsType === 'swap' ? 'selected' : ''}>linux-swap</option>
              </select>
            </div>
            <div style="font-size:11px;color:var(--text-dim);">Creates the partition entry only. Use <strong>Format…</strong> afterward to initialize the filesystem.</div>
            <div style="display:flex;gap:8px;justify-content:flex-end;margin-top:4px;">
              <button type="button" class="btn sm" data-modal-cancel>Cancel</button>
              <button type="button" class="btn primary sm" data-modal-confirm-create ${busy ? 'disabled' : ''}>${busy ? 'Creating…' : 'Create Partition'}</button>
            </div>
          </div>
        </div>
      </div>`;
    }

    const isFormat = modal.kind === 'format';
    return `<div data-modal-backdrop style="position:fixed;inset:0;z-index:200;background:rgba(0,0,0,0.65);display:flex;align-items:center;justify-content:center;padding:16px;">
      <div class="card" role="dialog" aria-modal="true" style="width:100%;max-width:460px;padding:18px;border:1px solid var(--err, #e05d5d);">
        <div class="card-head" style="margin-bottom:10px;">
          <span class="card-label" style="color:var(--err, #e05d5d);">${isFormat ? 'Format Partition (Destructive)' : 'Delete Partition (Destructive)'}</span>
          <button type="button" class="btn sm ghost" data-modal-cancel>&times;</button>
        </div>
        <div class="alert err" style="margin-bottom:12px;font-size:12px;">
          All data on <strong class="mono">${esc(s.path)}</strong>${s.label ? ` (${esc(s.label)})` : ''} — <span class="mono">${ctx.fmtBytes(s.size_bytes)}</span> — will be permanently destroyed.
        </div>
        ${modal.error ? `<div class="alert err" style="margin-bottom:10px;">${esc(modal.error)}</div>` : ''}
        <div style="display:flex;flex-direction:column;gap:10px;">
          ${isFormat ? `
            <div>
              <label style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:4px;">New Filesystem</label>
              <select class="select" data-modal-fs>
                <option value="ext4" ${modal.fsType === 'ext4' ? 'selected' : ''}>ext4</option>
                <option value="btrfs" ${modal.fsType === 'btrfs' ? 'selected' : ''}>btrfs</option>
                <option value="xfs" ${modal.fsType === 'xfs' ? 'selected' : ''}>xfs</option>
                <option value="exfat" ${modal.fsType === 'exfat' ? 'selected' : ''}>exfat</option>
                <option value="vfat" ${modal.fsType === 'vfat' ? 'selected' : ''}>vfat (FAT32)</option>
                <option value="swap" ${modal.fsType === 'swap' ? 'selected' : ''}>swap</option>
              </select>
            </div>
            <div>
              <label style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:4px;">Optional Label</label>
              <input class="input mono" data-modal-label value="${esc(modal.label)}" placeholder="Optional" />
            </div>` : ''}
          <div>
            <label style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:4px;">Type <strong class="mono" style="color:var(--text);">${esc(expected)}</strong> to confirm</label>
            <input class="input mono" data-modal-confirm-input value="${esc(modal.confirmText)}" placeholder="${esc(expected)}" autocomplete="off" />
          </div>
          <div style="display:flex;gap:8px;justify-content:flex-end;margin-top:4px;">
            <button type="button" class="btn sm" data-modal-cancel>Cancel</button>
            <button type="button" class="btn danger sm" data-modal-submit ${!match || busy ? 'disabled' : ''}>${busy ? 'Working…' : isFormat ? 'Format Now' : 'Delete Partition'}</button>
          </div>
        </div>
      </div>
    </div>`;
  };

  const renderPartitionsTab = (devs, isLinux, helperOk) => {
    const physicalDisks = devs.filter((d) => d.dev_type === 'disk' || Array.isArray(d.children) && d.children.length);
    if (!physicalDisks.length) {
      return '<div class="card"><div class="empty">No physical disks reported.</div></div>';
    }
    if (!selectedDiskPath || !physicalDisks.some((d) => String(d.path || d.name) === selectedDiskPath)) {
      selectedDiskPath = String(physicalDisks[0].path || physicalDisks[0].name || '');
    }
    const activeDisk = physicalDisks.find((d) => String(d.path || d.name) === selectedDiskPath) || physicalDisks[0];
    if (isLinux && helperOk && isWholeBlockDev(activeDisk.path) && !layoutCache.has(activeDisk.path)) {
      ensureLayout(activeDisk.path);
    }

    const diskPills = physicalDisks
      .map((d) => {
        const dp = String(d.path || d.name || '');
        const act = dp === selectedDiskPath;
        const sizeBytes = Number(d.size_bytes ?? d.Size ?? d.size ?? 0);
        return `<button type="button" class="btn sm ${act ? 'primary' : ''}" data-sel-disk="${esc(dp)}" style="display:inline-flex;align-items:center;gap:6px;">
          <span class="mono">${esc(dp)}</span>
          <span style="opacity:0.8;font-size:11px;">${ctx.fmtBytes(sizeBytes)}</span>
        </button>`;
      })
      .join('');

    const layout = buildDiskSegments(activeDisk);
    const pcts = visualPercents(layout.segments);
    const legendSet = new Map();
    const barsHtml = layout.segments
      .map((s, idx) => {
        const isFree = s.kind === 'free';
        const st = fsStyle(s.fstype, isFree);
        legendSet.set(isFree ? 'free' : st.label, st);
        const isSel = selectedSeg && selectedSeg.path === s.path;
        const w = pcts[idx] || 10;
        const topLine = isFree ? 'unalloc' : s.label || s.name;
        const subLine = `${ctx.fmtBytes(s.size_bytes)}${!isFree && s.fstype ? ` · ${s.fstype}` : ''}`;
        return `<button type="button" data-seg-idx="${idx}" title="${esc(`${s.path || s.name} · ${s.fstype || 'unallocated'} · ${ctx.fmtBytes(s.size_bytes)}${s.mountpoints?.length ? ` -> ${s.mountpoints.join(', ')}` : ''}`)}"
          style="flex:0 0 ${w.toFixed(3)}%;min-width:34px;height:66px;box-sizing:border-box;padding:6px 7px;margin:0;cursor:pointer;text-align:left;overflow:hidden;border-radius:6px;display:flex;flex-direction:column;justify-content:center;gap:2px;color:${isFree ? 'var(--text-muted)' : '#f4f7fa'};background:${isFree ? 'repeating-linear-gradient(45deg,transparent,transparent 6px,rgba(128,128,128,0.12) 6px,rgba(128,128,128,0.12) 12px)' : st.bg};border:${isSel ? '2px solid var(--accent, #e07a3f)' : `1.5px solid ${st.border}`};box-shadow:${isSel ? '0 0 0 2px rgba(224,122,63,0.28)' : 'none'};">
          <span class="mono" style="font-size:11px;font-weight:700;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">${esc(topLine)}</span>
          <span class="mono" style="font-size:10px;opacity:0.88;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">${esc(subLine)}</span>
          ${s.protected ? '<span style="font-size:9px;font-weight:700;text-transform:uppercase;color:#ffd9d9;">OS</span>' : s.mountpoints?.length ? `<span class="mono" style="font-size:9.5px;opacity:0.85;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">${esc(s.mountpoints[0])}</span>` : ''}
        </button>`;
      })
      .join('');

    const legendHtml = Array.from(legendSet.entries())
      .map(([lbl, st]) => `<span style="display:inline-flex;align-items:center;gap:5px;font-size:11px;color:var(--text-muted);"><span style="width:10px;height:10px;border-radius:2px;display:inline-block;background:${lbl === 'free' ? 'repeating-linear-gradient(45deg,transparent,transparent 2px,rgba(128,128,128,0.35) 2px,rgba(128,128,128,0.35) 4px)' : st.bg};border:1px solid ${st.border};"></span>${esc(lbl)}</span>`)
      .join('');

    const tableRows = layout.segments
      .map((s, idx) => {
        const isFree = s.kind === 'free';
        const isSel = selectedSeg && selectedSeg.path === s.path;
        return `<tr data-seg-idx="${idx}" style="cursor:pointer;${isSel ? 'background:var(--accent-soft, rgba(224,122,63,0.12));' : ''}">
          <td class="mono" style="font-weight:${isFree ? '400' : '600'};color:${isFree ? 'var(--text-muted)' : 'var(--text)'};">${esc(isFree ? 'unallocated' : s.path || s.name)}</td>
          <td>${isFree ? '<span class="badge">free</span>' : s.fstype ? `<span class="badge info">${esc(s.fstype)}</span>` : '<span class="badge">unformatted</span>'}</td>
          <td>${esc(s.label || '—')}</td>
          <td class="mono">${ctx.fmtBytes(s.size_bytes)}</td>
          <td class="mono" style="color:var(--text-muted);">${s.mountpoints?.length ? esc(s.mountpoints.join(', ')) : '—'}</td>
          <td>${s.protected ? '<span class="badge err">Protected</span>' : isFree ? '<span class="badge">Unallocated</span>' : s.mountpoints?.length ? '<span class="badge ok">Mounted</span>' : '<span class="badge warn">Unmounted</span>'}</td>
        </tr>`;
      })
      .join('');

    const diskMeta = fmtBus(activeDisk.bus, activeDisk.rotational, activeDisk.MediaType);
    const leftCard = `<div class="card" style="min-width:0;">
      <div class="card-head" style="flex-wrap:wrap;gap:8px;">
        <div>
          <span class="card-label">${esc(activeDisk.FriendlyName || activeDisk.model || activeDisk.name || 'Disk')}</span>
          <div style="font-size:11.5px;color:var(--text-muted);margin-top:2px;" class="mono">
            ${esc(activeDisk.path)} · ${ctx.fmtBytes(layout.totalBytes)}${layout.pttype ? ` · ${esc(layout.pttype.toUpperCase())}` : ''}${diskMeta ? ` · ${esc(diskMeta)}` : ''}
          </div>
        </div>
        <span class="badge mono">${esc(layout.source)}</span>
      </div>
      <div style="display:flex;gap:4px;align-items:stretch;width:100%;margin-bottom:10px;overflow-x:auto;padding-bottom:2px;">
        ${barsHtml || '<div class="empty">No partitions or unallocated space reported.</div>'}
      </div>
      <div style="display:flex;gap:12px;flex-wrap:wrap;margin-bottom:12px;">${legendHtml}</div>
      <div class="table-wrap" data-parts-scroll>
        <table>
          <thead><tr><th>Partition</th><th>FS</th><th>Label</th><th>Size</th><th>Mountpoint</th><th>State</th></tr></thead>
          <tbody>${tableRows}</tbody>
        </table>
      </div>
    </div>`;

    return `
      <style>@media (max-width: 980px) { .fh-part-split { grid-template-columns: minmax(0, 1fr) !important; } }</style>
      <div style="display:flex;gap:6px;flex-wrap:wrap;margin-bottom:10px;">${diskPills}</div>
      <div class="fh-part-split" style="display:grid;gap:12px;grid-template-columns:${selectedSeg ? 'minmax(0,1fr) 360px' : 'minmax(0,1fr)'};align-items:start;">
        ${leftCard}
        ${renderInspector(isLinux, helperOk)}
      </div>
      ${renderModal()}
    `;
  };

  const render = () => {
    if (disposed || !lastData) return;
    const prevTableScroll = container.querySelector('[data-parts-scroll]')?.scrollTop || 0;
    const data = lastData;
    const isLinux = data.source !== 'windows-storage';
    const helperOk = Boolean(data.helper_available);
    const allVols = Array.isArray(data.volumes) ? data.volumes : [];
    const realVols = allVols.filter((v) => !isVirtualMount(v));
    const virtualVols = allVols.filter((v) => isVirtualMount(v));
    const unmounted = Array.isArray(data.unmounted) ? data.unmounted : [];
    const devs = Array.isArray(data.devices) ? data.devices : [];
    const copyCmds = [];

    let tabHtml = '';
    if (activeTab === 'partitions') {
      tabHtml = renderPartitionsTab(devs, isLinux, helperOk);
    } else if (activeTab === 'health') {
      tabHtml = renderHealthTab(devs, isLinux, helperOk);
    } else {
      const unmountedRows = unmounted.map((u) => {
        const parentBus = [u.parent_disk || '', fmtBus(u.bus, u.rotational, null)].filter(Boolean).join(' · ') || '—';
        const cmd = suggestedMountCmd(u);
        let cmdHtml = '';
        if (cmd) {
          const idx = copyCmds.push(cmd) - 1;
          cmdHtml = `<div style="display:flex;align-items:center;gap:8px;margin-top:4px;flex-wrap:wrap;">
            <code class="mono" style="font-size:11px;color:var(--text-dim);background:var(--surface-elev);border:1px solid var(--border);border-radius:4px;padding:2px 6px;">${esc(cmd)}</code>
            <button type="button" class="btn sm ghost" data-copy-idx="${idx}" style="font-size:11px;padding:2px 6px;">Copy</button>
          </div>`;
        } else if (!isLinux) {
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
          <td>
            ${isLinux && u.parent_disk ? `<button type="button" class="btn sm" data-manage-part="${esc(u.path)}" data-manage-disk="${esc(u.parent_disk)}">Manage &rarr;</button>` : '<span class="badge warn">Unmounted</span>'}
          </td>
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
            const directMps = Array.isArray(d.mountpoints) && d.mountpoints.length ? d.mountpoints : d.mountpoint ? [d.mountpoint] : [];
            let bodyHtml = '';
            if (expanded) {
              if (children.length) bodyHtml = children.map((c) => renderTreeChild(c, 0)).join('');
              else if (directMps.length) bodyHtml = `<div style="padding:7px 12px 7px 18px;border-top:1px solid var(--border);font-size:12px;display:flex;justify-content:space-between;align-items:center;gap:8px;"><span class="mono" style="color:var(--text-muted);">${esc(d.fstype || 'raw disk')}</span><span class="badge ok">Mounted &rarr; ${esc(directMps.join(', '))}</span></div>`;
              else if (d.unmounted) bodyHtml = `<div style="padding:7px 12px 7px 18px;border-top:1px solid var(--border);font-size:12px;display:flex;justify-content:space-between;align-items:center;gap:8px;"><span class="mono" style="color:var(--text-muted);">${esc(d.fstype || 'raw disk')}${d.label ? ` · ${esc(d.label)}` : ''}</span><span class="badge warn">Unmounted</span></div>`;
              else bodyHtml = `<div style="padding:7px 12px 7px 18px;border-top:1px solid var(--border);font-size:12px;color:var(--text-dim);">No partitions reported.</div>`;
            }
            return `<div style="border:1px solid var(--border);border-radius:var(--radius-sm);background:var(--surface);overflow:hidden;">
              <button type="button" data-disk-toggle="${esc(diskKey)}" aria-expanded="${expanded ? 'true' : 'false'}" style="border:0;margin:0;color:var(--text);font:inherit;text-align:left;box-sizing:border-box;width:100%;display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;padding:9px 12px;background:var(--surface-elev);cursor:pointer;">
                <span style="display:inline-flex;align-items:center;gap:8px;flex-wrap:wrap;min-width:0;">
                  <span class="mono" style="color:var(--text-muted);width:12px;display:inline-block;">${expanded ? '&#9662;' : '&#9656;'}</span>
                  <strong style="font-size:13px;">${esc(title)}</strong>
                  ${pathLabel && pathLabel !== title ? `<span class="mono" style="font-size:11.5px;color:var(--text-muted);">${esc(pathLabel)}</span>` : ''}
                  ${meta ? `<span class="badge">${esc(meta)}</span>` : ''}
                </span>
                <span style="display:inline-flex;align-items:center;gap:8px;flex-wrap:wrap;">
                  <span class="mono" style="font-size:12px;color:var(--text-muted);">${ctx.fmtBytes(sizeBytes)}</span>
                  ${children.length ? `<span class="badge mono">${children.length} part${children.length === 1 ? '' : 's'}</span>` : ''}
                  ${unmountedKids > 0 ? `<span class="badge warn mono">${unmountedKids} unmounted</span>` : ''}
                  ${statusText ? `<span class="badge ${statusOk ? 'ok' : ''}">${esc(statusText)}</span>` : ''}
                  ${pathLabel ? `<span class="badge" data-jump-health="${esc(pathLabel)}" style="cursor:pointer;" title="Inspect SMART & drive health">Health</span>` : ''}
                </span>
              </button>
              ${bodyHtml}
            </div>`;
          }).join('')
        : '<div class="empty">No physical disks reported.</div>';

      tabHtml = `
        <div class="card" style="margin-bottom:12px;">
          <div class="card-head"><span class="card-label">Volumes &amp; Mounts</span><span class="badge mono">${realVols.length}</span></div>
          <div style="display:flex;flex-direction:column;gap:10px;">
            ${realVols.length ? realVols.map((v) => renderVolumeRow(v, false)).join('') : '<div class="empty">No physical volumes mounted.</div>'}
          </div>
          ${virtualVols.length ? `
            <div style="margin-top:12px;padding-top:10px;border-top:1px solid var(--border);">
              <button type="button" class="btn sm ghost" data-toggle-virtual aria-expanded="${showVirtual ? 'true' : 'false'}">
                ${showVirtual ? 'Hide' : 'Show'} virtual/tmpfs mounts (${virtualVols.length})
              </button>
              ${showVirtual ? `<div style="display:flex;flex-direction:column;gap:10px;margin-top:10px;">${virtualVols.map((v) => renderVolumeRow(v, true)).join('')}</div>` : ''}
            </div>` : ''}
        </div>
        <div class="card" style="margin-bottom:12px;${unmounted.length ? 'border-left:3px solid var(--warn);' : ''}">
          <div class="card-head"><span class="card-label">Unmounted Partitions &amp; Drives</span><span class="badge ${unmounted.length ? 'warn' : ''} mono">${unmounted.length}</span></div>
          ${unmounted.length ? `<div class="table-wrap"><table><thead><tr><th>Device</th><th>Label</th><th>Filesystem</th><th>Size</th><th>Parent / Bus</th><th>Action</th></tr></thead><tbody>${unmountedRows}</tbody></table></div>` : '<div class="empty" style="padding:18px 16px;">All detected partitions are currently mounted.</div>'}
        </div>
        <div class="card" style="margin-bottom:12px;">
          <div class="card-head"><span class="card-label">Physical Disks &amp; Partition Tree</span><span class="badge mono">${devs.length}</span></div>
          <div style="display:flex;flex-direction:column;gap:8px;">${diskCards}</div>
        </div>
        ${data.fstab ? `<div class="card"><div class="card-head"><span class="card-label">/etc/fstab</span></div><pre class="mono" style="margin:0;font-size:12px;overflow-x:auto;color:var(--text-muted);">${esc(data.fstab)}</pre></div>` : ''}
      `;
    }

    container.innerHTML = `
      <div class="toolbar" style="flex-wrap:wrap;gap:8px;">
        <button type="button" class="btn sm ${activeTab === 'overview' ? 'primary' : ''}" data-tab="overview">Overview</button>
        <button type="button" class="btn sm ${activeTab === 'partitions' ? 'primary' : ''}" data-tab="partitions">Partitions</button>
        <button type="button" class="btn sm ${activeTab === 'health' ? 'primary' : ''}" data-tab="health">Health / SMART</button>
        <button type="button" class="btn sm" data-refresh>Refresh</button>
        <span class="badge mono">${realVols.length} mounted</span>
        ${unmounted.length ? `<span class="badge warn mono">${unmounted.length} unmounted</span>` : ''}
        <span class="badge ${helperOk ? 'ok' : ''} mono" style="margin-left:auto;">${helperOk ? 'helper connected' : isLinux ? 'read-only (helper offline)' : 'read-only (windows)'} · pid ${esc(data.pid)}</span>
      </div>
      ${notice ? `<div class="alert ${notice.kind === 'ok' ? 'ok' : 'err'}" style="margin-bottom:12px;display:flex;justify-content:space-between;align-items:center;gap:8px;"><span>${esc(notice.msg)}</span><button type="button" class="btn sm ghost" data-dismiss-notice>&times;</button></div>` : ''}
      ${tabHtml}
    `;

    const ps = container.querySelector('[data-parts-scroll]');
    if (ps) ps.scrollTop = prevTableScroll;

    container.querySelector('[data-refresh]')?.addEventListener('click', () => { layoutCache.clear(); smartCache.clear(); load(); });
    container.querySelector('[data-refresh-smart]')?.addEventListener('click', () => { if (selectedDiskPath) ensureSmart(selectedDiskPath, true); });
    container.querySelector('[data-toggle-serial]')?.addEventListener('click', () => { revealSerial = !revealSerial; render(); });
    container.querySelectorAll('[data-sel-health-disk]').forEach((btn) => {
      btn.addEventListener('click', () => {
        selectedDiskPath = btn.getAttribute('data-sel-health-disk') || '';
        pendingSelfTest = null;
        render();
      });
    });
    container.querySelectorAll('[data-jump-health]').forEach((el) => {
      el.addEventListener('click', (e) => {
        e.stopPropagation();
        selectedDiskPath = el.getAttribute('data-jump-health') || '';
        activeTab = 'health';
        render();
      });
    });
    container.querySelectorAll('[data-req-test]').forEach((btn) => {
      btn.addEventListener('click', () => { pendingSelfTest = btn.getAttribute('data-req-test'); render(); });
    });
    container.querySelector('[data-cancel-test]')?.addEventListener('click', () => { pendingSelfTest = null; render(); });
    container.querySelector('[data-confirm-test]')?.addEventListener('click', (e) => {
      const kind = e.currentTarget.getAttribute('data-confirm-test');
      if (kind && selectedDiskPath) startSelfTest(selectedDiskPath, kind);
    });
    container.querySelectorAll('[data-copy-hint]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const text = btn.getAttribute('data-copy-hint');
        if (!text) return;
        try {
          await navigator.clipboard.writeText(text);
          const prev = btn.textContent;
          btn.textContent = 'Copied';
          setTimeout(() => { if (!disposed) btn.textContent = prev; }, 1200);
        } catch {}
      });
    });
    container.querySelector('[data-dismiss-notice]')?.addEventListener('click', () => { notice = null; render(); });
    container.querySelectorAll('[data-tab]').forEach((btn) => {
      btn.addEventListener('click', () => {
        activeTab = btn.getAttribute('data-tab');
        render();
      });
    });
    container.querySelector('[data-toggle-virtual]')?.addEventListener('click', () => { showVirtual = !showVirtual; render(); });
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
        const cmd = copyCmds[Number(btn.getAttribute('data-copy-idx'))];
        if (!cmd) return;
        try {
          await navigator.clipboard.writeText(cmd);
          const prev = btn.textContent;
          btn.textContent = 'Copied';
          setTimeout(() => { if (!disposed) btn.textContent = prev; }, 1400);
        } catch {
          btn.textContent = 'Select code';
        }
      });
    });
    container.querySelectorAll('[data-manage-part]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const pPath = btn.getAttribute('data-manage-part');
        const dPath = btn.getAttribute('data-manage-disk');
        activeTab = 'partitions';
        if (dPath) selectedDiskPath = dPath;
        const disk = devs.find((d) => String(d.path) === dPath);
        if (disk) {
          const lay = buildDiskSegments(disk);
          selectedSeg = lay.segments.find((x) => x.path === pPath) || null;
        }
        render();
      });
    });

    // Partitions tab handlers
    container.querySelectorAll('[data-sel-disk]').forEach((btn) => {
      btn.addEventListener('click', () => {
        selectedDiskPath = btn.getAttribute('data-sel-disk') || '';
        selectedSeg = null;
        render();
      });
    });
    container.querySelectorAll('[data-seg-idx]').forEach((el) => {
      el.addEventListener('click', () => {
        const idx = Number(el.getAttribute('data-seg-idx'));
        const disk = devs.find((d) => String(d.path || d.name) === selectedDiskPath);
        if (!disk) return;
        const lay = buildDiskSegments(disk);
        selectedSeg = lay.segments[idx] || null;
        render();
      });
    });
    container.querySelector('[data-close-aside]')?.addEventListener('click', () => { selectedSeg = null; render(); });

    container.querySelector('[data-do-mount]')?.addEventListener('click', () => {
      const target = container.querySelector('[data-mount-target]')?.value?.trim() || '';
      if (!selectedSeg || !target) return;
      postAction('/mount', { device: selectedSeg.path, target }, `Mounted ${selectedSeg.path} at ${target}.`);
    });
    container.querySelector('[data-do-unmount]')?.addEventListener('click', (e) => {
      const target = e.currentTarget.getAttribute('data-do-unmount');
      if (!target) return;
      postAction('/unmount', { target }, `Unmounted ${target}.`);
    });
    container.querySelector('[data-do-fstab-add]')?.addEventListener('click', () => {
      const target = container.querySelector('[data-fstab-target]')?.value?.trim() || '';
      const options = container.querySelector('[data-fstab-opts]')?.value?.trim() || 'defaults,nofail,noatime';
      if (!selectedSeg || !target) return;
      postAction('/fstab/add', {
        uuid: selectedSeg.uuid,
        target,
        fs_type: selectedSeg.fstype || 'auto',
        options,
      }, `Added ${selectedSeg.path} -> ${target} to /etc/fstab (verified).`);
    });
    container.querySelector('[data-do-fstab-rm]')?.addEventListener('click', (e) => {
      const id = e.currentTarget.getAttribute('data-do-fstab-rm');
      if (!id) return;
      postAction('/fstab/remove', { uuid_or_target: id }, `Removed entry from /etc/fstab (verified).`);
    });
    container.querySelector('[data-do-label]')?.addEventListener('click', () => {
      const label = container.querySelector('[data-new-label]')?.value ?? '';
      if (!selectedSeg) return;
      postAction('/label', { device: selectedSeg.path, fs_type: selectedSeg.fstype, label }, `Updated label on ${selectedSeg.path}.`);
    });

    container.querySelector('[data-open-create]')?.addEventListener('click', () => {
      if (!selectedSeg) return;
      const maxMiB = Math.max(2, Math.floor((selectedSeg.end_bytes - selectedSeg.start_bytes) / (1024 * 1024)));
      modal = { kind: 'create', seg: selectedSeg, fsType: 'ext4', sizeMiB: String(maxMiB), error: '' };
      render();
    });
    container.querySelector('[data-open-format]')?.addEventListener('click', () => {
      if (!selectedSeg) return;
      modal = { kind: 'format', seg: selectedSeg, fsType: 'ext4', label: '', confirmText: '', error: '' };
      render();
    });
    container.querySelector('[data-open-delete]')?.addEventListener('click', () => {
      if (!selectedSeg) return;
      modal = { kind: 'delete', seg: selectedSeg, confirmText: '', error: '' };
      render();
    });

    // Modal handlers
    container.querySelectorAll('[data-modal-cancel]').forEach((b) => {
      b.addEventListener('click', () => { modal = null; render(); });
    });
    container.querySelector('[data-modal-fs]')?.addEventListener('change', (e) => {
      if (modal) modal.fsType = e.target.value;
    });
    container.querySelector('[data-modal-label]')?.addEventListener('input', (e) => {
      if (modal) modal.label = e.target.value;
    });
    container.querySelector('[data-modal-size]')?.addEventListener('input', (e) => {
      if (modal) modal.sizeMiB = e.target.value;
    });
    container.querySelector('[data-modal-confirm-input]')?.addEventListener('input', (e) => {
      if (!modal) return;
      modal.confirmText = e.target.value;
      const expected = String(modal.seg.path || '').split('/').pop() || modal.seg.name;
      const submitBtn = container.querySelector('[data-modal-submit]');
      if (submitBtn) submitBtn.disabled = modal.confirmText !== expected || busy;
    });
    container.querySelector('[data-modal-confirm-create]')?.addEventListener('click', () => {
      if (!modal) return;
      const mib = 1024 * 1024;
      const reqBytes = Math.max(2, Number(modal.sizeMiB || 0)) * mib;
      const startB = Number(modal.seg.start_bytes);
      const endB = Math.min(Number(modal.seg.end_bytes), startB + reqBytes);
      postAction('/partition/create', {
        disk: modal.seg.diskPath,
        start_bytes: startB,
        end_bytes: endB,
        fs_type: modal.fsType || null,
      }, `Created partition on ${modal.seg.diskPath}.`);
    });
    container.querySelector('[data-modal-submit]')?.addEventListener('click', () => {
      if (!modal) return;
      if (modal.kind === 'format') {
        postAction('/partition/format', {
          device: modal.seg.path,
          fs_type: modal.fsType,
          label: modal.label,
          confirm_name: modal.confirmText,
        }, `Formatted ${modal.seg.path} as ${modal.fsType}.`);
      } else {
        postAction('/partition/delete', {
          device: modal.seg.path,
          confirm_name: modal.confirmText,
        }, `Deleted partition ${modal.seg.path}.`);
      }
    });
  };

  const onKeyDown = (e) => {
    if (e.key === 'Escape') {
      if (modal) { modal = null; render(); }
      else if (selectedSeg) { selectedSeg = null; render(); }
    }
  };
  window.addEventListener('keydown', onKeyDown);

  async function load() {
    if (!lastData) container.innerHTML = '<div class="empty mono">Querying storage…</div>';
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
  return () => {
    disposed = true;
    window.removeEventListener('keydown', onKeyDown);
    container.innerHTML = '';
  };
}
