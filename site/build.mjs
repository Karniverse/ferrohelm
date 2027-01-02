#!/usr/bin/env node
// Zero-dependency static site builder for FerroHelm (Cloudflare Pages friendly).
// Reads README.md, docs/ARCHITECTURE.md, docs/MODULES.md, docs/brand/*, and docs/screenshots/*
// directly from the repo root so every GitHub push keeps the live site in sync.

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, '..');
const DIST = path.join(__dirname, 'dist');
const REPO_URL = 'https://github.com/Karniverse/ferrohelm';
const DEFAULT_SITE_URL = 'https://ferrohelm.karmukil.in';
const SITE_URL = (process.env.SITE_URL || DEFAULT_SITE_URL).replace(/\/+$/, '');
const INSTALL_CMD = 'curl -fsSL https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh | sudo sh';

const DOC_PAGES = [
  {
    key: 'readme',
    title: 'README',
    sidebarTitle: 'README',
    description: 'Overview, footprint benchmarks, quick install, build commands, and roadmap.',
    source: 'README.md',
    url: '/readme/',
    out: 'readme/index.html',
    group: 'Overview',
  },
  {
    key: 'architecture',
    title: 'Architecture Spec',
    sidebarTitle: 'Architecture',
    description: 'Two-tier module runtime, IPC framing, resource budgets, supply-chain verification, and privilege separation.',
    source: 'docs/ARCHITECTURE.md',
    url: '/docs/architecture/',
    out: 'docs/architecture/index.html',
    group: 'Documentation',
  },
  {
    key: 'modules',
    title: 'Module Catalog',
    sidebarTitle: 'Modules (30)',
    description: 'Complete reference of all 7 built-in modules and 23 signed downloadable modules.',
    source: 'docs/MODULES.md',
    url: '/docs/modules/',
    out: 'docs/modules/index.html',
    group: 'Documentation',
  },
  {
    key: 'brand',
    title: 'Brand Guidelines',
    sidebarTitle: 'Brand & Assets',
    description: 'Official Angled Dock (F4) mark, color tokens, asset index, and usage rules.',
    source: 'docs/brand/BRAND.md',
    url: '/docs/brand/',
    out: 'docs/brand/index.html',
    group: 'Documentation',
  },
];

function escapeHtml(s) {
  return String(s)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function stripMarkdown(s) {
  return String(s)
    .replace(/`([^`]*)`/g, '$1')
    .replace(/!\[([^\]]*)\]\([^)]+\)/g, '$1')
    .replace(/\[([^\]]+)\]\([^)]+\)/g, '$1')
    .replace(/[*_~]+/g, '')
    .replace(/<[^>]+>/g, '')
    .replace(/&amp;/g, '&')
    .replace(/\s+/g, ' ')
    .trim();
}

// GitHub-compatible slugify (preserves `--` when punctuation sits between spaces, e.g. "Goals & Footprint Targets").
function slugify(raw, seen) {
  const plain = stripMarkdown(raw).toLowerCase().replace(/[^a-z0-9\s-]/g, '').trim();
  let slug = plain.replace(/\s/g, '-');
  if (!slug) slug = 'section';
  const count = seen.get(slug) || 0;
  seen.set(slug, count + 1);
  return count === 0 ? slug : `${slug}-${count}`;
}

function rewriteLink(rawUrl, sourceFile) {
  const url = rawUrl.trim();
  if (!url || url.startsWith('#') || /^https?:\/\//i.test(url) || url.startsWith('mailto:')) {
    return url;
  }
  const [cleanPath, hashPart] = url.split('#');
  const hash = hashPart ? `#${hashPart}` : '';
  const dir = path.posix.dirname(sourceFile.replace(/\\/g, '/'));
  const resolved = path.posix.normalize(path.posix.join(dir === '.' ? '' : dir, cleanPath));

  const map = {
    'README.md': '/readme/',
    'docs/ARCHITECTURE.md': '/docs/architecture/',
    'docs/MODULES.md': '/docs/modules/',
    'docs/brand/BRAND.md': '/docs/brand/',
  };
  if (map[resolved]) return map[resolved] + hash;
  if (resolved.startsWith('docs/screenshots/')) {
    return '/assets/screenshots/' + resolved.slice('docs/screenshots/'.length);
  }
  if (resolved.startsWith('docs/brand/')) {
    return '/assets/brand/' + resolved.slice('docs/brand/'.length);
  }
  if (cleanPath.endsWith('/')) {
    return `${REPO_URL}/tree/main/${resolved}${hash}`;
  }
  return `${REPO_URL}/blob/main/${resolved}${hash}`;
}

function splitTableRow(line) {
  const trimmed = line.trim().replace(/^\|/, '').replace(/\|$/, '');
  const cells = [];
  let cur = '';
  for (let i = 0; i < trimmed.length; i++) {
    if (trimmed[i] === '\\' && trimmed[i + 1] === '|') {
      cur += '|';
      i++;
    } else if (trimmed[i] === '|') {
      cells.push(cur.trim());
      cur = '';
    } else {
      cur += trimmed[i];
    }
  }
  cells.push(cur.trim());
  return cells;
}

function isTableSeparator(line) {
  const t = line.trim();
  if (!t.includes('|') && !t.includes('-')) return false;
  const cells = splitTableRow(t);
  return cells.length > 0 && cells.every((c) => /^:?-{2,}:?$/.test(c));
}

function renderInline(text, sourceFile) {
  const tokens = [];
  const stash = (html) => {
    const id = `\u0000T${tokens.length}\u0000`;
    tokens.push(html);
    return id;
  };

  let s = text;
  // Code spans first so markdown characters inside stay literal.
  s = s.replace(/`([^`]+)`/g, (_, code) => stash(`<code>${escapeHtml(code)}</code>`));

  // Images
  s = s.replace(/!\[([^\]]*)\]\(([^)\s]+)(?:\s+"([^"]*)")?\)/g, (_, alt, src) => {
    const mapped = rewriteLink(src, sourceFile);
    const isLocalShot = mapped.startsWith('/assets/screenshots/');
    if (isLocalShot) {
      return stash(
        `<img src="${escapeHtml(mapped)}" alt="${escapeHtml(alt)}" loading="lazy" data-lightbox-src="${escapeHtml(mapped)}" data-lightbox-cap="${escapeHtml(alt)}" />`
      );
    }
    return stash(`<img src="${escapeHtml(mapped)}" alt="${escapeHtml(alt)}" loading="lazy" />`);
  });

  // Links
  s = s.replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (_, label, href) => {
    const mapped = rewriteLink(href, sourceFile);
    const ext = /^https?:\/\//i.test(mapped) ? ' target="_blank" rel="noopener noreferrer"' : '';
    const inner = renderInline(label, sourceFile);
    return stash(`<a href="${escapeHtml(mapped)}"${ext}>${inner}</a>`);
  });

  // Escape remaining text safely, then apply emphasis.
  s = escapeHtml(s);
  s = s.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
  s = s.replace(/~~([^~]+)~~/g, '<del>$1</del>');
  s = s.replace(/(^|[\s(])\*([^*\n]+)\*(?=[\s).,;:!?]|$)/g, '$1<em>$2</em>');
  s = s.replace(/(^|[\s(])_([^_\n]+)_(?=[\s).,;:!?]|$)/g, '$1<em>$2</em>');

  return s.replace(/\u0000T(\d+)\u0000/g, (_, i) => tokens[Number(i)]);
}

function renderMarkdown(md, sourceFile, pageUrl, pageLabel) {
  const lines = md.replace(/\r\n/g, '\n').split('\n');
  const seenSlugs = new Map();
  const toc = [];
  const searchChunks = [];
  let codeCounter = 0;
  let curSection = pageLabel;
  let curAnchor = pageUrl;
  let curBuf = [];

  const flushSearch = () => {
    const text = stripMarkdown(curBuf.join(' ')).slice(0, 600);
    if (text) {
      searchChunks.push({
        page: pageLabel,
        title: curSection,
        section: pageLabel,
        url: curAnchor,
        text,
      });
    }
    curBuf = [];
  };

  function parseBlocks(blockLines, startIdx = 0, stopTag = null) {
    const out = [];
    let i = startIdx;

    while (i < blockLines.length) {
      const line = blockLines[i];
      const trimmed = line.trim();

      if (stopTag && trimmed.toLowerCase() === `</${stopTag}>`) {
        return { html: out.join('\n'), nextIdx: i + 1 };
      }

      if (!trimmed) {
        i++;
        continue;
      }

      // README hero <picture> block inside <p align="center">
      if (/^<p\s+align="center">/i.test(trimmed)) {
        const chunk = [];
        while (i < blockLines.length) {
          chunk.push(blockLines[i]);
          if (/<\/p>/i.test(blockLines[i])) {
            i++;
            break;
          }
          i++;
        }
        const joined = chunk.join('\n');
        if (/<picture>/i.test(joined)) {
          const darkMatch = joined.match(/prefers-color-scheme:\s*dark[^"]*srcset="([^"]+)"/i);
          const lightMatch = joined.match(/prefers-color-scheme:\s*light[^"]*srcset="([^"]+)"/i);
          const altMatch = joined.match(/alt="([^"]+)"/i);
          const darkSrc = darkMatch ? rewriteLink(darkMatch[1], sourceFile) : '/assets/brand/ferrohelm-banner-dark.png';
          const lightSrc = lightMatch ? rewriteLink(lightMatch[1], sourceFile) : '/assets/brand/ferrohelm-banner-light.png';
          const alt = altMatch ? altMatch[1] : 'FerroHelm';
          out.push(
            `<div class="hero-banner-wrap">` +
              `<img class="theme-dark-only" src="${escapeHtml(darkSrc)}" alt="${escapeHtml(alt)}" />` +
              `<img class="theme-light-only" src="${escapeHtml(lightSrc)}" alt="${escapeHtml(alt)}" />` +
            `</div>`
          );
          continue;
        }
        if (/shields\.io/i.test(joined)) {
          const badgeRe = /<a\s+href="([^"]+)">\s*<img\s+src="([^"]+)"\s+alt="([^"]*)"\s*\/?>\s*<\/a>/gi;
          const badges = [];
          let m;
          while ((m = badgeRe.exec(joined)) !== null) {
            const href = rewriteLink(m[1], sourceFile);
            const ext = /^https?:\/\//i.test(href) ? ' target="_blank" rel="noopener noreferrer"' : '';
            badges.push(`<a href="${escapeHtml(href)}"${ext}><img src="${escapeHtml(m[2])}" alt="${escapeHtml(m[3])}" /></a>`);
          }
          if (badges.length) {
            out.push(`<div class="badge-row">${badges.join('\n')}</div>`);
            continue;
          }
        }
        out.push(`<p>${escapeHtml(stripMarkdown(joined))}</p>`);
        continue;
      }

      // <details><summary>...</summary>...</details>
      if (/^<details>/i.test(trimmed)) {
        i++;
        let summary = 'Details';
        if (i < blockLines.length && /<summary>/i.test(blockLines[i])) {
          const sm = blockLines[i].match(/<summary>([\s\S]*?)<\/summary>/i);
          if (sm) summary = sm[1].replace(/&amp;/g, '&').trim();
          i++;
        }
        const inner = parseBlocks(blockLines, i, 'details');
        i = inner.nextIdx;
        out.push(`<details><summary>${escapeHtml(summary)}</summary>\n${inner.html}\n</details>`);
        continue;
      }

      // Fenced code blocks
      const fence = trimmed.match(/^```([A-Za-z0-9_+-]*)/);
      if (fence) {
        const lang = fence[1] || 'text';
        const codeLines = [];
        i++;
        while (i < blockLines.length && !/^```\s*$/.test(blockLines[i].trim())) {
          codeLines.push(blockLines[i]);
          i++;
        }
        if (i < blockLines.length) i++;
        codeCounter++;
        const cid = `code-${codeCounter}`;
        out.push(
          `<div class="code-block">` +
            `<div class="code-head"><span>${escapeHtml(lang)}</span><button class="copy-btn" type="button" data-copy-target="#${cid}">Copy</button></div>` +
            `<pre><code id="${cid}">${escapeHtml(codeLines.join('\n'))}</code></pre>` +
          `</div>`
        );
        continue;
      }

      // Horizontal rule
      if (/^---+$/.test(trimmed)) {
        out.push('<hr />');
        i++;
        continue;
      }

      // Headings
      const hm = trimmed.match(/^(#{1,4})\s+(.*)$/);
      if (hm) {
        const level = hm[1].length;
        const rawText = hm[2].replace(/\s+#+$/, '').trim();
        const id = slugify(rawText, seenSlugs);
        if (level === 2 || level === 3) {
          toc.push({ level, id, title: stripMarkdown(rawText) });
        }
        if (level <= 3) {
          flushSearch();
          curSection = stripMarkdown(rawText);
          curAnchor = `${pageUrl}#${id}`;
        }
        out.push(
          `<h${level} id="${escapeHtml(id)}">${renderInline(rawText, sourceFile)}<a class="anchor" href="#${escapeHtml(id)}" aria-label="Link to ${escapeHtml(stripMarkdown(rawText))}">#</a></h${level}>`
        );
        i++;
        continue;
      }

      // Blockquote
      if (trimmed.startsWith('>')) {
        const qLines = [];
        while (i < blockLines.length && blockLines[i].trim().startsWith('>')) {
          qLines.push(blockLines[i].trim().replace(/^>\s?/, ''));
          i++;
        }
        const qText = qLines.join(' ');
        curBuf.push(qText);
        out.push(`<blockquote><p>${renderInline(qText, sourceFile)}</p></blockquote>`);
        continue;
      }

      // Tables
      if (trimmed.includes('|') && i + 1 < blockLines.length && isTableSeparator(blockLines[i + 1])) {
        const headerCells = splitTableRow(trimmed);
        i += 2;
        const rows = [];
        while (i < blockLines.length && blockLines[i].trim() && blockLines[i].trim().includes('|')) {
          rows.push(splitTableRow(blockLines[i]));
          i++;
        }
        curBuf.push(headerCells.join(' ') + ' ' + rows.map((r) => r.join(' ')).join(' '));
        const thead = `<thead><tr>${headerCells.map((c) => `<th>${renderInline(c, sourceFile)}</th>`).join('')}</tr></thead>`;
        const tbody = `<tbody>${rows.map((r) => `<tr>${r.map((c) => `<td>${renderInline(c, sourceFile)}</td>`).join('')}</tr>`).join('')}</tbody>`;
        out.push(`<div class="table-scroll"><table>${thead}${tbody}</table></div>`);
        continue;
      }

      // Unordered lists (supports one level of nested sub-lists and GitHub task checkboxes)
      if (/^[-*]\s+/.test(trimmed)) {
        const items = [];
        while (i < blockLines.length) {
          const cur = blockLines[i];
          if (/^[-*]\s+/.test(cur)) {
            items.push({ text: cur.replace(/^[-*]\s+/, ''), subs: [] });
            i++;
          } else if (/^\s{2,}[-*]\s+/.test(cur) && items.length > 0) {
            items[items.length - 1].subs.push(cur.trim().replace(/^[-*]\s+/, ''));
            i++;
          } else {
            break;
          }
        }
        const liHtml = items.map((item) => {
          curBuf.push(item.text);
          const task = item.text.match(/^\[([ xX])\]\s+([\s\S]*)$/);
          const subHtml = item.subs.length
            ? `<ul>${item.subs.map((sub) => {
                curBuf.push(sub);
                return `<li>${renderInline(sub, sourceFile)}</li>`;
              }).join('')}</ul>`
            : '';
          if (task) {
            const checked = task[1].toLowerCase() === 'x' ? ' checked' : '';
            return `<li class="task-item"><input type="checkbox" disabled${checked} /><div>${renderInline(task[2], sourceFile)}${subHtml}</div></li>`;
          }
          return `<li>${renderInline(item.text, sourceFile)}${subHtml}</li>`;
        }).join('\n');
        out.push(`<ul>${liHtml}</ul>`);
        continue;
      }

      // Ordered lists
      if (/^\d+\.\s+/.test(trimmed)) {
        const items = [];
        while (i < blockLines.length && /^\d+\.\s+/.test(blockLines[i].trim())) {
          items.push(blockLines[i].trim().replace(/^\d+\.\s+/, ''));
          i++;
        }
        curBuf.push(items.join(' '));
        out.push(`<ol>${items.map((it) => `<li>${renderInline(it, sourceFile)}</li>`).join('\n')}</ol>`);
        continue;
      }

      // Paragraph
      const pLines = [];
      while (i < blockLines.length) {
        const curT = blockLines[i].trim();
        if (!curT || /^```|^#{1,4}\s|^>|^---+$|^[-*]\s|^\d+\.\s|^<details>|^<p\s+align="center">/i.test(curT)) break;
        if (stopTag && curT.toLowerCase() === `</${stopTag}>`) break;
        if (curT.includes('|') && i + 1 < blockLines.length && isTableSeparator(blockLines[i + 1])) break;
        pLines.push(curT);
        i++;
      }
      const pText = pLines.join(' ');
      curBuf.push(pText);
      out.push(`<p>${renderInline(pText, sourceFile)}</p>`);
    }

    return { html: out.join('\n'), nextIdx: i };
  }

  const { html } = parseBlocks(lines, 0, null);
  flushSearch();
  return { html, toc, searchChunks };
}

function pageShell({ title, description, activeNav, canonicalPath, body, extraMeta = '', showMenuBtn = false, noindex = false }) {
  const fullUrl = `${SITE_URL}${canonicalPath}`;
  const ogImg = `${SITE_URL}/assets/brand/ferrohelm-social-preview.png`;
  const canon = noindex ? '' : `<link rel="canonical" href="${escapeHtml(fullUrl)}" />`;
  const robots = noindex ? 'noindex, nofollow' : 'index, follow';
  const navItem = (href, label, key) =>
    `<a href="${href}"${activeNav === key ? ' class="active"' : ''}>${escapeHtml(label)}</a>`;

  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>${escapeHtml(title)}</title>
  <meta name="description" content="${escapeHtml(description)}" />
  <meta name="robots" content="${robots}" />
  <meta property="og:type" content="website" />
  <meta property="og:site_name" content="FerroHelm" />
  <meta property="og:url" content="${escapeHtml(fullUrl)}" />
  <meta property="og:title" content="${escapeHtml(title)}" />
  <meta property="og:description" content="${escapeHtml(description)}" />
  <meta property="og:image" content="${escapeHtml(ogImg)}" />
  <meta name="twitter:card" content="summary_large_image" />
  <meta name="twitter:title" content="${escapeHtml(title)}" />
  <meta name="twitter:description" content="${escapeHtml(description)}" />
  <meta name="twitter:image" content="${escapeHtml(ogImg)}" />
  <meta name="theme-color" content="#0c0e11" />
  ${canon}
  <link rel="icon" href="/favicon.ico" sizes="any" />
  <link rel="icon" type="image/svg+xml" href="/assets/brand/ferrohelm-app-icon.svg" />
  <link rel="apple-touch-icon" href="/apple-touch-icon.png" />
  <link rel="manifest" href="/site.webmanifest" />
  <link rel="stylesheet" href="/styles.css" />
  <script src="/theme-init.js"></script>
  ${extraMeta}
</head>
<body>
  <header class="site-header">
    <div class="nav-inner">
      ${showMenuBtn ? `<button class="icon-btn mobile-menu-btn" id="mobile-menu-toggle" type="button" aria-label="Toggle documentation menu" aria-expanded="false">
        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M4 6h16M4 12h16M4 18h16"/></svg>
      </button>` : ''}
      <a class="brand-link" href="/">
        <img class="mark-dark" src="/assets/brand/ferrohelm-mark.svg" alt="" width="26" height="26" />
        <img class="mark-light" src="/assets/brand/ferrohelm-mark-light.svg" alt="" width="26" height="26" />
        <span>Ferro<span class="helm">Helm</span></span>
      </a>
      <nav class="nav-links" aria-label="Primary">
        ${navItem('/', 'Overview', 'home')}
        ${navItem('/readme/', 'README', 'readme')}
        ${navItem('/docs/', 'Docs', 'docs')}
        ${navItem('/docs/architecture/', 'Architecture', 'architecture')}
        ${navItem('/docs/modules/', 'Modules', 'modules')}
        ${navItem('/downloads/', 'Downloads', 'downloads')}
      </nav>
      <div class="nav-actions">
        <button class="search-btn" id="search-open" type="button" aria-label="Search documentation">
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>
          <span class="label">Search docs…</span>
          <kbd>Ctrl+K</kbd>
        </button>
        <button class="icon-btn" id="theme-toggle" type="button" aria-label="Toggle color theme" title="Toggle dark / light theme">
          <svg class="theme-dark-only" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2m-7.07-14.93 1.41 1.41m11.32 11.32 1.41 1.41M2 12h2m16 0h2m-14.93 7.07 1.41-1.41m11.32-11.32 1.41-1.41"/></svg>
          <svg class="theme-light-only" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M21 12.79A9 9 0 1 1 11.21 3a7 7 0 0 0 9.79 9.79Z"/></svg>
        </button>
        <a class="icon-btn" href="${REPO_URL}" target="_blank" rel="noopener noreferrer" aria-label="FerroHelm on GitHub" title="View on GitHub">
          <svg width="17" height="17" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M12 .5a12 12 0 0 0-3.79 23.4c.6.11.82-.26.82-.58v-2.04c-3.34.73-4.04-1.61-4.04-1.61-.55-1.39-1.34-1.76-1.34-1.76-1.09-.75.08-.73.08-.73 1.2.09 1.84 1.24 1.84 1.24 1.07 1.84 2.81 1.31 3.5 1 .11-.78.42-1.31.76-1.61-2.67-.3-5.47-1.33-5.47-5.93 0-1.31.47-2.38 1.24-3.22-.13-.3-.54-1.52.12-3.18 0 0 1-.32 3.3 1.23a11.5 11.5 0 0 1 6 0c2.29-1.55 3.29-1.23 3.29-1.23.66 1.66.25 2.88.12 3.18.77.84 1.24 1.91 1.24 3.22 0 4.61-2.81 5.63-5.48 5.92.43.37.81 1.1.81 2.22v3.29c0 .32.22.7.82.58A12 12 0 0 0 12 .5Z"/></svg>
        </a>
      </div>
    </div>
  </header>

  ${body}

  <footer class="site-footer">
    <div class="footer-inner">
      <div><strong>FerroHelm</strong> — Dual-licensed under <a href="${REPO_URL}/blob/main/LICENSE.md" target="_blank" rel="noopener noreferrer">MIT OR Apache-2.0</a>.</div>
      <div class="footer-links">
        <a href="/downloads/">Downloads</a>
        <a href="/readme/">README</a>
        <a href="/docs/architecture/">Architecture</a>
        <a href="/docs/modules/">Modules</a>
        <a href="/docs/brand/">Brand</a>
        <a href="${REPO_URL}/releases" target="_blank" rel="noopener noreferrer">Releases</a>
        <a href="${REPO_URL}" target="_blank" rel="noopener noreferrer">GitHub</a>
      </div>
    </div>
  </footer>

  <div class="lightbox" id="lightbox" role="dialog" aria-modal="true" aria-label="Screenshot preview">
    <button class="lightbox-close" id="lightbox-close" type="button" aria-label="Close preview">&times;</button>
    <img id="lightbox-img" alt="" />
    <div class="lightbox-cap" id="lightbox-cap"></div>
  </div>

  <div class="search-backdrop" id="search-backdrop" role="dialog" aria-modal="true" aria-label="Search documentation">
    <div class="search-dialog">
      <div class="search-input-row">
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>
        <input id="search-input" type="search" placeholder="Search README, Architecture, Modules, Brand…" autocomplete="off" />
        <span class="mono" style="font-size:11px;color:var(--text-dim);">ESC</span>
      </div>
      <div class="search-results" id="search-results"></div>
    </div>
  </div>

  <script src="/app.js" defer></script>
</body>
</html>
`;
}

function buildLandingPage() {
  const body = `
  <main>
    <section class="hero">
      <div class="container hero-grid">
        <div>
          <div class="eyebrow"><span class="pulse-dot"></span>Rust + Svelte 5 &middot; Linux &amp; Windows</div>
          <h1>Server control in <span>1.6&nbsp;MB</span>, zero idle RAM.</h1>
          <p class="hero-lead">
            FerroHelm is an ultra-lightweight, modular server dashboard built for low-RAM homelabs, single-board computers (<code>aarch64</code>), VPS nodes, and Windows servers — without Docker, Node runtimes, or heavy daemons.
          </p>
          <div class="cta-row">
            <a class="btn primary" href="/downloads/">
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3v12m0 0-4-4m4 4 4-4"/><path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/></svg>
              Downloads
            </a>
            <a class="btn" href="/docs/">Read Documentation</a>
            <a class="btn" href="/readme/">View Full README</a>
          </div>
          <div class="install-box">
            <code id="hero-install"><span class="prompt">$</span>${escapeHtml(INSTALL_CMD)}</code>
            <button class="copy-btn" type="button" data-copy-text="${escapeHtml(INSTALL_CMD)}">Copy</button>
          </div>
          <p class="install-hint">Interactive Linux setup wizard &middot; SHA-256 verified &middot; Hardened <code>systemd</code> socket activation.</p>
        </div>
        <button class="hero-preview" type="button" data-lightbox-src="/assets/screenshots/01-overview.png" data-lightbox-cap="FerroHelm Home, Doctor Score &amp; Live Socket Map">
          <div class="hero-preview-bar">
            <span class="win-dot"></span><span class="win-dot"></span><span class="win-dot"></span>
            <span class="label">ferrohelm &middot; overview</span>
          </div>
          <img src="/assets/screenshots/01-overview.png" alt="FerroHelm Home and Doctor Overview dashboard screenshot" width="1280" height="800" />
        </button>
      </div>
    </section>

    <div class="container">
      <div class="metrics-strip">
        <div class="metric-card">
          <div class="metric-val ok">1.6&ndash;1.8 MB</div>
          <div class="metric-label">Static Linux binary</div>
          <div class="metric-sub"><code>aarch64</code> &amp; <code>x86_64</code> musl (incl. UI)</div>
        </div>
        <div class="metric-card">
          <div class="metric-val ok">0&ndash;5.3 MB</div>
          <div class="metric-label">Idle RSS footprint</div>
          <div class="metric-sub">0 MB idle w/ <code>systemd</code> socket activation</div>
        </div>
        <div class="metric-card">
          <div class="metric-val accent">7 + 23</div>
          <div class="metric-label">Modular architecture</div>
          <div class="metric-sub">7 built-in + 23 signed on-demand modules</div>
        </div>
        <div class="metric-card">
          <div class="metric-val">0 MB</div>
          <div class="metric-label">Stopped module RAM</div>
          <div class="metric-sub">Auto-exits after idle timeout</div>
        </div>
      </div>

      <section class="section">
        <div class="section-head">
          <div>
            <h2>Built lean, hardened by default</h2>
            <p class="section-sub">Webmin and Cockpit-class server coverage without dragging gigabytes of runtimes onto your hardware.</p>
          </div>
        </div>
        <div class="feature-grid">
          <div class="feature-card">
            <div class="feature-icon">
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M12 2 3 7v5c0 5.5 3.8 10.6 9 12 5.2-1.4 9-6.5 9-12V7l-9-5Z"/><path d="m9 12 2 2 4-4"/></svg>
            </div>
            <h3>Ed25519-Signed Modules</h3>
            <p>Every external module is SHA-256 and Ed25519 verified against pinned keys with explicit capability manifests before spawn.</p>
          </div>
          <div class="feature-card">
            <div class="feature-icon">
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/></svg>
            </div>
            <h3>Privilege Separation</h3>
            <p>Core runs unprivileged; privileged Linux tasks route through an allowlisted socket-activated <code>ferrohelm-helper</code> daemon.</p>
          </div>
          <div class="feature-card">
            <div class="feature-icon">
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M3 12h4l3-7 4 14 3-7h4"/></svg>
            </div>
            <h3>Zero Idle Polling</h3>
            <p>Live SSE vitals and WebSocket PTY pause automatically when no browser tab is open, preserving battery and CPU cycles.</p>
          </div>
          <div class="feature-card">
            <div class="feature-icon">
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><rect x="4" y="4" width="6" height="6" rx="1"/><rect x="14" y="4" width="6" height="6" rx="1"/><rect x="4" y="14" width="6" height="6" rx="1"/><rect x="14" y="14" width="6" height="6" rx="1"/></svg>
            </div>
            <h3>Complete Server Stack</h3>
            <p>Manage services, Ferron/Nginx/Caddy, Podman Quadlets, storage, firewall, DNS, mail, backups, databases, tunnels, and VMs.</p>
          </div>
          <div class="feature-card">
            <div class="feature-icon">
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="9"/><path d="M12 8v4l2.5 2.5"/></svg>
            </div>
            <h3>Enterprise Auth &amp; Audit</h3>
            <p>Argon2id login, RBAC (<code>admin</code>/<code>operator</code>/<code>viewer</code>), RFC 6238 TOTP 2FA, Bearer tokens, and SHA-256 hash-chained audit logs.</p>
          </div>
          <div class="feature-card">
            <div class="feature-icon">
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M4 17 10 11 14 15 20 7"/><path d="M14 7h6v6"/></svg>
            </div>
            <h3>Smooth Embedded UI</h3>
            <p>Pre-gzipped Svelte 5 shell (57.2 KiB JS), DPR canvas spline charts, hardware specs, dark/light themes, and lazy <code>xterm.js</code>.</p>
          </div>
        </div>
      </section>

      <section class="section">
        <div class="section-head">
          <div>
            <h2>Inside FerroHelm</h2>
            <p class="section-sub">Click any screenshot to inspect full resolution.</p>
          </div>
        </div>
        <div class="shot-grid">
          <button class="shot-card" type="button" data-lightbox-src="/assets/screenshots/02-vitals.png" data-lightbox-cap="Live Vitals — smooth DPR canvas spline charts">
            <img src="/assets/screenshots/02-vitals.png" alt="Live Vitals smooth canvas charts" loading="lazy" width="1280" height="800" />
            <div class="shot-cap"><strong>Live Vitals</strong><span>Canvas spline charts</span></div>
          </button>
          <button class="shot-card" type="button" data-lightbox-src="/assets/screenshots/03-processes.png" data-lightbox-cap="Processes — Task Manager style grouping, threads &amp; resizable columns">
            <img src="/assets/screenshots/03-processes.png" alt="Processes view" loading="lazy" width="1280" height="800" />
            <div class="shot-cap"><strong>Processes</strong><span>Task Manager style</span></div>
          </button>
          <button class="shot-card" type="button" data-lightbox-src="/assets/screenshots/04-specs.png" data-lightbox-cap="System Specs — 1Panel-style hardware &amp; OS inventory">
            <img src="/assets/screenshots/04-specs.png" alt="System Specs hardware inventory" loading="lazy" width="1280" height="800" />
            <div class="shot-cap"><strong>System Specs</strong><span>Hardware inventory</span></div>
          </button>
          <button class="shot-card" type="button" data-lightbox-src="/assets/screenshots/05-modules-light.png" data-lightbox-cap="Modules &amp; Light Theme — 23 signed downloadable modules">
            <img src="/assets/screenshots/05-modules-light.png" alt="Modules catalog in light theme" loading="lazy" width="1280" height="800" />
            <div class="shot-cap"><strong>Modules (Light Theme)</strong><span>23 signed bundles</span></div>
          </button>
        </div>
      </section>

      <section class="section">
        <div class="section-head">
          <div>
            <h2>Documentation</h2>
            <p class="section-sub">Auto-generated directly from the repository Markdown on every push to <code>main</code>.</p>
          </div>
          <a class="btn" href="/docs/">Open Docs Hub</a>
        </div>
        <div class="doc-cards">
          ${DOC_PAGES.map((p) => `
            <a class="doc-card" href="${p.url}">
              <span class="tag">${escapeHtml(p.group)}</span>
              <strong>${escapeHtml(p.title)}</strong>
              <span class="desc">${escapeHtml(p.description)}</span>
            </a>`).join('')}
        </div>
      </section>
    </div>
  </main>`;

  const jsonLd = JSON.stringify({
    '@context': 'https://schema.org',
    '@type': 'SoftwareApplication',
    name: 'FerroHelm',
    description: 'Ultra-lightweight, cross-platform (Linux + Windows) modular server dashboard built in Rust and Svelte 5 with Ed25519-signed on-demand modules and zero idle polling.',
    url: `${SITE_URL}/`,
    downloadUrl: `${SITE_URL}/downloads/`,
    codeRepository: REPO_URL,
    operatingSystem: 'Linux, Windows',
    applicationCategory: 'UtilitiesApplication',
    license: `${REPO_URL}/blob/main/LICENSE.md`,
    image: `${SITE_URL}/assets/brand/ferrohelm-social-preview.png`,
    author: { '@type': 'Person', name: 'Karniverse', url: 'https://github.com/Karniverse' },
    offers: { '@type': 'Offer', price: '0', priceCurrency: 'USD' },
  }).replace(/</g, '\\u003c');

  return pageShell({
    title: 'FerroHelm — Ultra-Light Modular Server Dashboard',
    description: 'Cross-platform (Linux + Windows) modular server dashboard in Rust & Svelte 5. 1.6–1.8 MB static binary, 0–5.3 MB idle RAM, 7 core + 23 signed downloadable modules.',
    activeNav: 'home',
    canonicalPath: '/',
    extraMeta: `<script type="application/ld+json">${jsonLd}</script>`,
    body,
  });
}

function buildDocsHub() {
  const body = `
  <div class="docs-shell">
    ${renderSidebar('docs')}
    <main class="docs-main">
      <div class="breadcrumb"><a href="/">Home</a><span>/</span><span>Documentation</span></div>
      <article class="prose">
        <h1>FerroHelm Documentation</h1>
        <p>Everything below is compiled directly from the Markdown sources inside the <a href="${REPO_URL}" target="_blank" rel="noopener noreferrer">Karniverse/ferrohelm</a> repository, so changes pushed to <code>main</code> publish automatically via Cloudflare Pages.</p>
        <div class="doc-cards" style="grid-template-columns: repeat(2, minmax(0, 1fr)); margin: 24px 0 28px;">
          ${DOC_PAGES.map((p) => `
            <a class="doc-card" href="${p.url}">
              <span class="tag">${escapeHtml(p.source)}</span>
              <strong>${escapeHtml(p.title)}</strong>
              <span class="desc">${escapeHtml(p.description)}</span>
            </a>`).join('')}
        </div>
        <h2>Quick Install (Linux)</h2>
        <div class="code-block">
          <div class="code-head"><span>sh</span><button class="copy-btn" type="button" data-copy-text="${escapeHtml(INSTALL_CMD)}">Copy</button></div>
          <pre><code>${escapeHtml(INSTALL_CMD)}</code></pre>
        </div>
        <p>Use <strong>Search docs</strong> (<code>Ctrl+K</code>) in the header to jump directly to any section across README, Architecture, Modules, and Brand Guidelines.</p>
      </article>
    </main>
    <aside class="docs-toc" aria-label="On this page">
      <p class="toc-title">On this page</p>
      <ul class="toc-list">
        <li><a href="/readme/">README</a></li>
        <li><a href="/docs/architecture/">Architecture Spec</a></li>
        <li><a href="/docs/modules/">Module Catalog</a></li>
        <li><a href="/docs/brand/">Brand Guidelines</a></li>
      </ul>
    </aside>
  </div>`;

  return pageShell({
    title: 'Documentation — FerroHelm',
    description: 'Full FerroHelm documentation hub: README, architecture specification, module catalog, and brand guidelines.',
    activeNav: 'docs',
    canonicalPath: '/docs/',
    body,
    showMenuBtn: true,
  });
}

function renderSidebar(activeKey) {
  const groups = ['Overview', 'Documentation'];
  return `
  <aside class="docs-sidebar" id="docs-sidebar" aria-label="Documentation navigation">
    <div class="sidebar-group">
      <div class="sidebar-title">Start</div>
      <nav class="sidebar-nav">
        <a href="/">Landing Page</a>
        <a href="/downloads/"${activeKey === 'downloads' ? ' class="active"' : ''}>Downloads &amp; Modules</a>
        <a href="/docs/"${activeKey === 'docs' ? ' class="active"' : ''}>Docs Hub</a>
      </nav>
    </div>
    ${groups.map((g) => `
      <div class="sidebar-group">
        <div class="sidebar-title">${escapeHtml(g)}</div>
        <nav class="sidebar-nav">
          ${DOC_PAGES.filter((p) => p.group === g).map((p) =>
            `<a href="${p.url}"${activeKey === p.key ? ' class="active"' : ''}>${escapeHtml(p.sidebarTitle)}</a>`
          ).join('')}
        </nav>
      </div>`).join('')}
    <div class="sidebar-group">
      <div class="sidebar-title">Project</div>
      <nav class="sidebar-nav">
        <a href="${REPO_URL}" target="_blank" rel="noopener noreferrer">GitHub Repo &#8599;</a>
        <a href="${REPO_URL}/releases" target="_blank" rel="noopener noreferrer">Releases &#8599;</a>
        <a href="${REPO_URL}/blob/main/LICENSE.md" target="_blank" rel="noopener noreferrer">License &#8599;</a>
      </nav>
    </div>
  </aside>`;
}

function buildDocPage(page, idx, rendered) {
  const prev = idx > 0 ? DOC_PAGES[idx - 1] : null;
  const next = idx < DOC_PAGES.length - 1 ? DOC_PAGES[idx + 1] : null;
  const tocHtml = rendered.toc.length
    ? rendered.toc.map((t) =>
        `<li><a class="lvl-${t.level}" href="#${escapeHtml(t.id)}">${escapeHtml(t.title)}</a></li>`
      ).join('\n')
    : '<li><span style="font-size:12px;color:var(--text-dim);">No subsections</span></li>';

  const body = `
  <div class="docs-shell">
    ${renderSidebar(page.key)}
    <main class="docs-main">
      <div class="breadcrumb">
        <a href="/">Home</a><span>/</span><a href="/docs/">Docs</a><span>/</span><span>${escapeHtml(page.title)}</span>
      </div>
      <article class="prose">
        ${rendered.html}
      </article>
      <div class="edit-link-row">
        Source: <a href="${REPO_URL}/blob/main/${page.source}" target="_blank" rel="noopener noreferrer">${escapeHtml(page.source)} on GitHub &#8599;</a>
      </div>
      <nav class="doc-pager" aria-label="Document navigation">
        ${prev ? `<a class="pager-link prev" href="${prev.url}"><small>&larr; Previous</small><strong>${escapeHtml(prev.title)}</strong></a>` : '<span></span>'}
        ${next ? `<a class="pager-link next" href="${next.url}"><small>Next &rarr;</small><strong>${escapeHtml(next.title)}</strong></a>` : ''}
      </nav>
    </main>
    <aside class="docs-toc" aria-label="On this page">
      <p class="toc-title">On this page</p>
      <ul class="toc-list">${tocHtml}</ul>
    </aside>
  </div>`;

  return pageShell({
    title: `${page.title} — FerroHelm`,
    description: page.description,
    activeNav: page.key === 'brand' ? 'docs' : page.key,
    canonicalPath: page.url,
    body,
    showMenuBtn: true,
  });
}

const MODULE_GROUPS = [
  {
    title: 'Core OS Administration',
    sub: 'System services, disks, networking, firewall, users, packages, timers & power.',
    ids: ['services', 'storage', 'disk-usage', 'gpio', 'network', 'firewall', 'users', 'packages', 'scheduler', 'power'],
  },
  {
    title: 'Server & Self-Hosting Stack',
    sub: 'Reverse proxies, containers, VMs, shares, databases, DNS, mail, backups & apps.',
    ids: ['web-proxy', 'containers', 'vms', 'shares', 'databases', 'dns', 'mail', 'backups', 'apps'],
  },
  {
    title: 'Observability & Operations',
    sub: 'History charts, threshold alerts, encrypted tunnels & signed runbooks.',
    ids: ['metrics-history', 'alerts', 'tunnels', 'scripts'],
  },
];

const OFFICIAL_PUBKEY = 'f7743cde5d11e1f6d28252d69da1ff25a10012b69b2fb99f269a3ec04fd49f19';

function loadModuleManifests() {
  const modsDir = path.join(ROOT, 'modules');
  const map = new Map();
  if (!fs.existsSync(modsDir)) return map;
  for (const entry of fs.readdirSync(modsDir, { withFileTypes: true })) {
    if (!entry.isDirectory() || !entry.name.startsWith('mod-')) continue;
    const mfPath = path.join(modsDir, entry.name, 'manifest.json');
    if (!fs.existsSync(mfPath)) continue;
    try {
      const mf = JSON.parse(fs.readFileSync(mfPath, 'utf8'));
      if (mf && mf.id) map.set(mf.id, mf);
    } catch (_) {}
  }
  return map;
}

function buildDownloadsPage() {
  const manifests = loadModuleManifests();
  const used = new Set();
  const groups = MODULE_GROUPS.map((g) => {
    const items = g.ids.map((id) => manifests.get(id)).filter(Boolean);
    items.forEach((m) => used.add(m.id));
    return { ...g, items };
  }).filter((g) => g.items.length);

  const extras = Array.from(manifests.values()).filter((m) => !used.has(m.id)).sort((a, b) => a.id.localeCompare(b.id));
  if (extras.length) {
    groups.push({ title: 'Additional Modules', sub: 'Extra external modules in this repository.', items: extras });
  }

  const totalMods = manifests.size;
  const idxTargets = [
    { label: 'Linux x86_64', file: 'index-linux-x86_64.json', target: 'x86_64-unknown-linux-musl', os: 'linux' },
    { label: 'Linux ARM64', file: 'index-linux-aarch64.json', target: 'aarch64-unknown-linux-musl', os: 'linux' },
    { label: 'Windows x86_64', file: 'index-windows-x86_64.json', target: 'x86_64-pc-windows-msvc', os: 'windows' },
  ];

  const body = `
  <main class="container dl-page" id="downloads-root" data-repo="Karniverse/ferrohelm">
    <section class="dl-hero">
      <div class="eyebrow"><span class="pulse-dot"></span><span id="dl-release-badge">Latest stable release &middot; GitHub CDN</span></div>
      <h1>Downloads &amp; Modules</h1>
      <p class="hero-lead" style="max-width:68ch;">
        Grab standalone static core binaries, verify Ed25519 + SHA-256 checksums, or download individual signed <code>.tar.gz</code> module bundles categorized by platform and role.
      </p>
      <div class="cta-row" style="margin-bottom:0;">
        <a class="btn primary" id="dl-main-release-link" href="${REPO_URL}/releases/latest" target="_blank" rel="noopener noreferrer">Latest Core Release &#8599;</a>
        <a class="btn" id="dl-modules-release-link" href="${REPO_URL}/releases" target="_blank" rel="noopener noreferrer">Standalone Modules Release &#8599;</a>
        <a class="btn" href="/docs/modules/">Module Reference</a>
      </div>
    </section>

    <section class="section">
      <div class="section-head">
        <div>
          <h2>Core Server Binaries</h2>
          <p class="section-sub">Every archive bundles <code>ferrohelm</code>, <code>fh-sign</code>, <code>ferrohelm-helper</code> (Linux), and all ${totalMods} external modules (0 MB idle until opened).</p>
        </div>
      </div>
      <div class="dl-core-grid">
        <article class="dl-card">
          <div class="dl-card-head">
            <div>
              <span class="dl-pill">Linux &middot; x86_64</span>
              <h3>Static musl Archive</h3>
            </div>
            <span class="dl-size mono" data-core-size="x86_64-unknown-linux-musl">~1.8 MB core</span>
          </div>
          <p class="dl-desc">VPS nodes, Debian/Ubuntu/Alpine servers, homelab PCs &amp; laptops. Zero glibc runtime dependency.</p>
          <div class="dl-actions">
            <a class="btn primary dl-btn" data-core-link="x86_64-unknown-linux-musl" href="${REPO_URL}/releases/latest" target="_blank" rel="noopener noreferrer">Download .tar.gz</a>
          </div>
          <div class="dl-cmd-wrap">
            <code>${escapeHtml(INSTALL_CMD)}</code>
            <button class="copy-btn" type="button" data-copy-text="${escapeHtml(INSTALL_CMD)}">Copy</button>
          </div>
        </article>

        <article class="dl-card">
          <div class="dl-card-head">
            <div>
              <span class="dl-pill">Linux &middot; ARM64</span>
              <h3>aarch64 musl Archive</h3>
            </div>
            <span class="dl-size mono" data-core-size="aarch64-unknown-linux-musl">~1.6 MB core</span>
          </div>
          <p class="dl-desc">Orange Pi Zero 2W, Raspberry Pi 3/4/5, Armbian &amp; ARM cloud instances. Hardened <code>systemd</code> socket activation.</p>
          <div class="dl-actions">
            <a class="btn primary dl-btn" data-core-link="aarch64-unknown-linux-musl" href="${REPO_URL}/releases/latest" target="_blank" rel="noopener noreferrer">Download .tar.gz</a>
          </div>
          <div class="dl-cmd-wrap">
            <code>${escapeHtml(INSTALL_CMD + ' -s -- --modules all')}</code>
            <button class="copy-btn" type="button" data-copy-text="${escapeHtml(INSTALL_CMD + ' -s -- --modules all')}">Copy</button>
          </div>
        </article>

        <article class="dl-card">
          <div class="dl-card-head">
            <div>
              <span class="dl-pill">Windows &middot; x86_64</span>
              <h3>Native MSVC Zip</h3>
            </div>
            <span class="dl-size mono" data-core-size="x86_64-pc-windows-msvc">~1.5 MB core</span>
          </div>
          <p class="dl-desc">Windows 10/11 &amp; Windows Server. Includes ConPTY terminal, SCM services, Task Scheduler &amp; Event Log.</p>
          <div class="dl-actions">
            <a class="btn primary dl-btn" data-core-link="x86_64-pc-windows-msvc" href="${REPO_URL}/releases/latest" target="_blank" rel="noopener noreferrer">Download .zip</a>
          </div>
          <div class="dl-cmd-wrap">
            <code>.\\ferrohelm.exe --bind 127.0.0.1:9090</code>
            <button class="copy-btn" type="button" data-copy-text=".\\ferrohelm.exe --bind 127.0.0.1:9090">Copy</button>
          </div>
        </article>
      </div>

      <div class="dl-verify-strip">
        <div class="dl-verify-links">
          <a class="btn" id="dl-sha-link" href="${REPO_URL}/releases/latest/download/SHA256SUMS.txt" target="_blank" rel="noopener noreferrer">SHA256SUMS.txt</a>
          <a class="btn" id="dl-pub-link" href="${REPO_URL}/releases/latest/download/ferrohelm-official.pub" target="_blank" rel="noopener noreferrer">ferrohelm-official.pub</a>
        </div>
        <div class="dl-fp">
          <span class="label">Pinned Ed25519 pubkey</span>
          <code class="mono">${OFFICIAL_PUBKEY}</code>
          <button class="copy-btn" type="button" data-copy-text="${OFFICIAL_PUBKEY}">Copy</button>
        </div>
      </div>
    </section>

    <section class="section">
      <div class="section-head">
        <div>
          <h2>Marketplace Registry Indexes</h2>
          <p class="section-sub">Permanent URLs pointing to the latest stable signed module catalog (Ed25519 signatures embedded inline inside each JSON file).</p>
        </div>
      </div>
      <div class="dl-index-list">
        ${idxTargets.map((t) => {
          const url = `${REPO_URL}/releases/latest/download/${t.file}`;
          return `<div class="dl-index-row">
            <span class="dl-index-label">${escapeHtml(t.label)}</span>
            <code class="mono dl-index-url">${escapeHtml(url)}</code>
            <div class="dl-index-actions">
              <button class="copy-btn" type="button" data-copy-text="${escapeHtml(url)}">Copy</button>
              <a class="btn sm-site" href="${escapeHtml(url)}" target="_blank" rel="noopener noreferrer">JSON &#8599;</a>
            </div>
          </div>`;
        }).join('')}
      </div>
    </section>

    <section class="section">
      <div class="section-head dl-mods-head">
        <div>
          <h2>Standalone External Modules (${totalMods})</h2>
          <p class="section-sub">Install via <strong>Modules / Updates</strong> inside FerroHelm, <code>install.sh --modules id1,id2</code>, or download a single <code>.tar.gz</code> below and drag-and-drop it into the dashboard. Main releases stay clean (8 files) while module archives live on the companion <code>modules-v*</code> release.</p>
        </div>
      </div>

      <div class="dl-toolbar">
        <div class="dl-target-pills" role="tablist" aria-label="Target platform">
          ${idxTargets.map((t, i) =>
            `<button type="button" class="dl-target-pill${i === 0 ? ' active' : ''}" data-dl-target="${escapeHtml(t.target)}" data-dl-os="${escapeHtml(t.os)}" role="tab" aria-selected="${i === 0 ? 'true' : 'false'}">${escapeHtml(t.label)}</button>`
          ).join('')}
        </div>
        <input class="dl-filter" id="dl-mod-filter" type="search" placeholder="Filter ${totalMods} modules…" aria-label="Filter downloadable modules" autocomplete="off" />
        <span class="dl-status mono" id="dl-mods-status">Select a module or browse release</span>
      </div>

      ${groups.map((g) => `
        <div class="dl-mod-group" data-mod-group>
          <div class="dl-group-head">
            <h3>${escapeHtml(g.title)} <span class="dl-count mono">${g.items.length}</span></h3>
            <p>${escapeHtml(g.sub)}</p>
          </div>
          <div class="dl-mod-grid">
            ${g.items.map((m) => {
              const osList = Array.isArray(m.os) ? m.os : ['linux'];
              const searchBlob = `${m.id} ${m.name} ${m.description || ''} ${g.title}`.toLowerCase();
              return `<article class="dl-mod-card" data-mod-card data-mod-id="${escapeHtml(m.id)}" data-mod-os="${escapeHtml(osList.join(','))}" data-mod-search="${escapeHtml(searchBlob)}">
                <div class="dl-mod-top">
                  <div>
                    <strong>${escapeHtml(m.name)}</strong>
                    <code class="dl-mod-id">${escapeHtml(m.id)}</code>
                  </div>
                  <div class="dl-mod-badges">
                    ${osList.map((o) => `<span class="dl-os-badge">${escapeHtml(o)}</span>`).join('')}
                    <span class="dl-os-badge ok">0 MB idle</span>
                  </div>
                </div>
                <p>${escapeHtml(m.description || '')}</p>
                <div class="dl-mod-foot">
                  <span class="dl-size mono" data-mod-size="${escapeHtml(m.id)}">standalone .tar.gz</span>
                  <a class="btn sm-site" data-mod-dl="${escapeHtml(m.id)}" href="${REPO_URL}/releases" target="_blank" rel="noopener noreferrer">Download .tar.gz</a>
                </div>
              </article>`;
            }).join('')}
          </div>
        </div>
      `).join('')}
    </section>
  </main>`;

  return pageShell({
    title: 'Downloads & Modules — FerroHelm',
    description: `Direct binary downloads for Linux x86_64, Linux ARM64 (aarch64), and Windows x86_64, plus all ${totalMods} categorized standalone signed .tar.gz modules.`,
    activeNav: 'downloads',
    canonicalPath: '/downloads/',
    body,
  });
}

function build404() {
  const body = `
  <main class="not-found">
    <div>
      <h1>404</h1>
      <p style="color:var(--text-muted);margin:8px 0 22px;">That page does not exist in the FerroHelm docs.</p>
      <div class="cta-row" style="justify-content:center;">
        <a class="btn primary" href="/">Back to Home</a>
        <a class="btn" href="/docs/">Browse Docs</a>
      </div>
    </div>
  </main>`;
  return pageShell({
    title: '404 — FerroHelm',
    description: 'Page not found.',
    activeNav: '',
    canonicalPath: '/404.html',
    noindex: true,
    body,
  });
}

function writeOut(relPath, content) {
  const target = path.join(DIST, relPath);
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.writeFileSync(target, content, 'utf8');
}

function copyDir(src, dst) {
  fs.mkdirSync(dst, { recursive: true });
  for (const entry of fs.readdirSync(src, { withFileTypes: true })) {
    const s = path.join(src, entry.name);
    const d = path.join(dst, entry.name);
    if (entry.isDirectory()) copyDir(s, d);
    else fs.copyFileSync(s, d);
  }
}

function main() {
  fs.rmSync(DIST, { recursive: true, force: true });
  fs.mkdirSync(DIST, { recursive: true });

  // Static site chrome & security headers
  for (const file of ['styles.css', 'app.js', 'theme-init.js', '_headers']) {
    fs.copyFileSync(path.join(__dirname, file), path.join(DIST, file));
  }

  // Brand & screenshot assets from repo docs/
  copyDir(path.join(ROOT, 'docs', 'brand'), path.join(DIST, 'assets', 'brand'));
  copyDir(path.join(ROOT, 'docs', 'screenshots'), path.join(DIST, 'assets', 'screenshots'));

  // Root-level browser icons
  for (const icon of ['favicon.ico', 'apple-touch-icon.png', 'icon-192.png', 'icon-512.png', 'maskable-512.png']) {
    const src = path.join(ROOT, 'docs', 'brand', icon);
    if (fs.existsSync(src)) fs.copyFileSync(src, path.join(DIST, icon));
  }

  // Web manifest
  writeOut('site.webmanifest', JSON.stringify({
    name: 'FerroHelm',
    short_name: 'FerroHelm',
    description: 'Ultra-lightweight modular server dashboard in Rust & Svelte 5.',
    start_url: '/',
    display: 'standalone',
    background_color: '#0c0e11',
    theme_color: '#e07a3f',
    icons: [
      { src: '/icon-192.png', sizes: '192x192', type: 'image/png' },
      { src: '/icon-512.png', sizes: '512x512', type: 'image/png' },
      { src: '/maskable-512.png', sizes: '512x512', type: 'image/png', purpose: 'maskable' },
    ],
  }, null, 2));

  // Pages & search index
  const searchIndex = [
    {
      page: 'Landing',
      title: 'FerroHelm Overview & Quick Install',
      section: 'Landing',
      url: '/',
      text: 'Ultra-lightweight modular server dashboard in Rust and Svelte 5. 1.6-1.8 MB static musl binary, 0-5.3 MB idle RAM, 7 core and 23 signed downloadable modules. One-liner Linux installer.',
    },
    {
      page: 'Downloads',
      title: 'Direct Binary Downloads & Standalone Modules',
      section: 'Downloads',
      url: '/downloads/',
      text: 'Direct downloads for Linux x86_64 static musl tar.gz, Linux aarch64 ARM64 musl tar.gz, Windows x86_64 zip, SHA256SUMS.txt, ferrohelm-official.pub, index-linux-x86_64.json, and all 23 categorized standalone .tar.gz module bundles.',
    },
  ];

  writeOut('index.html', buildLandingPage());
  writeOut('downloads/index.html', buildDownloadsPage());
  writeOut('docs/index.html', buildDocsHub());

  DOC_PAGES.forEach((page, idx) => {
    const md = fs.readFileSync(path.join(ROOT, page.source), 'utf8');
    const rendered = renderMarkdown(md, page.source, page.url, page.title);
    writeOut(page.out, buildDocPage(page, idx, rendered));
    searchIndex.push(...rendered.searchChunks);
  });

  writeOut('search-index.json', JSON.stringify(searchIndex));
  writeOut('404.html', build404());

  const isoDate = (filePath) => {
    try { return fs.statSync(filePath).mtime.toISOString().slice(0, 10); }
    catch { return new Date().toISOString().slice(0, 10); }
  };
  const sitemapEntries = [
    { url: '/', prio: '1.0', freq: 'weekly', mod: isoDate(path.join(ROOT, 'README.md')) },
    { url: '/downloads/', prio: '0.9', freq: 'weekly', mod: isoDate(path.join(ROOT, 'site', 'build.mjs')) },
    { url: '/docs/', prio: '0.8', freq: 'weekly', mod: isoDate(path.join(ROOT, 'README.md')) },
    ...DOC_PAGES.map((p) => ({
      url: p.url,
      prio: p.key === 'readme' || p.key === 'modules' ? '0.8' : '0.7',
      freq: 'weekly',
      mod: isoDate(path.join(ROOT, p.source)),
    })),
  ];
  const xmlUrls = sitemapEntries.map((e) =>
    `  <url>\n    <loc>${escapeHtml(SITE_URL + e.url)}</loc>\n    <lastmod>${e.mod}</lastmod>\n    <changefreq>${e.freq}</changefreq>\n    <priority>${e.prio}</priority>\n  </url>`
  ).join('\n');
  writeOut(
    'sitemap.xml',
    `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${xmlUrls}\n</urlset>\n`
  );
  writeOut(
    'robots.txt',
    `User-agent: *\nAllow: /\n\nSitemap: ${SITE_URL}/sitemap.xml\n`
  );

  // llms.txt for AI search & coding assistant discovery (ChatGPT, Claude, Gemini, Perplexity)
  const modsMap = loadModuleManifests();
  const llmsMods = MODULE_GROUPS.map((g) => {
    const items = g.ids.map((id) => modsMap.get(id)).filter(Boolean);
    return `### ${g.title}\n` + items.map((m) => `- **${m.name}** (\`${m.id}\`): ${m.description || ''}`).join('\n');
  }).join('\n\n');
  writeOut('llms.txt', `# FerroHelm

> Ultra-lightweight, cross-platform (Linux + Windows) modular server dashboard built in Rust and Svelte 5. 1.6-1.8 MB static musl binary, 0 MB idle RSS with systemd socket activation, and 23 Ed25519-signed on-demand external modules.

- Website: ${SITE_URL}/
- Downloads & module catalog: ${SITE_URL}/downloads/
- GitHub Repository: ${REPO_URL}
- License: MIT OR Apache-2.0
- Linux one-liner installer: \`${INSTALL_CMD}\`
- Official Ed25519 pubkey: \`${OFFICIAL_PUBKEY}\`

## Documentation

- [Overview & Quick Install](${SITE_URL}/readme/): Benchmarks, install flags, release signing, and cross-compilation.
- [Architecture Spec](${SITE_URL}/docs/architecture/): Two-tier module runtime, IPC framing, privilege separation, and security model.
- [Module Catalog](${SITE_URL}/docs/modules/): All 7 built-in modules and 23 external downloadable modules.
- [Downloads](${SITE_URL}/downloads/): Direct binary archives (\`linux-x86_64\`, \`linux-aarch64\`, \`windows-x86_64\`), \`SHA256SUMS.txt\`, and standalone \`.tar.gz\` modules.

## Static Marketplace Indexes

- Linux x86_64: ${REPO_URL}/releases/latest/download/index-linux-x86_64.json
- Linux ARM64 (aarch64): ${REPO_URL}/releases/latest/download/index-linux-aarch64.json
- Windows x86_64: ${REPO_URL}/releases/latest/download/index-windows-x86_64.json

## External Modules (${modsMap.size})

${llmsMods}
`);

  const routes = sitemapEntries.map((e) => e.url);
  console.log(`Built FerroHelm site -> ${path.relative(ROOT, DIST)} (${routes.length} pages, ${searchIndex.length} search entries, sitemap + robots + llms.txt)`);
}

main();
