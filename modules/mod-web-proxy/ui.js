export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let checkOut = null;
  let editor = null; // { server, path, content, format, mode: 'visual'|'raw', model, confirmDeleteIdx }
  let lastData = null;

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  const isAdmin = (ctx?.role || 'admin') === 'admin';

  const DEFAULT_CONFIG_PATH = {
    ferron: '/etc/ferron.kdl',
    nginx: '/etc/nginx/sites-available/ferrohelm-site.conf',
    caddy: '/etc/caddy/Caddyfile',
    apache: '/etc/apache2/sites-available/ferrohelm-site.conf',
  };

  function fmtSize(n) {
    const v = Number(n || 0);
    if (v >= 1024) return `${(v / 1024).toFixed(1)} KB`;
    return `${v} B`;
  }

  function newSite(defaults = {}) {
    return {
      host: defaults.host || 'app.example.com',
      listen: defaults.listen || '80',
      mode: defaults.mode || 'proxy', // 'proxy' | 'static' | 'redirect'
      target: defaults.target || 'http://127.0.0.1:8080',
      tls: defaults.tls || 'auto', // 'auto' | 'off' | 'custom'
      cert: defaults.cert || '',
      key: defaults.key || '',
      compress: Boolean(defaults.compress),
      websocket: Boolean(defaults.websocket),
      disabled: Boolean(defaults.disabled),
      extraLines: defaults.extraLines || [],
    };
  }

  // Extract `[ferrohelm:disabled]` commented-out blocks so they round-trip into disabled site cards.
  function splitDisabledBlocks(text, commentPrefix) {
    const marker = `${commentPrefix} [ferrohelm:disabled]`;
    const stripRe = commentPrefix === '//' ? /^\s*\/\/ ?/ : /^\s*# ?/;
    const lines = String(text || '').replace(/\r\n/g, '\n').split('\n');
    const activeLines = [];
    const disabledChunks = [];
    let i = 0;
    while (i < lines.length) {
      if (lines[i].trim() === marker) {
        i += 1;
        const inner = [];
        while (i < lines.length) {
          const t = lines[i].trim();
          if (t === marker || !t) break;
          if (!t.startsWith(commentPrefix)) break;
          inner.push(lines[i].replace(stripRe, ''));
          i += 1;
        }
        if (inner.length) disabledChunks.push(inner.join('\n'));
        continue;
      }
      activeLines.push(lines[i]);
      i += 1;
    }
    return { activeText: activeLines.join('\n'), disabledChunks };
  }

  function sortSitesEnabledFirst(sites) {
    const enabled = [];
    const disabled = [];
    for (const s of sites || []) {
      if (s.disabled) disabled.push(s);
      else enabled.push(s);
    }
    return [...enabled, ...disabled];
  }

  // --- Lightweight round-trip parsers (preserve global preamble + unknown directives) ---

  function parseBraceBlocks(text) {
    const lines = String(text || '').replace(/\r\n/g, '\n').split('\n');
    const preamble = [];
    const blocks = [];
    let i = 0;
    while (i < lines.length) {
      const line = lines[i];
      const trim = line.trim();
      const openIdx = trim.indexOf('{');
      if (
        openIdx > 0 &&
        !trim.startsWith('//') &&
        !trim.startsWith('#') &&
        !trim.startsWith('/*') &&
        trim.endsWith('{')
      ) {
        const header = trim.slice(0, openIdx).trim();
        let depth = 1;
        const body = [];
        i += 1;
        while (i < lines.length && depth > 0) {
          const l = lines[i];
          const stripped = l.replace(/"(?:\\.|[^"\\])*"/g, '');
          for (const ch of stripped) {
            if (ch === '{') depth += 1;
            else if (ch === '}') depth -= 1;
          }
          if (depth > 0) body.push(l);
          i += 1;
        }
        blocks.push({ header, body });
      } else {
        preamble.push(line);
        i += 1;
      }
    }
    return { preamble, blocks };
  }

  function parseConfigToModel(server, format, content) {
    const text = String(content || '');
    if (format === 'yaml') {
      return { supported: false, reason: 'Legacy YAML format — edit directly in Raw Config mode.', preamble: text, sites: [] };
    }

    if (server === 'ferron' || format === 'kdl') {
      const { activeText, disabledChunks } = splitDisabledBlocks(text, '//');
      const parseFerronActive = (src) => {
        const { preamble, blocks } = parseBraceBlocks(src);
        const keepPreamble = [...preamble];
        const sites = [];
        let hadComplex = false;
        for (const blk of blocks) {
          const hl = blk.header.toLowerCase();
          if (hl === 'globals' || hl.startsWith('globals ')) {
            keepPreamble.push(`${blk.header} {`);
            keepPreamble.push(...blk.body);
            keepPreamble.push('}');
            continue;
          }
          const site = newSite({ host: blk.header.replace(/^"|"$/g, ''), tls: 'auto', extraLines: [] });
          for (const raw of blk.body) {
            const t = raw.trim();
            if (!t || t.startsWith('//')) {
              if (t) site.extraLines.push(raw);
              continue;
            }
            let m;
            if ((m = t.match(/^proxy\s+"?([^"\s]+)"?/))) {
              site.mode = 'proxy';
              site.target = m[1];
            } else if ((m = t.match(/^root\s+"?([^"]+)"?/))) {
              site.mode = 'static';
              site.target = m[1].trim();
            } else if ((m = t.match(/^redirect\s+"?([^"\s]+)"?/))) {
              site.mode = 'redirect';
              site.target = m[1];
            } else if (/^tls\s+#?false\b|^tls\s+off\b|^auto_tls\s+#?false\b/.test(t)) {
              site.tls = 'off';
            } else if ((m = t.match(/^tls\s+"([^"]+)"\s+"([^"]+)"/))) {
              site.tls = 'custom';
              site.cert = m[1];
              site.key = m[2];
            } else if (/^compressed\s+#?true\b|^compress\b/.test(t)) {
              site.compress = true;
            } else if (/^proxy_ws\b|^websocket\b/.test(t)) {
              site.websocket = true;
            } else {
              site.extraLines.push(raw);
              if (t.includes('{')) hadComplex = true;
            }
          }
          sites.push(site);
        }
        return { preamble: keepPreamble.join('\n').trimEnd(), sites, hadComplex };
      };
      const main = parseFerronActive(activeText);
      const disabledSites = disabledChunks.flatMap((c) => parseFerronActive(c).sites.map((s) => ({ ...s, disabled: true })));
      return {
        supported: true,
        preamble: main.preamble,
        sites: sortSitesEnabledFirst([...main.sites, ...disabledSites]),
        note: main.hadComplex ? 'Nested Ferron directives detected — preserved verbatim inside each site card.' : '',
      };
    }

    if (server === 'caddy' || format === 'caddyfile') {
      const { activeText, disabledChunks } = splitDisabledBlocks(text, '//');
      const parseCaddyActive = (src) => {
        const { preamble, blocks } = parseBraceBlocks(src);
        const keepPreamble = [...preamble];
        const sites = [];
        for (const blk of blocks) {
          if (!blk.header) {
            keepPreamble.push('{', ...blk.body, '}');
            continue;
          }
          const site = newSite({ host: blk.header, tls: 'auto', extraLines: [] });
          for (const raw of blk.body) {
            const t = raw.trim();
            if (!t) continue;
            let m;
            if ((m = t.match(/^reverse_proxy\s+(\S+)/))) {
              site.mode = 'proxy';
              site.target = m[1];
            } else if ((m = t.match(/^root\s+\*\s+(\S+)/))) {
              site.mode = 'static';
              site.target = m[1];
            } else if ((m = t.match(/^redir\s+(\S+)/))) {
              site.mode = 'redirect';
              site.target = m[1];
            } else if (/^tls\s+internal\b/.test(t)) {
              site.tls = 'off';
            } else if ((m = t.match(/^tls\s+(\S+)\s+(\S+)/))) {
              site.tls = 'custom';
              site.cert = m[1];
              site.key = m[2];
            } else if (/^encode\b/.test(t)) {
              site.compress = true;
            } else if (/^file_server\b/.test(t)) {
              // emitted automatically for static mode
            } else {
              site.extraLines.push(raw);
            }
          }
          sites.push(site);
        }
        return { preamble: keepPreamble.join('\n').trimEnd(), sites };
      };
      const main = parseCaddyActive(activeText);
      const disabledSites = disabledChunks.flatMap((c) => parseCaddyActive(c).sites.map((s) => ({ ...s, disabled: true })));
      return { supported: true, preamble: main.preamble, sites: sortSitesEnabledFirst([...main.sites, ...disabledSites]), note: '' };
    }

    if (server === 'nginx') {
      const { activeText, disabledChunks } = splitDisabledBlocks(text, '#');
      const parseNginxActive = (src, allowEmptyHeaderCheck) => {
        const { preamble, blocks } = parseBraceBlocks(src);
        const serverBlocks = blocks.filter((b) => /^server\b/.test(b.header.trim()));
        const nonServer = blocks.filter((b) => !/^server\b/.test(b.header.trim()));
        if (allowEmptyHeaderCheck && !serverBlocks.length && nonServer.length) {
          return { unsupported: true, preamble: text, sites: [] };
        }
        const keepPreamble = [...preamble];
        for (const ns of nonServer) keepPreamble.push(`${ns.header} {`, ...ns.body, '}');
        const sites = [];
        for (const blk of serverBlocks) {
          const site = newSite({ host: '_', listen: '80', tls: 'off', extraLines: [] });
          let inLoc = false;
          let locDepth = 0;
          const locExtras = [];
          for (const raw of blk.body) {
            const t = raw.trim();
            if (!t) continue;
            let m;
            if (!inLoc && (m = t.match(/^listen\s+([^;\s]+)/))) {
              site.listen = m[1];
              if (/\bssl\b/.test(t)) site.tls = 'custom';
              continue;
            }
            if (!inLoc && (m = t.match(/^server_name\s+([^;]+);/))) {
              site.host = m[1].trim();
              continue;
            }
            if (!inLoc && (m = t.match(/^ssl_certificate\s+([^;]+);/))) {
              site.tls = 'custom';
              site.cert = m[1].trim();
              continue;
            }
            if (!inLoc && (m = t.match(/^ssl_certificate_key\s+([^;]+);/))) {
              site.tls = 'custom';
              site.key = m[1].trim();
              continue;
            }
            if (!inLoc && (m = t.match(/^root\s+([^;]+);/))) {
              site.mode = 'static';
              site.target = m[1].trim();
              continue;
            }
            if (!inLoc && (m = t.match(/^return\s+30[1278]\s+([^;]+);/))) {
              site.mode = 'redirect';
              site.target = m[1].trim();
              continue;
            }
            if (/^location\s+\/\s*\{$/.test(t)) {
              inLoc = true;
              locDepth = 1;
              continue;
            }
            if (inLoc) {
              if (t.includes('{')) locDepth += 1;
              if (t.includes('}')) {
                locDepth -= 1;
                if (locDepth <= 0) {
                  inLoc = false;
                  continue;
                }
              }
              if ((m = t.match(/^proxy_pass\s+([^;]+);/))) {
                site.mode = 'proxy';
                site.target = m[1].trim();
              } else if (/proxy_set_header\s+Upgrade\b/i.test(t)) {
                site.websocket = true;
              } else if (/proxy_http_version\s+1\.1|proxy_set_header\s+Connection\s+"?upgrade"?/i.test(t)) {
                // handled by websocket toggle
              } else {
                locExtras.push(raw);
              }
              continue;
            }
            if (/^gzip\s+on;/.test(t)) {
              site.compress = true;
            } else {
              site.extraLines.push(raw);
            }
          }
          site.extraLines.push(...locExtras);
          sites.push(site);
        }
        return { unsupported: false, preamble: keepPreamble.join('\n').trimEnd(), sites };
      };
      const main = parseNginxActive(activeText, !disabledChunks.length);
      if (main.unsupported) {
        return {
          supported: false,
          reason: 'Top-level http/events config (nginx.conf) — use Raw Config mode or open a site file under sites-available/.',
          preamble: text,
          sites: [],
        };
      }
      const disabledSites = disabledChunks.flatMap((c) => parseNginxActive(c, false).sites.map((s) => ({ ...s, disabled: true })));
      return { supported: true, preamble: main.preamble, sites: sortSitesEnabledFirst([...main.sites, ...disabledSites]), note: '' };
    }

    if (server === 'apache') {
      const { activeText, disabledChunks } = splitDisabledBlocks(text, '#');
      const parseApacheActive = (src) => {
        const lines = src.replace(/\r\n/g, '\n').split('\n');
        const preamble = [];
        const sites = [];
        let i = 0;
        while (i < lines.length) {
          const line = lines[i];
          const open = line.trim().match(/^<VirtualHost\s+([^>]+)>/i);
          if (open) {
            const site = newSite({ host: 'app.example.com', listen: open[1].trim(), tls: 'off', extraLines: [] });
            i += 1;
            while (i < lines.length && !/^<\/VirtualHost>/i.test(lines[i].trim())) {
              const raw = lines[i];
              const t = raw.trim();
              let m;
              if ((m = t.match(/^ServerName\s+(\S+)/i))) site.host = m[1];
              else if ((m = t.match(/^DocumentRoot\s+"?([^"]+)"?/i))) { site.mode = 'static'; site.target = m[1]; }
              else if ((m = t.match(/^ProxyPass\s+\/\s+(\S+)/i))) { site.mode = 'proxy'; site.target = m[1]; }
              else if (/^ProxyPassReverse\s+\//i.test(t)) { /* emitted automatically */ }
              else if ((m = t.match(/^Redirect\s+(?:permanent|temp|30[1278])\s+\/\s+(\S+)/i))) { site.mode = 'redirect'; site.target = m[1]; }
              else if (/^SSLEngine\s+on/i.test(t)) site.tls = 'custom';
              else if ((m = t.match(/^SSLCertificateFile\s+(\S+)/i))) site.cert = m[1];
              else if ((m = t.match(/^SSLCertificateKeyFile\s+(\S+)/i))) site.key = m[1];
              else if (t) site.extraLines.push(raw);
              i += 1;
            }
            sites.push(site);
            i += 1;
          } else {
            preamble.push(line);
            i += 1;
          }
        }
        return { preamble: preamble.join('\n').trimEnd(), sites };
      };
      const main = parseApacheActive(activeText);
      const disabledSites = disabledChunks.flatMap((c) => parseApacheActive(c).sites.map((s) => ({ ...s, disabled: true })));
      if (!main.sites.length && !disabledSites.length && text.trim()) {
        return {
          supported: false,
          reason: 'No <VirtualHost> blocks found — edit directly in Raw Config mode.',
          preamble: text,
          sites: [],
        };
      }
      return { supported: true, preamble: main.preamble, sites: sortSitesEnabledFirst([...main.sites, ...disabledSites]), note: '' };
    }

    return { supported: false, reason: 'Raw config mode.', preamble: text, sites: [] };
  }

  function serializeModel(server, model) {
    const out = [];
    if (model.preamble && model.preamble.trim()) {
      out.push(model.preamble.trimEnd(), '');
    }
    const commentPrefix = server === 'ferron' || server === 'caddy' ? '//' : '#';
    const ordered = sortSitesEnabledFirst(model.sites || []);
    for (const s of ordered) {
      const host = (s.host || 'app.example.com').trim();
      const target = (s.target || '').trim();
      const lines = [];
      if (server === 'ferron') {
        lines.push(`${host} {`);
        if (s.mode === 'proxy') lines.push(`  proxy "${target || 'http://127.0.0.1:8080'}"`);
        else if (s.mode === 'static') lines.push(`  root "${target || '/var/www/html'}"`);
        else if (s.mode === 'redirect') lines.push(`  redirect "${target || 'https://example.com'}"`);
        if (s.tls === 'off') lines.push('  tls false');
        else if (s.tls === 'custom' && s.cert && s.key) lines.push(`  tls "${s.cert.trim()}" "${s.key.trim()}"`);
        if (s.compress) lines.push('  compressed true');
        if (s.websocket) lines.push('  proxy_ws true');
        for (const extra of s.extraLines || []) {
          if (extra.trim()) lines.push(extra.startsWith(' ') ? extra : `  ${extra.trim()}`);
        }
        lines.push('}');
      } else if (server === 'caddy') {
        lines.push(`${host} {`);
        if (s.mode === 'proxy') lines.push(`  reverse_proxy ${target || '127.0.0.1:8080'}`);
        else if (s.mode === 'static') {
          lines.push(`  root * ${target || '/var/www/html'}`);
          lines.push('  file_server');
        } else if (s.mode === 'redirect') lines.push(`  redir ${target || 'https://example.com'} permanent`);
        if (s.tls === 'off') lines.push('  tls internal');
        else if (s.tls === 'custom' && s.cert && s.key) lines.push(`  tls ${s.cert.trim()} ${s.key.trim()}`);
        if (s.compress) lines.push('  encode gzip zstd');
        for (const extra of s.extraLines || []) {
          if (extra.trim()) lines.push(extra.startsWith(' ') ? extra : `  ${extra.trim()}`);
        }
        lines.push('}');
      } else if (server === 'nginx') {
        const listen = (s.listen || (s.tls === 'custom' ? '443' : '80')).trim();
        lines.push('server {');
        lines.push(`  listen ${listen}${s.tls === 'custom' && !/\bssl\b/.test(listen) ? ' ssl' : ''};`);
        lines.push(`  server_name ${host};`);
        if (s.tls === 'custom' && s.cert && s.key) {
          lines.push(`  ssl_certificate ${s.cert.trim()};`);
          lines.push(`  ssl_certificate_key ${s.key.trim()};`);
        }
        if (s.compress) lines.push('  gzip on;');
        if (s.mode === 'proxy') {
          lines.push('  location / {');
          lines.push(`    proxy_pass ${target || 'http://127.0.0.1:8080'};`);
          if (s.websocket) {
            lines.push('    proxy_http_version 1.1;');
            lines.push('    proxy_set_header Upgrade $http_upgrade;');
            lines.push('    proxy_set_header Connection "upgrade";');
          }
          lines.push('  }');
        } else if (s.mode === 'static') {
          lines.push(`  root ${target || '/var/www/html'};`);
        } else if (s.mode === 'redirect') {
          lines.push(`  return 301 ${target || 'https://example.com'};`);
        }
        for (const extra of s.extraLines || []) {
          if (extra.trim()) lines.push(extra.startsWith(' ') ? extra : `  ${extra.trim()}`);
        }
        lines.push('}');
      } else if (server === 'apache') {
        const bind = (s.listen || (s.tls === 'custom' ? '*:443' : '*:80')).trim();
        lines.push(`<VirtualHost ${bind}>`);
        lines.push(`  ServerName ${host}`);
        if (s.tls === 'custom' && s.cert && s.key) {
          lines.push('  SSLEngine on');
          lines.push(`  SSLCertificateFile ${s.cert.trim()}`);
          lines.push(`  SSLCertificateKeyFile ${s.key.trim()}`);
        }
        if (s.mode === 'proxy') {
          lines.push(`  ProxyPass / ${target || 'http://127.0.0.1:8080'}/`);
          lines.push(`  ProxyPassReverse / ${target || 'http://127.0.0.1:8080'}/`);
        } else if (s.mode === 'static') {
          lines.push(`  DocumentRoot "${target || '/var/www/html'}"`);
        } else if (s.mode === 'redirect') {
          lines.push(`  Redirect permanent / ${target || 'https://example.com'}`);
        }
        for (const extra of s.extraLines || []) {
          if (extra.trim()) lines.push(extra.startsWith(' ') ? extra : `  ${extra.trim()}`);
        }
        lines.push('</VirtualHost>');
      }
      if (s.disabled) {
        out.push(`${commentPrefix} [ferrohelm:disabled]`);
        for (const l of lines) out.push(`${commentPrefix} ${l}`);
        out.push('');
      } else {
        out.push(...lines, '');
      }
    }
    return out.join('\n').trimEnd() + '\n';
  }

  function syncRawFromVisual() {
    if (!editor || !editor.model?.supported) return;
    editor.content = serializeModel(editor.server, editor.model);
  }

  function openEditor(server, path, format, content) {
    const model = parseConfigToModel(server, format, content);
    editor = {
      server,
      path,
      content,
      format,
      model,
      mode: model.supported ? 'visual' : 'raw',
      confirmDeleteIdx: -1,
    };
    render();
  }

  function renderVisualBody() {
    const m = editor.model;
    const isFerronOrCaddy = editor.server === 'ferron' || editor.server === 'caddy';
    const isNginxOrApache = editor.server === 'nginx' || editor.server === 'apache';
    return `
      ${m.note ? `<div class="alert" style="font-size:11.5px;color:var(--text-muted);margin-bottom:8px;">${esc(m.note)}</div>` : ''}
      <div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap;margin-bottom:10px;">
        <button class="btn sm primary" data-add-site="proxy">+ Reverse Proxy</button>
        <button class="btn sm" data-add-site="static">+ Static Site</button>
        <button class="btn sm" data-add-site="redirect">+ Redirect</button>
        <span style="font-size:11.5px;color:var(--text-muted);margin-left:auto;">${(m.sites || []).length} site(s) configured</span>
      </div>
      ${!(m.sites || []).length
        ? `<div style="padding:18px;text-align:center;color:var(--text-muted);border:1px dashed var(--border);border-radius:6px;font-size:12.5px;">No sites defined yet. Click <strong>+ Reverse Proxy</strong> or <strong>+ Static Site</strong> to add one.</div>`
        : `<div style="display:flex;flex-direction:column;gap:10px;">
            ${m.sites.map((s, idx) => `
              <div style="background:var(--surface-elev);border:1px ${s.disabled ? 'dashed' : 'solid'} var(--border);border-radius:6px;padding:12px;${s.disabled ? 'opacity:0.55;filter:grayscale(0.5);' : ''}">
                <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:8px;flex-wrap:wrap;">
                  <strong class="mono" style="font-size:13px;${s.disabled ? 'text-decoration:line-through;' : ''}">${esc(s.host || `Site ${idx + 1}`)}</strong>
                  <div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap;">
                    <label style="display:inline-flex;align-items:center;gap:4px;font-size:11.5px;color:var(--text-muted);cursor:pointer;" title="Comment out this site block and move it to the bottom">
                      <input type="checkbox" data-chk="disabled" data-idx="${idx}" ${s.disabled ? 'checked' : ''} /> Disable
                    </label>
                    ${s.disabled ? '<span class="badge">disabled</span>' : ''}
                    <span class="badge accent">${esc(s.mode)}</span>
                    ${editor.confirmDeleteIdx === idx
                      ? `<button class="btn danger sm" data-del-confirm="${idx}">Confirm Remove</button><button class="btn sm" data-del-cancel>Cancel</button>`
                      : `<button class="btn danger sm" data-del-ask="${idx}">Remove</button>`}
                  </div>
                </div>
                <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(175px,1fr));gap:8px;margin-bottom:8px;">
                  <div class="field" style="margin:0;">
                    <label style="font-size:11px;">Domain / Host</label>
                    <input class="input mono" data-idx="${idx}" data-field="host" value="${esc(s.host)}" placeholder="app.example.com" />
                  </div>
                  ${isNginxOrApache ? `
                  <div class="field" style="margin:0;">
                    <label style="font-size:11px;">Listen</label>
                    <input class="input mono" data-idx="${idx}" data-field="listen" value="${esc(s.listen)}" placeholder="${editor.server === 'apache' ? '*:80' : '80'}" />
                  </div>` : ''}
                  <div class="field" style="margin:0;">
                    <label style="font-size:11px;">Site Type</label>
                    <select class="select" data-idx="${idx}" data-field="mode">
                      <option value="proxy" ${s.mode === 'proxy' ? 'selected' : ''}>Reverse Proxy</option>
                      <option value="static" ${s.mode === 'static' ? 'selected' : ''}>Static Files</option>
                      <option value="redirect" ${s.mode === 'redirect' ? 'selected' : ''}>Redirect (301)</option>
                    </select>
                  </div>
                  <div class="field" style="margin:0;grid-column:span 2;min-width:200px;">
                    <label style="font-size:11px;">${s.mode === 'proxy' ? 'Upstream Backend URL' : s.mode === 'static' ? 'Document Root Path' : 'Redirect Destination URL'}</label>
                    <input class="input mono" data-idx="${idx}" data-field="target" value="${esc(s.target)}" placeholder="${s.mode === 'proxy' ? 'http://127.0.0.1:8080' : s.mode === 'static' ? '/var/www/html' : 'https://example.com'}" />
                  </div>
                  <div class="field" style="margin:0;">
                    <label style="font-size:11px;">HTTPS / TLS</label>
                    <select class="select" data-idx="${idx}" data-field="tls">
                      ${isFerronOrCaddy ? `<option value="auto" ${s.tls === 'auto' ? 'selected' : ''}>Automatic HTTPS</option>` : ''}
                      <option value="off" ${s.tls === 'off' ? 'selected' : ''}>${isFerronOrCaddy ? 'Disabled / HTTP only' : 'Off (HTTP)'}</option>
                      <option value="custom" ${s.tls === 'custom' ? 'selected' : ''}>Custom Cert &amp; Key</option>
                    </select>
                  </div>
                </div>
                ${s.tls === 'custom' ? `
                <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(220px,1fr));gap:8px;margin-bottom:8px;">
                  <div class="field" style="margin:0;">
                    <label style="font-size:11px;">Certificate Path (.pem/.crt)</label>
                    <input class="input mono" data-idx="${idx}" data-field="cert" value="${esc(s.cert)}" placeholder="/etc/ssl/certs/fullchain.pem" />
                  </div>
                  <div class="field" style="margin:0;">
                    <label style="font-size:11px;">Private Key Path (.key)</label>
                    <input class="input mono" data-idx="${idx}" data-field="key" value="${esc(s.key)}" placeholder="/etc/ssl/private/privkey.pem" />
                  </div>
                </div>` : ''}
                <div style="display:flex;gap:14px;flex-wrap:wrap;align-items:center;font-size:12px;">
                  <label style="display:inline-flex;align-items:center;gap:5px;cursor:pointer;">
                    <input type="checkbox" data-idx="${idx}" data-chk="compress" ${s.compress ? 'checked' : ''} /> Enable compression
                  </label>
                  ${s.mode === 'proxy' ? `
                  <label style="display:inline-flex;align-items:center;gap:5px;cursor:pointer;">
                    <input type="checkbox" data-idx="${idx}" data-chk="websocket" ${s.websocket ? 'checked' : ''} /> WebSocket upgrade headers
                  </label>` : ''}
                  ${(s.extraLines || []).length ? `<span class="badge mono" title="Unknown or custom lines are preserved verbatim on save">${s.extraLines.length} custom line(s) kept</span>` : ''}
                </div>
              </div>
            `).join('')}
          </div>`}
      <details style="margin-top:10px;">
        <summary style="cursor:pointer;font-size:12px;color:var(--text-muted);">Preview generated config (${esc(editor.format)})</summary>
        <pre class="mono" data-preview style="margin:6px 0 0;padding:10px;background:var(--bg);border:1px solid var(--border);border-radius:6px;font-size:11.5px;max-height:220px;overflow:auto;">${esc(serializeModel(editor.server, editor.model))}</pre>
      </details>
    `;
  }

  function render() {
    if (disposed || !lastData) return;
    const data = lastData;
    const servers = data.servers || [];
    const helperBadge = data.helper_available
      ? '<span class="badge ok">helper connected</span>'
      : '<span class="badge">helper read-only</span>';

    container.innerHTML = `
      <div class="toolbar">
        <button class="btn sm" data-refresh>Refresh</button>
        <button class="btn sm" data-new-for="ferron">+ New Ferron Site</button>
        <span style="margin-left:auto;display:flex;gap:6px;align-items:center;">
          ${helperBadge}
          <span class="badge ok mono">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}
      ${data.note ? `<div class="alert" style="color:var(--text-muted);">${esc(data.note)}</div>` : ''}
      <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(260px,1fr));gap:12px;margin-bottom:14px;">
        ${servers.map((s) => `
          <div class="card" style="padding:12px;">
            <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;margin-bottom:6px;">
              <strong>${esc(s.name)}</strong>
              <span class="badge ${s.active_state === 'active' ? 'ok' : ''}">${esc(s.installed ? s.active_state : 'not installed')}</span>
            </div>
            <div class="mono" style="font-size:11px;color:var(--text-muted);margin-bottom:6px;">
              ${s.binary ? esc(s.binary) : 'Binary not detected'}
              ${s.version ? `<br/>${esc(s.version)}` : ''}
            </div>
            ${s.notes ? `<div style="font-size:11.5px;color:var(--text-muted);margin-bottom:8px;">${esc(s.notes)}</div>` : ''}
            <div style="display:flex;gap:6px;flex-wrap:wrap;margin-bottom:8px;">
              ${s.installed ? `<button class="btn sm" data-new-for="${esc(s.id)}">+ New Site</button>` : ''}
              ${s.installed ? `<button class="btn sm" data-validate="${esc(s.id)}" data-mode="validate" data-vpath="${esc(s.configs?.[0]?.path || '')}">Check Syntax</button>` : ''}
              ${s.installed && s.supports_doctor ? `<button class="btn sm" data-validate="${esc(s.id)}" data-mode="doctor" data-vpath="${esc(s.configs?.[0]?.path || '')}">Doctor</button>` : ''}
              ${s.installed && data.helper_available ? `<button class="btn sm" data-reload="${esc(s.id)}">Reload</button>` : ''}
            </div>
            ${(s.configs || []).length
              ? `<div style="display:flex;flex-direction:column;gap:4px;">
                  ${s.configs.map((c) => `
                    <button class="btn sm" style="justify-content:space-between;text-align:left;" data-open="${esc(c.path)}" data-srv="${esc(s.id)}">
                      <span class="mono" style="overflow:hidden;text-overflow:ellipsis;">${esc(c.path)}</span>
                      <span class="mono" style="color:var(--text-muted);font-size:10.5px;">Edit · ${esc(c.format)} · ${esc(fmtSize(c.size))}</span>
                    </button>
                  `).join('')}
                </div>`
              : `<div style="font-size:11.5px;color:var(--text-muted);">No config files found.</div>`}
          </div>
        `).join('')}
      </div>
      ${checkOut ? `
        <div class="card" style="padding:12px;margin-bottom:14px;">
          <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;">
            <span class="mono" style="font-size:12px;">${esc(checkOut.command)}</span>
            <span class="badge ${checkOut.ok ? 'ok' : ''}">${checkOut.ok ? 'PASS' : 'FAILED'}</span>
          </div>
          <pre class="mono" style="margin:0;white-space:pre-wrap;font-size:11.5px;max-height:180px;overflow:auto;">${esc(checkOut.output || '(no output)')}</pre>
        </div>
      ` : ''}
      ${editor ? `
        <div class="card" style="padding:12px;">
          <div class="toolbar" style="margin-bottom:10px;">
            <span class="mono" style="font-size:12px;"><strong>${esc(editor.server)}</strong> · ${esc(editor.path)}</span>
            <div class="pill-row" role="group" aria-label="Editor mode">
              <button class="pill ${editor.mode === 'visual' ? 'active' : ''}" data-ed-mode="visual" ${editor.model?.supported ? '' : 'disabled title="Visual editor not supported for this file format"'}>Visual Editor</button>
              <button class="pill ${editor.mode === 'raw' ? 'active' : ''}" data-ed-mode="raw">Raw Config</button>
            </div>
            <span style="margin-left:auto;display:flex;gap:6px;flex-wrap:wrap;">
              <button class="btn sm" data-ed-validate>Check Saved</button>
              ${editor.server === 'ferron' ? '<button class="btn sm" data-ed-doctor>Doctor</button>' : ''}
              <button class="btn primary sm" data-ed-save ${data.helper_available && isAdmin ? '' : 'disabled title="Requires Admin + ferrohelm-helper"'}>Save &amp; Validate</button>
              <button class="btn sm" data-ed-save-reload ${data.helper_available && isAdmin ? '' : 'disabled title="Requires Admin + ferrohelm-helper"'}>Save &amp; Reload</button>
              <button class="btn sm" data-ed-close>Close</button>
            </span>
          </div>
          ${!editor.model?.supported && editor.model?.reason ? `<div class="alert" style="font-size:12px;color:var(--text-muted);margin-bottom:8px;">${esc(editor.model.reason)}</div>` : ''}
          ${editor.mode === 'visual' && editor.model?.supported
            ? renderVisualBody()
            : `<textarea data-ed-text class="mono" spellcheck="false" style="width:100%;min-height:280px;resize:vertical;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:6px;padding:10px;font-size:12px;line-height:1.45;"></textarea>`}
          <div style="font-size:11px;color:var(--text-muted);margin-top:8px;">
            Saves write atomically via <code>ferrohelm-helper</code> (creates <code>.bak</code> backup and automatically rolls back if syntax validation fails).
          </div>
        </div>
      ` : ''}
    `;

    // Bind raw textarea
    const ta = container.querySelector('[data-ed-text]');
    if (ta && editor) {
      ta.value = editor.content;
      ta.addEventListener('input', () => { editor.content = ta.value; });
    }

    // Bind visual form fields without full re-render on every keystroke
    const updatePreview = () => {
      syncRawFromVisual();
      const pre = container.querySelector('[data-preview]');
      if (pre && editor) pre.textContent = editor.content;
    };
    container.querySelectorAll('[data-field]').forEach((el) => {
      const idx = Number(el.dataset.idx);
      const field = el.dataset.field;
      const evt = el.tagName === 'SELECT' ? 'change' : 'input';
      el.addEventListener(evt, () => {
        if (!editor?.model?.sites?.[idx]) return;
        editor.model.sites[idx][field] = el.value;
        syncRawFromVisual();
        if (field === 'mode' || field === 'tls') render();
        else updatePreview();
      });
    });
    container.querySelectorAll('[data-chk]').forEach((el) => {
      const idx = Number(el.dataset.idx);
      const key = el.dataset.chk;
      el.addEventListener('change', () => {
        if (!editor?.model?.sites?.[idx]) return;
        editor.model.sites[idx][key] = el.checked;
        if (key === 'disabled') {
          editor.model.sites = sortSitesEnabledFirst(editor.model.sites);
          editor.confirmDeleteIdx = -1;
          syncRawFromVisual();
          render();
        } else {
          updatePreview();
        }
      });
    });
    container.querySelectorAll('[data-add-site]').forEach((btn) => {
      btn.addEventListener('click', () => {
        if (!editor?.model?.sites) return;
        const mode = btn.dataset.addSite;
        const target = mode === 'proxy' ? 'http://127.0.0.1:8080' : mode === 'static' ? '/var/www/html' : 'https://example.com';
        editor.model.sites = sortSitesEnabledFirst([
          ...editor.model.sites,
          newSite({ mode, target, tls: editor.server === 'ferron' || editor.server === 'caddy' ? 'auto' : 'off' }),
        ]);
        syncRawFromVisual();
        render();
      });
    });
    container.querySelectorAll('[data-del-ask]').forEach((btn) => {
      btn.addEventListener('click', () => { editor.confirmDeleteIdx = Number(btn.dataset.delAsk); render(); });
    });
    container.querySelector('[data-del-cancel]')?.addEventListener('click', () => { editor.confirmDeleteIdx = -1; render(); });
    container.querySelectorAll('[data-del-confirm]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const idx = Number(btn.dataset.delConfirm);
        editor.model.sites.splice(idx, 1);
        editor.confirmDeleteIdx = -1;
        syncRawFromVisual();
        render();
      });
    });

    // Mode switcher
    container.querySelectorAll('[data-ed-mode]').forEach((btn) => {
      btn.addEventListener('click', () => {
        if (!editor) return;
        const next = btn.dataset.edMode;
        if (next === editor.mode) return;
        if (next === 'raw') {
          syncRawFromVisual();
          editor.mode = 'raw';
        } else {
          editor.model = parseConfigToModel(editor.server, editor.format, editor.content);
          editor.mode = editor.model.supported ? 'visual' : 'raw';
        }
        render();
      });
    });

    // Top & server card actions
    container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; load(); });
    container.querySelectorAll('[data-new-for]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const srv = btn.dataset.newFor;
        const path = DEFAULT_CONFIG_PATH[srv] || '/etc/ferron.kdl';
        const fmt = srv === 'ferron' ? 'kdl' : srv === 'caddy' ? 'caddyfile' : 'conf';
        const seed = serializeModel(srv, {
          preamble: '',
          sites: [newSite({ host: 'app.example.com', mode: 'proxy', target: 'http://127.0.0.1:8080', tls: srv === 'ferron' || srv === 'caddy' ? 'auto' : 'off' })],
        });
        err = '';
        notice = `Created unsaved ${srv} site draft (${path}) — edit fields below before saving.`;
        openEditor(srv, path, fmt, seed);
      });
    });
    container.querySelectorAll('[data-open]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          const res = await ctx.apiFetch(`/api/m/web-proxy/config?path=${encodeURIComponent(btn.dataset.open)}`);
          openEditor(res.server || btn.dataset.srv, res.path, res.format || 'text', res.content || '');
        } catch (ex) { err = ex.message; render(); }
      });
    });
    container.querySelectorAll('[data-validate]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          checkOut = await ctx.apiFetch('/api/m/web-proxy/validate', {
            method: 'POST',
            json: { server: btn.dataset.validate, mode: btn.dataset.mode, path: btn.dataset.vpath || '' },
          });
        } catch (ex) { err = ex.message; }
        render();
      });
    });
    container.querySelectorAll('[data-reload]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          await ctx.apiFetch('/api/m/web-proxy/reload', { method: 'POST', json: { server: btn.dataset.reload } });
          notice = `Reload requested for ${btn.dataset.reload}.`;
        } catch (ex) { err = ex.message; }
        load();
      });
    });

    // Editor footer actions
    const doSave = async (reloadAfter) => {
      if (!editor) return;
      if (editor.mode === 'visual') syncRawFromVisual();
      err = ''; notice = '';
      try {
        const res = await ctx.apiFetch('/api/m/web-proxy/config', {
          method: 'POST',
          json: { server: editor.server, path: editor.path, content: editor.content, validate: true },
        });
        notice = `Saved ${res.path}${res.backup ? ` (backup: ${res.backup})` : ''}.`;
        if (reloadAfter) {
          await ctx.apiFetch('/api/m/web-proxy/reload', { method: 'POST', json: { server: editor.server } });
          notice += ` Reloaded ${editor.server}.`;
        }
        load();
      } catch (ex) { err = ex.message; render(); }
    };
    container.querySelector('[data-ed-close]')?.addEventListener('click', () => { editor = null; render(); });
    container.querySelector('[data-ed-validate]')?.addEventListener('click', async () => {
      if (!editor) return;
      err = ''; notice = '';
      try {
        checkOut = await ctx.apiFetch('/api/m/web-proxy/validate', {
          method: 'POST',
          json: { server: editor.server, mode: 'validate', path: editor.path },
        });
      } catch (ex) { err = ex.message; }
      render();
    });
    container.querySelector('[data-ed-doctor]')?.addEventListener('click', async () => {
      if (!editor) return;
      err = ''; notice = '';
      try {
        checkOut = await ctx.apiFetch('/api/m/web-proxy/validate', {
          method: 'POST',
          json: { server: 'ferron', mode: 'doctor', path: editor.path },
        });
      } catch (ex) { err = ex.message; }
      render();
    });
    container.querySelector('[data-ed-save]')?.addEventListener('click', () => doSave(false));
    container.querySelector('[data-ed-save-reload]')?.addEventListener('click', () => doSave(true));
  }

  async function maybeApplyExposeWizard() {
    let raw = null;
    try {
      raw = sessionStorage.getItem('fh-expose-port');
      if (raw) sessionStorage.removeItem('fh-expose-port');
    } catch {
      return;
    }
    if (!raw || !lastData) return;
    let payload;
    try {
      payload = JSON.parse(raw);
    } catch {
      return;
    }
    const port = Number(payload?.port || 0);
    if (!port || port > 65535) return;
    const proc = String(payload?.proc || '').replace(/[^A-Za-z0-9_-]/g, '');
    const servers = lastData.servers || [];
    const pick = ['ferron', 'caddy', 'nginx', 'apache']
      .map((id) => servers.find((s) => s.id === id && s.installed))
      .find(Boolean) || servers.find((s) => s.id === 'ferron');
    if (!pick) return;

    const srv = pick.id;
    const cfgPath = pick.configs?.[0]?.path || DEFAULT_CONFIG_PATH[srv] || '/etc/ferron.kdl';
    const fmt = pick.configs?.[0]?.format || (srv === 'ferron' ? 'kdl' : srv === 'caddy' ? 'caddyfile' : 'conf');
    let existing = '';
    if (pick.configs?.[0]?.path) {
      try {
        const res = await ctx.apiFetch(`/api/m/web-proxy/config?path=${encodeURIComponent(cfgPath)}`);
        existing = res.content || '';
      } catch {
        existing = '';
      }
    }
    const model = parseConfigToModel(srv, fmt, existing);
    const domain = `${proc ? proc.toLowerCase() : `app-${port}`}.example.com`;
    const draftSite = newSite({
      host: domain,
      mode: 'proxy',
      target: `http://127.0.0.1:${port}`,
      tls: srv === 'ferron' || srv === 'caddy' ? 'auto' : 'off',
      websocket: true,
    });
    if (model.supported) {
      model.sites.push(draftSite);
      editor = {
        server: srv,
        path: cfgPath,
        format: fmt,
        model,
        content: serializeModel(srv, model),
        mode: 'visual',
        confirmDeleteIdx: -1,
      };
    } else {
      const snippet = serializeModel(srv, { preamble: existing, sites: [draftSite] });
      editor = { server: srv, path: cfgPath, format: fmt, model, content: snippet, mode: 'raw', confirmDeleteIdx: -1 };
    }
    notice = `Reverse Proxy Wizard: exposing port ${port}${proc ? ` (${proc})` : ''} via ${pick.name}. Set your domain below and click Save & Reload.`;
    render();
    const hosts = container.querySelectorAll('[data-field="host"]');
    const lastHost = hosts[hosts.length - 1];
    if (lastHost) {
      lastHost.focus();
      lastHost.select();
    }
  }

  async function load() {
    try {
      lastData = await ctx.apiFetch('/api/m/web-proxy/overview');
      if (disposed) return;
      render();
      ctx.onRefreshModules?.();
      await maybeApplyExposeWizard();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }

  load();
  return () => { disposed = true; container.innerHTML = ''; };
}
