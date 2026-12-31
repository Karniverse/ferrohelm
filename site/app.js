(function () {
  // Theme switcher
  const themeBtn = document.getElementById('theme-toggle');
  if (themeBtn) {
    themeBtn.addEventListener('click', () => {
      const cur = document.documentElement.getAttribute('data-theme') || 'dark';
      const next = cur === 'light' ? 'dark' : 'light';
      document.documentElement.setAttribute('data-theme', next);
      try { localStorage.setItem('fh-site-theme', next); } catch (_) {}
    });
  }

  // Copy buttons (install box + code blocks)
  function flashCopied(btn) {
    const prev = btn.textContent;
    btn.textContent = 'Copied';
    btn.classList.add('copied');
    setTimeout(() => {
      btn.textContent = prev;
      btn.classList.remove('copied');
    }, 1500);
  }

  document.addEventListener('click', async (ev) => {
    const btn = ev.target.closest('[data-copy-target], [data-copy-text]');
    if (!btn) return;
    let text = btn.getAttribute('data-copy-text') || '';
    const sel = btn.getAttribute('data-copy-target');
    if (sel) {
      const el = document.querySelector(sel);
      text = el ? el.textContent.trim() : '';
    }
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      flashCopied(btn);
    } catch (_) {
      const ta = document.createElement('textarea');
      ta.value = text;
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      try { document.execCommand('copy'); flashCopied(btn); } catch (__) {}
      document.body.removeChild(ta);
    }
  });

  // Mobile docs drawer
  const menuBtn = document.getElementById('mobile-menu-toggle');
  const sidebar = document.getElementById('docs-sidebar');
  if (menuBtn && sidebar) {
    menuBtn.addEventListener('click', () => {
      const open = sidebar.classList.toggle('open');
      menuBtn.setAttribute('aria-expanded', open ? 'true' : 'false');
    });
    sidebar.addEventListener('click', (ev) => {
      if (ev.target.closest('a')) {
        sidebar.classList.remove('open');
        menuBtn.setAttribute('aria-expanded', 'false');
      }
    });
  }

  // Screenshot lightbox
  const lb = document.getElementById('lightbox');
  const lbImg = document.getElementById('lightbox-img');
  const lbCap = document.getElementById('lightbox-cap');
  const lbClose = document.getElementById('lightbox-close');
  function closeLightbox() {
    if (!lb) return;
    lb.classList.remove('open');
    lbImg.removeAttribute('src');
  }
  if (lb && lbImg) {
    document.addEventListener('click', (ev) => {
      const trigger = ev.target.closest('[data-lightbox-src]');
      if (!trigger) return;
      ev.preventDefault();
      lbImg.src = trigger.getAttribute('data-lightbox-src');
      lbImg.alt = trigger.getAttribute('data-lightbox-cap') || 'FerroHelm screenshot';
      if (lbCap) lbCap.textContent = trigger.getAttribute('data-lightbox-cap') || '';
      lb.classList.add('open');
    });
    lb.addEventListener('click', (ev) => {
      if (ev.target === lb) closeLightbox();
    });
    if (lbClose) lbClose.addEventListener('click', closeLightbox);
  }

  // Instant search modal
  const searchOpen = document.getElementById('search-open');
  const searchBackdrop = document.getElementById('search-backdrop');
  const searchInput = document.getElementById('search-input');
  const searchResults = document.getElementById('search-results');
  let searchIndex = null;

  async function ensureIndex() {
    if (searchIndex) return searchIndex;
    try {
      const res = await fetch('/search-index.json');
      if (res.ok) searchIndex = await res.json();
    } catch (_) {
      searchIndex = [];
    }
    return searchIndex || [];
  }

  function escapeHtml(s) {
    return String(s).replace(/[&<>"']/g, (c) => ({
      '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
    }[c]));
  }

  async function renderSearch(q) {
    if (!searchResults) return;
    const idx = await ensureIndex();
    const term = (q || '').trim().toLowerCase();
    const items = term
      ? idx.filter((entry) =>
          entry.title.toLowerCase().includes(term) ||
          entry.section.toLowerCase().includes(term) ||
          entry.text.toLowerCase().includes(term)
        ).slice(0, 12)
      : idx.slice(0, 8);
    if (!items.length) {
      searchResults.innerHTML = '<div class="search-empty">No matching documentation sections found.</div>';
      return;
    }
    searchResults.innerHTML = items.map((item) => {
      const snip = item.text.length > 130 ? item.text.slice(0, 127) + '…' : item.text;
      return `<a class="search-item" href="${escapeHtml(item.url)}">` +
        `<div class="meta">${escapeHtml(item.page)}</div>` +
        `<div class="title">${escapeHtml(item.title)}</div>` +
        (snip ? `<div class="snip">${escapeHtml(snip)}</div>` : '') +
        `</a>`;
    }).join('');
  }

  function openSearch() {
    if (!searchBackdrop || !searchInput) return;
    searchBackdrop.classList.add('open');
    searchInput.value = '';
    searchInput.focus();
    renderSearch('');
  }

  function closeSearch() {
    if (!searchBackdrop) return;
    searchBackdrop.classList.remove('open');
  }

  if (searchOpen) searchOpen.addEventListener('click', openSearch);
  if (searchBackdrop) {
    searchBackdrop.addEventListener('click', (ev) => {
      if (ev.target === searchBackdrop) closeSearch();
    });
  }
  if (searchInput) {
    searchInput.addEventListener('input', () => renderSearch(searchInput.value));
  }
  if (searchResults) {
    searchResults.addEventListener('click', (ev) => {
      if (ev.target.closest('a')) closeSearch();
    });
  }

  document.addEventListener('keydown', (ev) => {
    if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'k') {
      ev.preventDefault();
      if (searchBackdrop && searchBackdrop.classList.contains('open')) closeSearch();
      else openSearch();
    } else if (ev.key === 'Escape') {
      closeSearch();
      closeLightbox();
      if (sidebar) sidebar.classList.remove('open');
    }
  });

  // Active TOC highlight
  const tocLinks = Array.from(document.querySelectorAll('.toc-list a'));
  if (tocLinks.length && 'IntersectionObserver' in window) {
    const byId = new Map(tocLinks.map((a) => [a.getAttribute('href').slice(1), a]));
    const heads = Array.from(document.querySelectorAll('.prose h2[id], .prose h3[id]'));
    const obs = new IntersectionObserver((entries) => {
      for (const e of entries) {
        if (e.isIntersecting) {
          tocLinks.forEach((l) => l.classList.remove('active'));
          const hit = byId.get(e.target.id);
          if (hit) hit.classList.add('active');
        }
      }
    }, { rootMargin: '-80px 0px -70% 0px', threshold: 0 });
    heads.forEach((h) => obs.observe(h));
  }

  // Downloads page: hydrate exact release tags, file sizes, and standalone module URLs from GitHub API
  const dlRoot = document.getElementById('downloads-root');
  if (dlRoot) {
    const repo = dlRoot.getAttribute('data-repo') || 'Karniverse/ferrohelm';
    const badgeEl = document.getElementById('dl-release-badge');
    const mainRelEl = document.getElementById('dl-main-release-link');
    const modsRelEl = document.getElementById('dl-modules-release-link');
    const statusEl = document.getElementById('dl-mods-status');
    const filterEl = document.getElementById('dl-mod-filter');
    const pillBtns = Array.from(dlRoot.querySelectorAll('[data-dl-target]'));
    const modCards = Array.from(dlRoot.querySelectorAll('[data-mod-card]'));
    const modGroups = Array.from(dlRoot.querySelectorAll('[data-mod-group]'));

    let currentTarget = pillBtns[0]?.getAttribute('data-dl-target') || 'x86_64-unknown-linux-musl';
    let currentOs = pillBtns[0]?.getAttribute('data-dl-os') || 'linux';
    let modAssetMap = new Map(); // filename -> { url, size }
    let fallbackRelUrl = `https://github.com/${repo}/releases/latest`;
    let hydrated = false;

    function fmtBytes(n) {
      if (!n || n <= 0) return '';
      if (n < 1024 * 1024) return `${(n / 1024).toFixed(0)} KB`;
      return `${(n / (1024 * 1024)).toFixed(2)} MB`;
    }

    function applyFilterAndTarget() {
      const q = (filterEl?.value || '').trim().toLowerCase();
      let visible = 0;
      for (const card of modCards) {
        const id = card.getAttribute('data-mod-id');
        const supported = (card.getAttribute('data-mod-os') || '').split(',').map((s) => s.trim());
        const blob = card.getAttribute('data-mod-search') || '';
        const matchText = !q || blob.includes(q);
        card.style.display = matchText ? '' : 'none';
        if (matchText) visible += 1;

        const isSupported = supported.includes(currentOs);
        card.classList.toggle('dl-unsupported', !isSupported);
        const btn = card.querySelector('[data-mod-dl]');
        const szEl = card.querySelector('[data-mod-size]');
        if (!btn || !szEl) continue;

        if (!isSupported) {
          btn.setAttribute('aria-disabled', 'true');
          btn.classList.add('is-disabled');
          btn.removeAttribute('href');
          btn.textContent = `${supported.join(' / ')} only`;
          szEl.textContent = `Not built for ${currentOs}`;
        } else {
          btn.removeAttribute('aria-disabled');
          btn.classList.remove('is-disabled');
          const fname = `mod-${id}-${currentTarget}.tar.gz`;
          const hit = modAssetMap.get(fname);
          btn.setAttribute('href', hit ? hit.url : fallbackRelUrl);
          btn.textContent = 'Download .tar.gz';
          szEl.textContent = hit ? `${fmtBytes(hit.size)} · signed` : (hydrated ? 'See release page' : 'standalone .tar.gz');
        }
      }
      for (const g of modGroups) {
        const anyVis = Array.from(g.querySelectorAll('[data-mod-card]')).some((c) => c.style.display !== 'none');
        g.style.display = anyVis ? '' : 'none';
      }
      if (statusEl) {
        statusEl.textContent = hydrated
          ? `${visible} shown · ${currentTarget}`
          : `${visible} modules · ${currentTarget}`;
      }
    }

    pillBtns.forEach((btn) => {
      btn.addEventListener('click', () => {
        pillBtns.forEach((b) => {
          b.classList.remove('active');
          b.setAttribute('aria-selected', 'false');
        });
        btn.classList.add('active');
        btn.setAttribute('aria-selected', 'true');
        currentTarget = btn.getAttribute('data-dl-target') || currentTarget;
        currentOs = btn.getAttribute('data-dl-os') || currentOs;
        applyFilterAndTarget();
      });
    });

    if (filterEl) filterEl.addEventListener('input', applyFilterAndTarget);
    applyFilterAndTarget();

    (async () => {
      try {
        const r = await fetch(`https://api.github.com/repos/${repo}/releases/latest`, {
          headers: { Accept: 'application/vnd.github+json' },
        });
        if (!r.ok) return;
        const rel = await r.json();
        const tag = rel.tag_name || '';
        const pubDate = rel.published_at ? rel.published_at.slice(0, 10) : '';
        if (badgeEl && tag) badgeEl.textContent = `Latest stable · ${tag}${pubDate ? ` · ${pubDate}` : ''}`;
        if (mainRelEl && rel.html_url) {
          mainRelEl.href = rel.html_url;
          mainRelEl.textContent = `${tag} Release ↗`;
          fallbackRelUrl = rel.html_url;
        }

        const coreAssets = Array.isArray(rel.assets) ? rel.assets : [];
        for (const a of coreAssets) {
          if (a.name.startsWith('ferrohelm-') && (a.name.endsWith('.tar.gz') || a.name.endsWith('.zip'))) {
            for (const target of ['x86_64-unknown-linux-musl', 'aarch64-unknown-linux-musl', 'x86_64-pc-windows-msvc']) {
              if (a.name.includes(target)) {
                const link = dlRoot.querySelector(`[data-core-link="${target}"]`);
                const sz = dlRoot.querySelector(`[data-core-size="${target}"]`);
                if (link) {
                  link.href = a.browser_download_url;
                  link.textContent = `Download ${a.name.endsWith('.zip') ? '.zip' : '.tar.gz'} (${tag})`;
                }
                if (sz) sz.textContent = `${fmtBytes(a.size)} bundle`;
              }
            }
          }
          if (a.name.startsWith('mod-') && a.name.endsWith('.tar.gz')) {
            modAssetMap.set(a.name, { url: a.browser_download_url, size: a.size });
          }
        }

        // Prefer companion modules-<tag> release (v1.0.1+) when main release doesn't inline mod-*.tar.gz (zero extra 404 on v1.0.0).
        if (tag && modAssetMap.size === 0) {
          try {
            const mr = await fetch(`https://api.github.com/repos/${repo}/releases/tags/modules-${encodeURIComponent(tag)}`, {
              headers: { Accept: 'application/vnd.github+json' },
            });
            if (mr.ok) {
              const mrel = await mr.json();
              if (modsRelEl && mrel.html_url) {
                modsRelEl.href = mrel.html_url;
                modsRelEl.textContent = `modules-${tag} Release ↗`;
                fallbackRelUrl = mrel.html_url;
              }
              const mAssets = Array.isArray(mrel.assets) ? mrel.assets : [];
              if (mAssets.length) {
                modAssetMap = new Map();
                for (const a of mAssets) {
                  if (a.name.startsWith('mod-') && a.name.endsWith('.tar.gz')) {
                    modAssetMap.set(a.name, { url: a.browser_download_url, size: a.size });
                  }
                }
              }
            }
          } catch (_) {}
        }

        hydrated = true;
        applyFilterAndTarget();
      } catch (_) {}
    })();
  }
})();
