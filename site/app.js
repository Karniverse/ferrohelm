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
})();
