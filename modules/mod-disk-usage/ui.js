export function mount(container, ctx) {
  let disposed = false;
  let mounts = [];
  let scanData = null;
  let inputPath = '';
  let activeTab = 'treemap'; // 'treemap' | 'files' | 'types' | 'folders'
  let scanning = false;
  let errorMsg = '';
  let selectedTile = null;
  let hoverTile = null;
  let tileRects = [];
  let breadcrumbNodes = []; // stack of tree nodes for instant local drill-down
  let ro = null;
  let mo = null;

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');

  const fmtPct = (part, total) => {
    if (!total || total <= 0) return '0.0%';
    return `${Math.min(100, (part / total) * 100).toFixed(1)}%`;
  };

  const extPalette = (isDark) =>
    isDark
      ? {
          dir: ['#2d4a66', '#2c5b53', '#4d4166', '#5e4630', '#315461', '#543c4a'],
          video: '#c95c68',
          audio: '#8b6ad6',
          image: '#3da38d',
          archive: '#d99838',
          code: '#4b92e3',
          doc: '#5d8aa8',
          bin: '#c8723d',
          other: '#556173',
          omitted: '#363f4c',
          text: '#edf2f7',
          subtext: 'rgba(237,242,247,0.78)',
          stroke: 'rgba(12,14,17,0.85)',
          hover: '#ffffff',
          bg: '#12161c',
        }
      : {
          dir: ['#dbe8f5', '#d5ebe6', '#e4def2', '#f2e3d3', '#d7e9ee', '#f0dde6'],
          video: '#e8a2aa',
          audio: '#c4b1ef',
          image: '#8fd1c2',
          archive: '#efc67a',
          code: '#9ec4f0',
          doc: '#adc6d8',
          bin: '#ebb08a',
          other: '#c8d0da',
          omitted: '#dce1e8',
          text: '#161b22',
          subtext: 'rgba(22,27,34,0.72)',
          stroke: 'rgba(255,255,255,0.9)',
          hover: '#a84f1d',
          bg: '#f2f4f7',
        };

  const extCategory = (nameOrExt) => {
    const ext = String(nameOrExt || '').toLowerCase();
    const dot = ext.startsWith('.') ? ext : ext.includes('.') ? `.${ext.split('.').pop()}` : '';
    if (['.mp4', '.mkv', '.avi', '.mov', '.webm', '.wmv', '.m4v', '.ts'].includes(dot)) return 'video';
    if (['.mp3', '.flac', '.wav', '.ogg', '.m4a', '.aac', '.opus'].includes(dot)) return 'audio';
    if (['.jpg', '.jpeg', '.png', '.webp', '.gif', '.bmp', '.svg', '.raw', '.heic', '.tiff'].includes(dot)) return 'image';
    if (['.zip', '.tar', '.gz', '.xz', '.bz2', '.zst', '.7z', '.rar', '.iso', '.img', '.dmg'].includes(dot)) return 'archive';
    if (['.rs', '.js', '.ts', '.mjs', '.svelte', '.py', '.go', '.c', '.cpp', '.h', '.java', '.json', '.toml', '.yaml', '.yml', '.css', '.html', '.sh'].includes(dot)) return 'code';
    if (['.pdf', '.doc', '.docx', '.xls', '.xlsx', '.ppt', '.txt', '.md', '.csv', '.log'].includes(dot)) return 'doc';
    if (['.exe', '.dll', '.so', '.bin', '.deb', '.rpm', '.appimage', '.msi', '.wasm', '.jar', '.apk'].includes(dot)) return 'bin';
    return 'other';
  };

  const tileColor = (node, idx, pal) => {
    if (node.is_omitted) return pal.omitted;
    if (node.is_dir) return pal.dir[idx % pal.dir.length];
    return pal[extCategory(node.name)] || pal.other;
  };

  // Bruls-Huizing-van Wijk squarified treemap layout
  function squarifyLayout(items, x, y, w, h) {
    const out = [];
    const total = items.reduce((s, it) => s + it.weight, 0);
    if (total <= 0 || w <= 2 || h <= 2 || !items.length) return out;
    const area = w * h;
    const scaled = items
      .filter((it) => it.weight > 0)
      .map((it) => ({ ...it, area: (it.weight / total) * area }));

    let rx = x;
    let ry = y;
    let rw = w;
    let rh = h;
    let row = [];

    const worstRatio = (r, side) => {
      if (!r.length || side <= 0) return Infinity;
      let sum = 0;
      let maxA = 0;
      let minA = Infinity;
      for (const it of r) {
        sum += it.area;
        if (it.area > maxA) maxA = it.area;
        if (it.area < minA) minA = it.area;
      }
      const s2 = side * side;
      const sum2 = sum * sum;
      return Math.max((s2 * maxA) / sum2, sum2 / (s2 * minA));
    };

    const flushRow = () => {
      if (!row.length) return;
      const rowArea = row.reduce((s, it) => s + it.area, 0);
      const horiz = rw >= rh; // split vertical strip along short edge (rh)
      if (horiz) {
        const stripW = rh > 0 ? rowArea / rh : 0;
        let cy = ry;
        for (const it of row) {
          const ch = stripW > 0 ? it.area / stripW : 0;
          out.push({ node: it.node, idx: it.idx, x: rx, y: cy, w: stripW, h: ch });
          cy += ch;
        }
        rx += stripW;
        rw -= stripW;
      } else {
        const stripH = rw > 0 ? rowArea / rw : 0;
        let cx = rx;
        for (const it of row) {
          const cw = stripH > 0 ? it.area / stripH : 0;
          out.push({ node: it.node, idx: it.idx, x: cx, y: ry, w: cw, h: stripH });
          cx += cw;
        }
        ry += stripH;
        rh -= stripH;
      }
      row = [];
    };

    for (const item of scaled) {
      const side = Math.min(rw, rh);
      if (side <= 0) break;
      if (!row.length || worstRatio([...row, item], side) <= worstRatio(row, side)) {
        row.push(item);
      } else {
        flushRow();
        row.push(item);
      }
    }
    flushRow();
    return out;
  }

  function currentNode() {
    if (breadcrumbNodes.length) return breadcrumbNodes[breadcrumbNodes.length - 1];
    return scanData?.tree || null;
  }

  function drawTreemap() {
    const canvas = container.querySelector('[data-treemap-canvas]');
    if (!canvas) return;
    const parent = canvas.parentElement;
    const cssW = Math.max(240, parent?.clientWidth || 640);
    const cssH = Math.max(320, Math.min(540, Math.round(window.innerHeight * 0.56)));
    const dpr = Math.max(1, Math.min(3, window.devicePixelRatio || 1));
    canvas.width = Math.round(cssW * dpr);
    canvas.height = Math.round(cssH * dpr);
    canvas.style.width = `${cssW}px`;
    canvas.style.height = `${cssH}px`;

    const c = canvas.getContext('2d');
    if (!c) return;
    c.setTransform(dpr, 0, 0, dpr, 0, 0);

    const isDark = document.documentElement.dataset.theme !== 'light';
    const pal = extPalette(isDark);
    c.fillStyle = pal.bg;
    c.fillRect(0, 0, cssW, cssH);

    const root = currentNode();
    tileRects = [];
    if (!root) return;

    const kids = Array.isArray(root.children) ? [...root.children] : [];
    const items = kids.map((k, idx) => ({ node: k, idx, weight: Math.max(0, Number(k.disk_bytes || 0)) }));
    if (Number(root.omitted_bytes || 0) > 0) {
      items.push({
        node: {
          name: `(${root.omitted_count || 0} smaller items)`,
          path: root.path,
          is_dir: false,
          is_omitted: true,
          disk_bytes: Number(root.omitted_bytes),
          apparent_bytes: Number(root.omitted_bytes),
          files: 0,
          dirs: 0,
          children: [],
        },
        idx: items.length,
        weight: Number(root.omitted_bytes),
      });
    }

    const totalW = items.reduce((s, it) => s + it.weight, 0);
    if (totalW <= 0) {
      c.fillStyle = pal.subtext;
      c.font = '13px sans-serif';
      c.textAlign = 'center';
      c.fillText('This folder is empty or contains only zero-byte entries.', cssW / 2, cssH / 2);
      return;
    }

    const topLevel = squarifyLayout(items, 2, 2, cssW - 4, cssH - 4);
    for (const r of topLevel) {
      if (r.w < 1.5 || r.h < 1.5) continue;
      const fill = tileColor(r.node, r.idx, pal);
      c.fillStyle = fill;
      c.fillRect(r.x, r.y, r.w, r.h);

      // Draw one nested level inside larger folders for that unmistakable WizTree density.
      const subKids = r.node.is_dir && Array.isArray(r.node.children) ? r.node.children : [];
      if (subKids.length && r.w > 64 && r.h > 48) {
        const headerH = 18;
        const subItems = subKids.slice(0, 18).map((sk, sidx) => ({
          node: sk,
          idx: sidx + r.idx * 3,
          weight: Math.max(0, Number(sk.disk_bytes || 0)),
        }));
        const inner = squarifyLayout(subItems, r.x + 2, r.y + headerH, r.w - 4, r.h - headerH - 2);
        for (const sr of inner) {
          if (sr.w < 2 || sr.h < 2) continue;
          c.fillStyle = tileColor(sr.node, sr.idx, pal);
          c.fillRect(sr.x, sr.y, sr.w, sr.h);
          c.strokeStyle = pal.stroke;
          c.lineWidth = 0.8;
          c.strokeRect(sr.x, sr.y, sr.w, sr.h);
          if (sr.w > 46 && sr.h > 20) {
            c.save();
            c.beginPath();
            c.rect(sr.x + 3, sr.y + 2, sr.w - 6, sr.h - 4);
            c.clip();
            c.fillStyle = pal.text;
            c.font = '10.5px sans-serif';
            c.textBaseline = 'top';
            c.fillText(sr.node.name, sr.x + 4, sr.y + 3);
            c.restore();
          }
        }
      }

      c.strokeStyle = pal.stroke;
      c.lineWidth = 1.4;
      c.strokeRect(r.x, r.y, r.w, r.h);

      if (r.w > 48 && r.h > 20) {
        c.save();
        c.beginPath();
        c.rect(r.x + 4, r.y + 2, r.w - 8, subKids.length && r.w > 64 && r.h > 48 ? 16 : r.h - 4);
        c.clip();
        c.fillStyle = pal.text;
        c.font = r.node.is_dir ? '600 11.5px sans-serif' : '500 11px sans-serif';
        c.textBaseline = 'top';
        const prefix = r.node.is_dir ? '▸ ' : '';
        c.fillText(`${prefix}${r.node.name}`, r.x + 5, r.y + 3);
        if (!(subKids.length && r.w > 64 && r.h > 48) && r.h > 36 && r.w > 66) {
          c.fillStyle = pal.subtext;
          c.font = '10.5px monospace';
          c.fillText(
            `${ctx.fmtBytes(r.node.disk_bytes)} · ${fmtPct(r.node.disk_bytes, root.disk_bytes)}`,
            r.x + 5,
            r.y + 18,
          );
        }
        c.restore();
      }

      tileRects.push(r);
    }

    const active = hoverTile || selectedTile;
    if (active) {
      const match = tileRects.find((t) => t.node.path === active.path && t.node.name === active.name);
      if (match) {
        c.strokeStyle = pal.hover;
        c.lineWidth = 2.5;
        c.strokeRect(match.x + 1, match.y + 1, Math.max(0, match.w - 2), Math.max(0, match.h - 2));
      }
    }
  }

  function findTileAt(mx, my) {
    for (let i = tileRects.length - 1; i >= 0; i--) {
      const r = tileRects[i];
      if (mx >= r.x && mx <= r.x + r.w && my >= r.y && my <= r.y + r.h) return r;
    }
    return null;
  }

  function copyText(text, btn) {
    if (!text) return;
    navigator.clipboard?.writeText(text).then(() => {
      if (!btn || disposed) return;
      const prev = btn.textContent;
      btn.textContent = 'Copied';
      setTimeout(() => { if (!disposed) btn.textContent = prev; }, 1200);
    }).catch(() => {});
  }

  function updateTooltip(ev, hit) {
    const tip = container.querySelector('[data-du-tooltip]');
    if (!tip) return;
    if (!hit) {
      tip.style.display = 'none';
      return;
    }
    const root = currentNode();
    const n = hit.node;
    tip.style.display = 'block';
    tip.innerHTML = `<div style="font-weight:600;word-break:break-all;">${esc(n.name)}</div>
      <div class="mono" style="font-size:11px;color:var(--text-muted);margin-top:2px;">
        ${ctx.fmtBytes(n.disk_bytes)} (${fmtPct(n.disk_bytes, root?.disk_bytes || 0)})
        ${n.apparent_bytes !== n.disk_bytes ? ` · apparent ${ctx.fmtBytes(n.apparent_bytes)}` : ''}
      </div>
      ${n.is_dir ? `<div style="font-size:11px;color:var(--text-dim);margin-top:2px;">${Number(n.files || 0).toLocaleString()} files · ${Number(n.dirs || 0).toLocaleString()} folders — click to drill in</div>` : `<div style="font-size:11px;color:var(--text-dim);margin-top:2px;word-break:break-all;">${esc(n.path)}</div>`}`;
    const rect = tip.parentElement.getBoundingClientRect();
    let tx = ev.clientX - rect.left + 14;
    let ty = ev.clientY - rect.top + 14;
    if (tx + 260 > rect.width) tx = Math.max(8, ev.clientX - rect.left - 260);
    if (ty + 90 > rect.height) ty = Math.max(8, ev.clientY - rect.top - 90);
    tip.style.left = `${tx}px`;
    tip.style.top = `${ty}px`;
  }

  function render() {
    if (disposed) return;
    if (ro) { ro.disconnect(); ro = null; }
    const root = currentNode();

    const mountOptions = mounts
      .map((m) => `<option value="${esc(m.mount)}" ${inputPath === m.mount ? 'selected' : ''}>${esc(m.mount)} ${m.device ? `(${esc(m.device)})` : ''} ${m.total_bytes ? `— ${ctx.fmtBytes(m.used_bytes)} / ${ctx.fmtBytes(m.total_bytes)}` : ''}</option>`)
      .join('');

    const driveCards = mounts
      .map((m) => {
        const pct = m.total_bytes > 0 ? Math.min(100, (m.used_bytes / m.total_bytes) * 100) : 0;
        const tone = pct >= 88 ? 'err' : pct >= 70 ? 'warn' : 'ok';
        return `<div class="card" style="padding:12px 14px;display:flex;flex-direction:column;gap:8px;">
          <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;">
            <strong class="mono" style="font-size:13px;word-break:break-all;">${esc(m.mount)}</strong>
            ${m.fs_type ? `<span class="badge">${esc(m.fs_type)}</span>` : ''}
          </div>
          <div style="font-size:12px;color:var(--text-muted);" class="mono">${ctx.fmtBytes(m.used_bytes)} used · ${ctx.fmtBytes(m.free_bytes)} free</div>
          <div class="bar"><span class="${tone}" style="width:${pct.toFixed(1)}%"></span></div>
          <div style="display:flex;justify-content:space-between;align-items:center;">
            <span class="mono" style="font-size:11px;color:var(--text-dim);">${esc(m.device || '')}</span>
            <button type="button" class="btn primary sm" data-quick-scan="${esc(m.mount)}" ${scanning ? 'disabled' : ''}>Scan</button>
          </div>
        </div>`;
      })
      .join('');

    const crumbsHtml = breadcrumbNodes.length
      ? `<div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap;font-size:12px;">
          ${breadcrumbNodes
            .map((node, i) => {
              const last = i === breadcrumbNodes.length - 1;
              return `${i > 0 ? '<span style="color:var(--text-dim);">/</span>' : ''}<button type="button" class="btn sm ${last ? 'ghost' : 'ghost'}" data-crumb-idx="${i}" style="padding:2px 6px;font-weight:${last ? '600' : '400'};color:${last ? 'var(--text)' : 'var(--text-muted)'};">${esc(node.name)}</button>`;
            })
            .join('')}
          ${breadcrumbNodes.length > 1 ? `<button type="button" class="btn sm ghost" data-rescan-cur style="margin-left:auto;">Re-scan this folder</button>` : ''}
        </div>`
      : '';

    let bodyHtml = '';
    if (errorMsg) {
      bodyHtml = `<div class="alert err" style="margin-bottom:12px;">${esc(errorMsg)}</div>`;
    }

    if (scanning) {
      bodyHtml += `<div class="card" style="padding:36px 20px;text-align:center;">
        <div class="mono" style="font-size:13px;font-weight:600;">Scanning ${esc(inputPath)}…</div>
        <div style="font-size:12px;color:var(--text-muted);margin-top:6px;">Single-pass read-only traversal staying on one filesystem. Large drives may take a few seconds.</div>
      </div>`;
    } else if (!scanData) {
      bodyHtml += `<div class="card" style="margin-bottom:12px;">
        <div class="card-head">
          <span class="card-label">Drives &amp; Mounts</span>
          <span class="badge mono">${mounts.length}</span>
        </div>
        <div style="display:grid;grid-template-columns:repeat(auto-fill,minmax(230px,1fr));gap:10px;">
          ${driveCards || '<div class="empty">No local mounts detected. Enter any absolute path above and click Scan.</div>'}
        </div>
      </div>`;
    } else {
      const statsHtml = `<div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(135px,1fr));gap:8px;margin-bottom:12px;">
        <div class="card" style="padding:10px 12px;"><div style="font-size:11px;color:var(--text-muted);text-transform:uppercase;">Disk Usage</div><div class="mono" style="font-size:16px;font-weight:700;margin-top:2px;">${ctx.fmtBytes(root?.disk_bytes ?? scanData.total_disk_bytes)}</div></div>
        <div class="card" style="padding:10px 12px;"><div style="font-size:11px;color:var(--text-muted);text-transform:uppercase;">Apparent Size</div><div class="mono" style="font-size:16px;font-weight:700;margin-top:2px;">${ctx.fmtBytes(root?.apparent_bytes ?? scanData.total_apparent_bytes)}</div></div>
        <div class="card" style="padding:10px 12px;"><div style="font-size:11px;color:var(--text-muted);text-transform:uppercase;">Files</div><div class="mono" style="font-size:16px;font-weight:700;margin-top:2px;">${Number(root?.files ?? scanData.file_count ?? 0).toLocaleString()}</div></div>
        <div class="card" style="padding:10px 12px;"><div style="font-size:11px;color:var(--text-muted);text-transform:uppercase;">Folders</div><div class="mono" style="font-size:16px;font-weight:700;margin-top:2px;">${Number(root?.dirs ?? scanData.dir_count ?? 0).toLocaleString()}</div></div>
        <div class="card" style="padding:10px 12px;"><div style="font-size:11px;color:var(--text-muted);text-transform:uppercase;">Skipped</div><div class="mono" style="font-size:16px;font-weight:700;margin-top:2px;color:${scanData.skipped_count ? 'var(--warn)' : 'var(--text)'};">${Number(scanData.skipped_count || 0).toLocaleString()}</div></div>
        <div class="card" style="padding:10px 12px;"><div style="font-size:11px;color:var(--text-muted);text-transform:uppercase;">Scan Time</div><div class="mono" style="font-size:16px;font-weight:700;margin-top:2px;">${Number(scanData.elapsed_ms || 0).toLocaleString()} ms</div></div>
      </div>`;

      const tabsHtml = `<div class="toolbar" style="margin-bottom:10px;gap:6px;">
        <button type="button" class="btn sm ${activeTab === 'treemap' ? 'primary' : ''}" data-tab="treemap">Treemap</button>
        <button type="button" class="btn sm ${activeTab === 'files' ? 'primary' : ''}" data-tab="files">Top ${scanData.top_files?.length || 0} Files</button>
        <button type="button" class="btn sm ${activeTab === 'types' ? 'primary' : ''}" data-tab="types">File Types</button>
        <button type="button" class="btn sm ${activeTab === 'folders' ? 'primary' : ''}" data-tab="folders">Folders</button>
        ${scanData.truncated ? '<span class="badge warn">Limit reached (partial)</span>' : ''}
        <a href="#/files" class="btn sm ghost" style="margin-left:auto;">Open Files &nearr;</a>
      </div>`;

      let tabBody = '';
      if (activeTab === 'treemap') {
        const selInfo = selectedTile
          ? `<div style="display:flex;align-items:center;gap:8px;flex-wrap:wrap;padding:8px 10px;border-top:1px solid var(--border);font-size:12px;">
              <strong class="mono" style="word-break:break-all;">${esc(selectedTile.path)}</strong>
              <span class="badge mono">${ctx.fmtBytes(selectedTile.disk_bytes)}</span>
              <span class="badge mono">${fmtPct(selectedTile.disk_bytes, root?.disk_bytes || 0)}</span>
              <button type="button" class="btn sm ghost" data-copy-path="${esc(selectedTile.path)}" style="margin-left:auto;">Copy Path</button>
              ${selectedTile.is_dir ? `<button type="button" class="btn sm" data-rescan-path="${esc(selectedTile.path)}">Re-scan</button>` : ''}
            </div>`
          : '';
        tabBody = `<div class="card" style="padding:10px;margin-bottom:12px;">
          ${crumbsHtml ? `<div style="margin-bottom:8px;">${crumbsHtml}</div>` : ''}
          <div style="position:relative;width:100%;min-height:320px;border-radius:var(--radius-sm);overflow:hidden;border:1px solid var(--border);">
            <canvas data-treemap-canvas style="display:block;width:100%;cursor:pointer;"></canvas>
            <div data-du-tooltip style="display:none;position:absolute;pointer-events:none;z-index:20;max-width:260px;padding:7px 10px;border-radius:6px;background:var(--surface-elev);border:1px solid var(--border);box-shadow:0 6px 20px rgba(0,0,0,0.35);font-size:12px;"></div>
          </div>
          ${selInfo}
          <div style="display:flex;gap:10px;flex-wrap:wrap;font-size:11px;color:var(--text-muted);margin-top:8px;">
            <span>Legend:</span>
            <span>&#9632; Folders</span>
            <span style="color:#c95c68;">&#9632; Video</span>
            <span style="color:#3da38d;">&#9632; Images</span>
            <span style="color:#d99838;">&#9632; Archives/ISO</span>
            <span style="color:#4b92e3;">&#9632; Code</span>
            <span style="color:#c8723d;">&#9632; Binaries</span>
            <span style="margin-left:auto;color:var(--text-dim);">Read-only · single filesystem · click folder to zoom</span>
          </div>
        </div>`;
      } else if (activeTab === 'files') {
        const files = Array.isArray(scanData.top_files) ? scanData.top_files : [];
        const rows = files
          .map((f, i) => {
            const pct = scanData.total_disk_bytes > 0 ? Math.min(100, (f.disk_bytes / scanData.total_disk_bytes) * 100) : 0;
            return `<tr>
              <td class="mono" style="color:var(--text-dim);width:36px;">${i + 1}</td>
              <td>
                <div style="font-weight:600;word-break:break-all;">${esc(f.name)}</div>
                <div class="mono" style="font-size:11px;color:var(--text-muted);word-break:break-all;">${esc(f.path)}</div>
              </td>
              <td><span class="badge mono">${esc(f.ext)}</span></td>
              <td class="mono" style="white-space:nowrap;">${ctx.fmtBytes(f.disk_bytes)}</td>
              <td style="min-width:100px;">
                <div class="bar"><span class="${pct >= 25 ? 'err' : pct >= 10 ? 'warn' : 'ok'}" style="width:${Math.max(1, pct).toFixed(1)}%"></span></div>
                <div class="mono" style="font-size:10.5px;color:var(--text-dim);margin-top:2px;">${pct.toFixed(1)}%</div>
              </td>
              <td><button type="button" class="btn sm ghost" data-copy-path="${esc(f.path)}">Copy</button></td>
            </tr>`;
          })
          .join('');
        tabBody = `<div class="card">
          <div class="card-head"><span class="card-label">Top Largest Files</span><span class="badge mono">${files.length}</span></div>
          <div class="table-wrap"><table>
            <thead><tr><th>#</th><th>File</th><th>Ext</th><th>Disk Size</th><th>Share</th><th></th></tr></thead>
            <tbody>${rows || '<tr><td colspan="6" class="empty">No files found.</td></tr>'}</tbody>
          </table></div>
        </div>`;
      } else if (activeTab === 'types') {
        const exts = Array.isArray(scanData.extensions) ? scanData.extensions : [];
        const rows = exts
          .map((e) => {
            const pct = scanData.total_disk_bytes > 0 ? Math.min(100, (e.disk_bytes / scanData.total_disk_bytes) * 100) : 0;
            return `<tr>
              <td class="mono" style="font-weight:600;">${esc(e.ext)}</td>
              <td class="mono">${Number(e.count || 0).toLocaleString()}</td>
              <td class="mono" style="white-space:nowrap;">${ctx.fmtBytes(e.disk_bytes)}</td>
              <td class="mono" style="white-space:nowrap;color:var(--text-muted);">${ctx.fmtBytes(e.apparent_bytes)}</td>
              <td style="min-width:130px;">
                <div class="bar"><span class="ok" style="width:${Math.max(0.5, pct).toFixed(1)}%"></span></div>
                <div class="mono" style="font-size:10.5px;color:var(--text-dim);margin-top:2px;">${pct.toFixed(1)}%</div>
              </td>
            </tr>`;
          })
          .join('');
        tabBody = `<div class="card">
          <div class="card-head"><span class="card-label">Space by File Extension</span><span class="badge mono">${exts.length}</span></div>
          <div class="table-wrap"><table>
            <thead><tr><th>Extension</th><th>Files</th><th>Disk Size</th><th>Apparent</th><th>Share</th></tr></thead>
            <tbody>${rows || '<tr><td colspan="5" class="empty">No extensions recorded.</td></tr>'}</tbody>
          </table></div>
        </div>`;
      } else {
        const kids = Array.isArray(root?.children) ? root.children : [];
        const rows = kids
          .map((k, idx) => {
            const pct = root?.disk_bytes > 0 ? Math.min(100, (k.disk_bytes / root.disk_bytes) * 100) : 0;
            return `<tr>
              <td>
                <div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap;">
                  <span class="badge ${k.is_dir ? 'info' : ''}">${k.is_dir ? 'dir' : 'file'}</span>
                  <strong class="mono" style="word-break:break-all;">${esc(k.name)}</strong>
                </div>
              </td>
              <td class="mono">${k.is_dir ? `${Number(k.files || 0).toLocaleString()} files` : '—'}</td>
              <td class="mono" style="white-space:nowrap;">${ctx.fmtBytes(k.disk_bytes)}</td>
              <td style="min-width:120px;">
                <div class="bar"><span class="${pct >= 35 ? 'err' : pct >= 15 ? 'warn' : 'ok'}" style="width:${Math.max(0.5, pct).toFixed(1)}%"></span></div>
                <div class="mono" style="font-size:10.5px;color:var(--text-dim);margin-top:2px;">${pct.toFixed(1)}%</div>
              </td>
              <td style="white-space:nowrap;">
                ${k.is_dir && k.children?.length ? `<button type="button" class="btn sm" data-drill-idx="${idx}">Zoom</button>` : ''}
                ${k.is_dir ? `<button type="button" class="btn sm ghost" data-rescan-path="${esc(k.path)}">Scan</button>` : ''}
                <button type="button" class="btn sm ghost" data-copy-path="${esc(k.path)}">Copy</button>
              </td>
            </tr>`;
          })
          .join('');
        tabBody = `<div class="card">
          <div class="card-head">
            <span class="card-label">Contents of ${esc(root?.path || '')}</span>
            <span class="badge mono">${kids.length}</span>
          </div>
          ${crumbsHtml ? `<div style="margin-bottom:8px;">${crumbsHtml}</div>` : ''}
          <div class="table-wrap"><table>
            <thead><tr><th>Name</th><th>Items</th><th>Disk Size</th><th>Share</th><th>Actions</th></tr></thead>
            <tbody>${rows || '<tr><td colspan="5" class="empty">No children at this depth. Click Scan on a parent folder to inspect deeper.</td></tr>'}</tbody>
          </table></div>
        </div>`;
      }

      bodyHtml += statsHtml + tabsHtml + tabBody;
    }

    container.innerHTML = `
      <div class="toolbar" style="flex-wrap:wrap;gap:8px;margin-bottom:12px;">
        <select class="select" data-mount-sel style="max-width:260px;">
          <option value="">Choose drive / mount…</option>
          ${mountOptions}
        </select>
        <input class="input mono" data-path-input placeholder="/ or C:\\" value="${esc(inputPath)}" style="flex:1 1 200px;min-width:160px;" />
        <button type="button" class="btn primary sm" data-scan-btn ${scanning ? 'disabled' : ''}>${scanning ? 'Scanning…' : 'Scan'}</button>
        ${breadcrumbNodes.length > 1 ? `<button type="button" class="btn sm" data-up-btn>&uarr; Up</button>` : ''}
        ${scanData ? `<button type="button" class="btn sm ghost" data-back-drives>Drives</button>` : ''}
        <span class="badge ok mono" style="margin-left:auto;">read-only · 0 MB idle</span>
      </div>
      ${bodyHtml}
    `;

    container.querySelector('[data-mount-sel]')?.addEventListener('change', (e) => {
      const val = e.target.value;
      if (val) {
        inputPath = val;
        const inp = container.querySelector('[data-path-input]');
        if (inp) inp.value = val;
      }
    });
    const pathEl = container.querySelector('[data-path-input]');
    pathEl?.addEventListener('input', (e) => { inputPath = e.target.value; });
    pathEl?.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' && inputPath.trim()) runScan(inputPath.trim());
    });
    container.querySelector('[data-scan-btn]')?.addEventListener('click', () => {
      if (inputPath.trim()) runScan(inputPath.trim());
    });
    container.querySelectorAll('[data-quick-scan]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const p = btn.getAttribute('data-quick-scan');
        if (p) { inputPath = p; runScan(p); }
      });
    });
    container.querySelectorAll('[data-rescan-path]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const p = btn.getAttribute('data-rescan-path');
        if (p) { inputPath = p; runScan(p); }
      });
    });
    container.querySelector('[data-rescan-cur]')?.addEventListener('click', () => {
      const cur = currentNode();
      if (cur?.path) { inputPath = cur.path; runScan(cur.path); }
    });
    container.querySelector('[data-up-btn]')?.addEventListener('click', () => {
      if (breadcrumbNodes.length > 1) {
        breadcrumbNodes.pop();
        selectedTile = null;
        hoverTile = null;
        render();
      }
    });
    container.querySelector('[data-back-drives]')?.addEventListener('click', () => {
      scanData = null;
      breadcrumbNodes = [];
      selectedTile = null;
      hoverTile = null;
      errorMsg = '';
      render();
    });
    container.querySelectorAll('[data-tab]').forEach((btn) => {
      btn.addEventListener('click', () => {
        activeTab = btn.getAttribute('data-tab');
        hoverTile = null;
        render();
      });
    });
    container.querySelectorAll('[data-crumb-idx]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const i = Number(btn.getAttribute('data-crumb-idx'));
        if (Number.isFinite(i) && i >= 0 && i < breadcrumbNodes.length) {
          breadcrumbNodes = breadcrumbNodes.slice(0, i + 1);
          selectedTile = null;
          hoverTile = null;
          render();
        }
      });
    });
    container.querySelectorAll('[data-drill-idx]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const i = Number(btn.getAttribute('data-drill-idx'));
        const cur = currentNode();
        const target = cur?.children?.[i];
        if (target?.is_dir) {
          breadcrumbNodes.push(target);
          selectedTile = null;
          hoverTile = null;
          render();
        }
      });
    });
    container.querySelectorAll('[data-copy-path]').forEach((btn) => {
      btn.addEventListener('click', () => copyText(btn.getAttribute('data-copy-path'), btn));
    });

    const canvas = container.querySelector('[data-treemap-canvas]');
    if (canvas) {
      drawTreemap();
      if (typeof ResizeObserver !== 'undefined') {
        ro = new ResizeObserver(() => { if (!disposed) drawTreemap(); });
        ro.observe(canvas.parentElement);
      }
      canvas.addEventListener('mousemove', (ev) => {
        const rect = canvas.getBoundingClientRect();
        const hit = findTileAt(ev.clientX - rect.left, ev.clientY - rect.top);
        const next = hit?.node || null;
        if (next !== hoverTile) {
          hoverTile = next;
          drawTreemap();
        }
        updateTooltip(ev, hit);
      });
      canvas.addEventListener('mouseleave', () => {
        hoverTile = null;
        drawTreemap();
        const tip = container.querySelector('[data-du-tooltip]');
        if (tip) tip.style.display = 'none';
      });
      canvas.addEventListener('click', (ev) => {
        const rect = canvas.getBoundingClientRect();
        const hit = findTileAt(ev.clientX - rect.left, ev.clientY - rect.top);
        if (!hit || hit.node.is_omitted) return;
        const n = hit.node;
        if (n.is_dir && Array.isArray(n.children) && n.children.length > 0) {
          breadcrumbNodes.push(n);
          selectedTile = null;
          hoverTile = null;
          render();
        } else {
          selectedTile = n;
          drawTreemap();
          render();
        }
      });
    }
  }

  async function runScan(path) {
    if (scanning) return;
    scanning = true;
    errorMsg = '';
    selectedTile = null;
    hoverTile = null;
    render();
    try {
      const data = await ctx.apiFetch(`/api/m/disk-usage/scan?path=${encodeURIComponent(path)}&max_depth=4`);
      if (disposed) return;
      scanData = data;
      breadcrumbNodes = data?.tree ? [data.tree] : [];
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) {
        errorMsg = e.message || 'Scan failed';
        scanData = null;
        breadcrumbNodes = [];
      }
    } finally {
      if (!disposed) {
        scanning = false;
        render();
      }
    }
  }

  async function loadMounts() {
    container.innerHTML = '<div class="empty mono">Loading drives…</div>';
    try {
      const data = await ctx.apiFetch('/api/m/disk-usage/mounts');
      if (disposed) return;
      mounts = Array.isArray(data?.mounts) ? data.mounts : [];
      if (!inputPath && mounts.length) inputPath = mounts[0].mount;
      render();
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) {
        errorMsg = e.message || 'Failed to load mounts';
        render();
      }
    }
  }

  if (typeof MutationObserver !== 'undefined') {
    mo = new MutationObserver(() => {
      if (!disposed && activeTab === 'treemap' && scanData) drawTreemap();
    });
    mo.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme', 'data-accent'] });
  }

  loadMounts();
  return () => {
    disposed = true;
    if (ro) { ro.disconnect(); ro = null; }
    if (mo) { mo.disconnect(); mo = null; }
    container.innerHTML = '';
  };
}
