<script>
  import { onMount } from 'svelte';
  import { apiFetch, setCsrfToken } from './lib/api.js';
  import {
    DEFAULT_UI_PREFS,
    SIDEBAR_CATEGORIES,
    applyUiPrefs,
    loadCachedUiPrefs,
    moduleCategory,
    moduleIcon,
  } from './lib/prefs.js';
  import OverviewView from './views/OverviewView.svelte';
  import SpecsView from './views/SpecsView.svelte';
  import FleetView from './views/FleetView.svelte';
  import VitalsView from './views/VitalsView.svelte';
  import ProcessesView from './views/ProcessesView.svelte';
  import FilesView from './views/FilesView.svelte';
  import TerminalView from './views/TerminalView.svelte';
  import LogsView from './views/LogsView.svelte';
  import MarketView from './views/MarketView.svelte';
  import AuthView from './views/AuthView.svelte';
  import SettingsView from './views/SettingsView.svelte';
  import UpdatesView from './views/UpdatesView.svelte';
  import ExternalModuleView from './views/ExternalModuleView.svelte';
  import CommandPalette from './components/CommandPalette.svelte';
  import BrandMark from './components/BrandMark.svelte';

  const builtinNav = [
    { id: 'overview', category: 'Overview', label: 'Home & Doctor', icon: 'M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z' },
    { id: 'specs', category: 'Overview', label: 'System Specs', icon: 'M4 5h16v14H4zM8 9h8M8 13h5M8 17h3' },
    { id: 'fleet', category: 'Overview', label: 'Fleet Watch', icon: 'M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm-7.5 10h15M12 2a14 14 0 0 1 0 20M12 2a14 14 0 0 0 0 20' },
    { id: 'vitals', category: 'Observe', label: 'Vitals', icon: 'M3 12h4l2-7 4 14 2-7h6' },
    { id: 'processes', category: 'Observe', label: 'Processes', icon: 'M4 6h16M4 12h10M4 18h13' },
    { id: 'logs', category: 'Observe', label: 'Logs', icon: 'M6 4h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zm3 5h6m-6 4h6m-6 4h4' },
    { id: 'files', category: 'System', label: 'Files', icon: 'M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z' },
    { id: 'terminal', category: 'System', label: 'Terminal', icon: 'm4 8 5 4-5 4m7 0h9', adminOnly: true },
    { id: 'market', category: 'System', label: 'Modules', icon: 'M4 4h7v7H4zm9 0h7v7h-7zM4 13h7v7H4zm9 0h7v7h-7z' },
    { id: 'auth', category: 'Admin', label: 'Security', icon: 'M12 3 4 7v6c0 4.5 3.4 7.7 8 9 4.6-1.3 8-4.5 8-9V7z' },
    { id: 'updates', category: 'Admin', label: 'Updates', icon: 'M21 12a9 9 0 1 1-2.64-6.36M21 3v6h-6' },
    { id: 'settings', category: 'Admin', label: 'Settings', icon: 'M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6zm7.4-3a7.4 7.4 0 0 0-.1-1l2-1.6-2-3.4-2.4 1a7.3 7.3 0 0 0-1.7-1L14.8 3h-4l-.4 2.6a7.3 7.3 0 0 0-1.7 1l-2.4-1-2 3.4 2 1.6a7.4 7.4 0 0 0 0 2l-2 1.6 2 3.4 2.4-1c.5.4 1.1.8 1.7 1l.4 2.6h4l.4-2.6c.6-.2 1.2-.6 1.7-1l2.4 1 2-3.4-2-1.6c.1-.3.1-.7.1-1z' },
  ];

  // Apply cached UI preferences synchronously on first paint to avoid theme/font flash.
  const cachedPrefs = loadCachedUiPrefs();
  applyUiPrefs(cachedPrefs);

  let loading = $state(true);
  let initialized = $state(true);
  let session = $state(null);
  let sysMeta = $state({
    hostname: 'host',
    os: '',
    arch: '',
    version: '0.1.0',
    modules: [],
    vitals_interval_ms: 1500,
    process_interval_ms: 3000,
    session_idle_mins: 30,
    ...DEFAULT_UI_PREFS,
    ...cachedPrefs,
    module_categories: {},
    update_available: false,
    update_latest_tag: '',
    update_notify_banner: true,
  });
  let updateBannerDismissed = $state(false);
  let loadedBackendVersion = '';
  let newBackendVersion = $state('');
  let restartWatchTimer = null;
  let idleRemainingSec = $state(0);
  let idleDeadline = 0;
  let lastActLocal = 0;
  let lastActWrite = 0;
  let loggingOut = false;
  let externalModules = $state([]);
  const initRoute = parseHashRoute();
  let activeTab = $state(initRoute.tab);
  let logsUnit = $state(initRoute.unit);
  let mobileMenu = $state(false);
  let paletteOpen = $state(false);
  let acctMenuOpen = $state(false);
  let sseStatus = $state('idle');
  let toast = $state('');
  let themeChoice = $state(cachedPrefs.theme || 'dark');

  // Auth form
  let username = $state('admin');
  let password = $state('');
  let mfaChallenge = $state('');
  let mfaCode = $state('');
  let authErr = $state('');
  let authBusy = $state(false);

  function showToast(text) {
    toast = text;
    setTimeout(() => {
      if (toast === text) toast = '';
    }, 2800);
  }

  function parseHashRoute() {
    const raw = window.location.hash.replace(/^#\/?/, '').trim();
    const qIdx = raw.indexOf('?');
    const tab = qIdx >= 0 ? raw.slice(0, qIdx) : raw;
    const params = new URLSearchParams(qIdx >= 0 ? raw.slice(qIdx + 1) : '');
    return { tab, unit: params.get('unit') || '' };
  }

  function readHashTab() {
    return parseHashRoute().tab;
  }

  function isNavVisible(item) {
    if (['overview', 'specs', 'fleet', 'updates', 'settings'].includes(item.id)) return true;
    if (item.adminOnly && session?.role && session.role !== 'admin') return false;
    return sysMeta.modules.length === 0 || sysMeta.modules.includes(item.id);
  }

  const sidebarSections = $derived.by(() => {
    const integrated = sysMeta.sidebar_grouping !== 'separate';
    const overrides = sysMeta.module_categories || {};
    const sections = [];
    for (const cat of SIDEBAR_CATEGORIES) {
      const items = [];
      for (const b of builtinNav) {
        if (b.category === cat && isNavVisible(b)) {
          items.push({ ...b, tabId: b.id, isExternal: false });
        }
      }
      if (integrated) {
        for (const m of externalModules) {
          if (moduleCategory(m.id, overrides) === cat) {
            items.push({
              id: m.id,
              tabId: `ext:${m.id}`,
              label: m.name,
              icon: moduleIcon(m.id),
              isExternal: true,
              running: m.running,
              pid: m.pid,
            });
          }
        }
      }
      if (items.length) sections.push({ label: cat, items });
    }
    if (!integrated && externalModules.length) {
      sections.push({
        label: `External Modules (${externalModules.length})`,
        items: externalModules.map((m) => ({
          id: m.id,
          tabId: `ext:${m.id}`,
          label: m.name,
          icon: moduleIcon(m.id),
          isExternal: true,
          running: m.running,
          pid: m.pid,
        })),
      });
    }
    return sections;
  });

  const activeExternal = $derived(
    activeTab.startsWith('ext:')
      ? externalModules.find((m) => `ext:${m.id}` === activeTab) || null
      : null,
  );
  // Primitive derived strings prevent reactive object churn inside ExternalModuleView's $effect.
  const activeExtId = $derived(activeExternal ? activeExternal.id : '');
  const activeExtVersion = $derived(activeExternal ? activeExternal.version : '');
  const activeExtEntry = $derived(activeExternal ? activeExternal.ui_entry || 'ui.js' : 'ui.js');
  const currentTitle = $derived(
    activeExternal
      ? activeExternal.name
      : builtinNav.find((n) => n.id === activeTab)?.label || 'FerroHelm',
  );

  const PALETTE_KEYWORDS = {
    overview: 'home doctor health score sockets',
    specs: 'hardware cpu ram dmi motherboard nvme',
    fleet: 'nodes cluster peers multi',
    vitals: 'telemetry graphs charts temp temperature cpu ram disk',
    processes: 'task manager pid kill cpu memory',
    files: 'browse upload download bak diff',
    terminal: 'shell pty console ssh bash',
    logs: 'journald events audit tail',
    market: 'install modules bundles store github',
    auth: 'security users rbac role password 2fa totp tokens',
    updates: 'update upgrade release version changelog auto checker',
    settings: 'theme accent font port bind diagnostics',
    packages: 'pkg apt dpkg deb pacman apk dnf yum upgrade update',
    firewall: 'fw ufw nft nftables iptables fail2ban ports',
    shares: 'smb samba nfs exports cifs',
    storage: 'disk disks lsblk mount unmounted partition drive nvme ssd',
    network: 'nic ip dns route wol wake',
    services: 'systemd systemctl daemon units',
    containers: 'podman docker',
    apps: 'quadlet templates',
    'web-proxy': 'nginx ferron caddy apache vhost reverse proxy',
    power: 'reboot shutdown governor sysctl watchdog',
    scheduler: 'cron crontab timers',
    'metrics-history': 'rrd history graphs 24h 7d 30d',
    tunnels: 'wireguard tailscale cloudflared ssh',
    scripts: 'runbooks signed automation',
  };

  const paletteItems = $derived([
    ...builtinNav.filter(isNavVisible).map((n) => ({
      id: `nav:${n.id}`,
      tab: n.id,
      label: n.label,
      group: n.category,
      keywords: PALETTE_KEYWORDS[n.id] || '',
    })),
    ...externalModules.map((m) => ({
      id: `ext:${m.id}`,
      tab: `ext:${m.id}`,
      label: m.name,
      group: m.running ? `PID ${m.pid}` : moduleCategory(m.id, sysMeta.module_categories),
      keywords: `${m.id} ${PALETTE_KEYWORDS[m.id] || ''}`,
    })),
    { id: 'act:theme', action: 'theme', label: `Switch theme (current: ${themeChoice})`, group: 'Action', keywords: 'dark light' },
    { id: 'act:rail', action: 'rail', label: `${sysMeta.sidebar_compact ? 'Expand' : 'Collapse'} sidebar rail`, group: 'Action', keywords: 'sidebar compact' },
    ...(session?.role === 'admin'
      ? [{ id: 'act:bundle', action: 'bundle', label: 'Download Redacted Support Bundle (.tar.gz)', group: 'Action', keywords: 'diagnostics export' }]
      : []),
    { id: 'act:logout', action: 'logout', label: 'Sign Out', group: 'Action', keywords: 'exit leave' },
  ]);

  function onPaletteSelect(item) {
    if (item.tab) selectTab(item.tab);
    else if (item.action === 'theme') setTheme(themeChoice === 'dark' ? 'light' : 'dark');
    else if (item.action === 'rail') toggleCompactRail();
    else if (item.action === 'bundle') window.location.href = '/api/system/support-bundle';
    else if (item.action === 'logout') logout();
  }

  async function bootstrap() {
    loading = true;
    authErr = '';
    try {
      const info = await apiFetch('/api/auth/status');
      initialized = info.initialized;
      if (info.authenticated) {
        session = {
          user_id: info.user_id,
          username: info.username,
          role: info.role || 'admin',
          totp_enabled: Boolean(info.totp_enabled),
          created_at_ms: info.created_at_ms,
        };
        setCsrfToken(info.csrf_token);
        await loadMeta();
      } else {
        session = null;
        setCsrfToken('');
      }
    } catch (e) {
      authErr = e.message || 'Unable to reach FerroHelm backend';
    } finally {
      loading = false;
    }
  }

  async function loadExternalModules() {
    if (!sysMeta.modules?.includes('market')) {
      externalModules = [];
      return;
    }
    try {
      const data = await apiFetch('/api/modules/installed');
      const next = data.modules || [];
      const same =
        next.length === externalModules.length &&
        next.every((m, i) => {
          const prev = externalModules[i];
          return (
            prev &&
            prev.id === m.id &&
            prev.version === m.version &&
            prev.running === m.running &&
            prev.pid === m.pid &&
            prev.ui_entry === m.ui_entry
          );
        });
      if (!same) {
        externalModules = next;
      }
      if (activeTab.startsWith('ext:')) {
        const id = activeTab.slice(4);
        if (!next.some((m) => m.id === id)) selectTab('market');
      }
    } catch {
      // ignore if market endpoint unavailable
    }
  }

  async function loadMeta() {
    const meta = await apiFetch('/api/system/info');
    sysMeta = { ...DEFAULT_UI_PREFS, ...meta, module_categories: meta.module_categories || {} };
    themeChoice = sysMeta.theme || 'dark';
    applyUiPrefs(sysMeta);
    if (!activeTab) {
      activeTab = sysMeta.default_view || 'overview';
    }
    if (
      activeTab !== 'overview' &&
      activeTab !== 'specs' &&
      activeTab !== 'fleet' &&
      activeTab !== 'updates' &&
      activeTab !== 'settings' &&
      !activeTab.startsWith('ext:') &&
      meta.modules?.length &&
      !meta.modules.includes(activeTab)
    ) {
      selectTab('overview');
    }
    await loadExternalModules();
  }

  function applyLiveUiObject(updated) {
    sysMeta = { ...sysMeta, ...updated };
    if (updated.theme) themeChoice = updated.theme;
    applyUiPrefs(sysMeta);
  }

  function onSettingsApplied(updated) {
    applyLiveUiObject(updated);
    if (updated.module_categories) {
      sysMeta = { ...sysMeta, module_categories: { ...updated.module_categories } };
    }
  }

  function onCategoriesChanged(cats) {
    if (cats) {
      sysMeta = { ...sysMeta, module_categories: { ...cats } };
    } else {
      loadMeta();
    }
  }

  async function handleAuthSubmit(e) {
    e.preventDefault();
    authBusy = true;
    authErr = '';
    try {
      if (mfaChallenge) {
        const data = await apiFetch('/api/auth/login/totp', {
          method: 'POST',
          json: { mfa_challenge: mfaChallenge, code: mfaCode.trim() },
        });
        session = {
          user_id: data.user_id,
          username: data.username,
          role: data.role || 'admin',
          totp_enabled: Boolean(data.totp_enabled),
          created_at_ms: data.created_at_ms,
        };
        setCsrfToken(data.csrf_token);
        mfaChallenge = '';
        mfaCode = '';
        await loadMeta();
        return;
      }
      const endpoint = initialized ? '/api/auth/login' : '/api/auth/setup';
      const data = await apiFetch(endpoint, {
        method: 'POST',
        json: { username: username.trim(), password },
      });
      initialized = true;
      password = '';
      if (data.mfa_required) {
        mfaChallenge = data.mfa_challenge;
        return;
      }
      session = {
        user_id: data.user_id,
        username: data.username,
        role: data.role || 'admin',
        totp_enabled: Boolean(data.totp_enabled),
        created_at_ms: data.created_at_ms,
      };
      setCsrfToken(data.csrf_token);
      await loadMeta();
    } catch (err) {
      authErr = err.message;
    } finally {
      authBusy = false;
    }
  }

  async function logout(reasonMsg = 'Signed out safely.') {
    if (loggingOut) return;
    loggingOut = true;
    acctMenuOpen = false;
    try {
      await apiFetch('/api/auth/logout', { method: 'POST' });
    } catch {
      // ignore logout error when session already gone
    }
    session = null;
    mfaChallenge = '';
    mfaCode = '';
    idleRemainingSec = 0;
    setCsrfToken('');
    sseStatus = 'idle';
    loggingOut = false;
    showToast(typeof reasonMsg === 'string' ? reasonMsg : 'Signed out safely.');
  }

  function fmtIdleCountdown(sec) {
    const s = Math.max(0, Math.floor(sec));
    const h = Math.floor(s / 3600);
    const m = Math.floor((s % 3600) / 60);
    const r = s % 60;
    const pad = (n) => String(n).padStart(2, '0');
    return h > 0 ? `${h}:${pad(m)}:${pad(r)}` : `${pad(m)}:${pad(r)}`;
  }

  function resetIdleTimer(broadcast = true) {
    const mins = Number(sysMeta.session_idle_mins || 0);
    if (!session || mins <= 0) return;
    const now = Date.now();
    lastActLocal = now;
    idleDeadline = now + mins * 60_000;
    idleRemainingSec = mins * 60;
    if (broadcast && now - lastActWrite >= 3000) {
      lastActWrite = now;
      try {
        localStorage.setItem('fh-last-activity', String(now));
      } catch {
        // ignore storage restrictions
      }
    }
  }

  $effect(() => {
    const active = Boolean(session);
    const mins = Number(sysMeta.session_idle_mins || 0);
    if (!active || mins <= 0) {
      idleRemainingSec = 0;
      return;
    }
    resetIdleTimer(true);
    const onAct = () => {
      const now = Date.now();
      if (now - lastActLocal < 1000) return;
      resetIdleTimer(true);
    };
    const onStorage = (e) => {
      if (e.key === 'fh-last-activity' && e.newValue) {
        const ts = Number(e.newValue);
        if (Number.isFinite(ts) && ts > lastActLocal) {
          lastActLocal = ts;
          idleDeadline = ts + mins * 60_000;
          idleRemainingSec = Math.max(0, Math.ceil((idleDeadline - Date.now()) / 1000));
        }
      }
    };
    const tick = () => {
      const rem = Math.max(0, Math.ceil((idleDeadline - Date.now()) / 1000));
      idleRemainingSec = rem;
      if (rem <= 0) {
        clearInterval(timer);
        logout('Signed out due to inactivity.');
      }
    };
    const events = ['pointerdown', 'keydown', 'mousemove', 'scroll', 'wheel', 'touchstart'];
    events.forEach((ev) => window.addEventListener(ev, onAct, { passive: true }));
    window.addEventListener('storage', onStorage);
    const timer = setInterval(tick, 1000);
    return () => {
      clearInterval(timer);
      events.forEach((ev) => window.removeEventListener(ev, onAct));
      window.removeEventListener('storage', onStorage);
    };
  });

  function setTheme(choice) {
    themeChoice = choice;
    sysMeta = { ...sysMeta, theme: choice };
    applyUiPrefs(sysMeta);
  }

  function toggleCompactRail() {
    sysMeta = { ...sysMeta, sidebar_compact: !sysMeta.sidebar_compact };
    applyUiPrefs(sysMeta);
  }

  function selectTab(id, opts = {}) {
    activeTab = id;
    mobileMenu = false;
    acctMenuOpen = false;
    let targetHash = `#/${id}`;
    if (id === 'logs') {
      const nextUnit = (opts.unit || '').trim();
      logsUnit = nextUnit;
      if (nextUnit) {
        targetHash = `#/logs?unit=${encodeURIComponent(nextUnit)}`;
      }
    }
    if (window.location.hash !== targetHash) {
      window.location.hash = targetHash;
    }
  }

  async function checkBackendVersion() {
    try {
      const res = await fetch('/api/health', { cache: 'no-store' });
      if (!res.ok) return;
      const d = await res.json();
      const v = (d && typeof d.version === 'string' ? d.version : '').trim();
      if (!v) return;
      if (!loadedBackendVersion) {
        loadedBackendVersion = v;
      } else if (v !== loadedBackendVersion) {
        newBackendVersion = v;
        if (restartWatchTimer) {
          clearInterval(restartWatchTimer);
          restartWatchTimer = null;
        }
      }
    } catch {
      // backend may be restarting
    }
  }

  function startRestartWatch() {
    if (restartWatchTimer) clearInterval(restartWatchTimer);
    let tries = 0;
    restartWatchTimer = setInterval(() => {
      tries += 1;
      checkBackendVersion();
      if (tries >= 30 || newBackendVersion) {
        clearInterval(restartWatchTimer);
        restartWatchTimer = null;
      }
    }, 3000);
  }

  onMount(() => {
    bootstrap();
    checkBackendVersion();
    const onFocus = () => { if (!document.hidden) checkBackendVersion(); };
    const onUpdateStarted = () => startRestartWatch();
    const onUnauth = () => {
      session = null;
      acctMenuOpen = false;
      setCsrfToken('');
      sseStatus = 'idle';
    };
    const onHash = () => {
      const parsed = parseHashRoute();
      const next = parsed.tab || sysMeta.default_view || 'overview';
      if (parsed.tab === 'logs') logsUnit = parsed.unit;
      if (next !== activeTab) activeTab = next;
    };
    const onKey = (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k' && session) {
        e.preventDefault();
        paletteOpen = !paletteOpen;
      } else if (e.key === 'Escape') {
        paletteOpen = false;
        mobileMenu = false;
        acctMenuOpen = false;
      }
    };
    const onDocClick = (e) => {
      if (acctMenuOpen && !e.target?.closest?.('.acct-wrap')) {
        acctMenuOpen = false;
      }
    };
    const mq = window.matchMedia('(max-width: 760px)');
    const onMq = () => {
      mobileMenu = false;
    };
    mq.addEventListener('change', onMq);
    window.addEventListener('fh:unauthorized', onUnauth);
    window.addEventListener('hashchange', onHash);
    window.addEventListener('keydown', onKey);
    window.addEventListener('focus', onFocus);
    window.addEventListener('fh:update-started', onUpdateStarted);
    document.addEventListener('visibilitychange', onFocus);
    document.addEventListener('click', onDocClick);
    return () => {
      if (restartWatchTimer) clearInterval(restartWatchTimer);
      mq.removeEventListener('change', onMq);
      window.removeEventListener('fh:unauthorized', onUnauth);
      window.removeEventListener('hashchange', onHash);
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('focus', onFocus);
      window.removeEventListener('fh:update-started', onUpdateStarted);
      document.removeEventListener('visibilitychange', onFocus);
      document.removeEventListener('click', onDocClick);
    };
  });
</script>

{#if loading}
  <div class="auth-wrap">
    <div style="color: var(--text-muted);" class="mono">Starting FerroHelm…</div>
  </div>
{:else if !session}
  <div class="auth-wrap">
    <form class="auth-card" onsubmit={handleAuthSubmit}>
      <div class="brand-row" style="margin-bottom: 6px;">
        <BrandMark size={28} />
        <span>FerroHelm</span>
        <span class="brand-badge">v0.1</span>
      </div>
      <p style="margin: 0 0 20px; font-size: 12.5px; color: var(--text-muted);">
        {initialized ? 'Sign in to manage this node.' : 'First-run setup — create the administrator account.'}
      </p>
      {#if authErr}
        <div class="alert err">{authErr}</div>
      {/if}
      {#if mfaChallenge}
        <div class="field">
          <label for="fh-mfa">Authenticator Code or Recovery Code</label>
          <input id="fh-mfa" class="input mono" bind:value={mfaCode} autocomplete="one-time-code" placeholder="123456 or xxxx-xxxx" required />
        </div>
        <button class="btn primary" type="submit" disabled={authBusy} style="width: 100%; justify-content: center; padding: 8px 12px; margin-top: 6px;">
          {authBusy ? 'Verifying…' : 'Verify & Sign in'}
        </button>
        <button class="btn ghost sm" type="button" style="width: 100%; justify-content: center; margin-top: 8px;" onclick={() => { mfaChallenge = ''; mfaCode = ''; }}>
          Back to password
        </button>
      {:else}
        <div class="field">
          <label for="fh-user">Username</label>
          <input id="fh-user" class="input" bind:value={username} autocomplete="username" required />
        </div>
        <div class="field">
          <label for="fh-pass">{initialized ? 'Password' : 'Password (min 8 chars)'}</label>
          <input
            id="fh-pass"
            class="input"
            type="password"
            bind:value={password}
            minlength={initialized ? 1 : 8}
            autocomplete={initialized ? 'current-password' : 'new-password'}
            required
          />
        </div>
        <button class="btn primary" type="submit" disabled={authBusy} style="width: 100%; justify-content: center; padding: 8px 12px; margin-top: 6px;">
          {authBusy ? 'Authenticating…' : initialized ? 'Sign in' : 'Create Admin Account'}
        </button>
      {/if}
    </form>
  </div>
{:else}
  <div class="shell" class:compact-rail={sysMeta.sidebar_compact}>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="drawer-backdrop" class:open={mobileMenu} onclick={() => (mobileMenu = false)} onkeydown={(e) => { if (e.key === 'Escape') mobileMenu = false; }}></div>

    <aside class="sidebar" class:open={mobileMenu} aria-label="Sidebar">
      <div class="sidebar-head">
        <div class="brand-row" style="font-size: 14.5px;">
          <BrandMark size={22} />
          <span class="brand-label">FerroHelm</span>
        </div>
        <span class="badge mono sidebar-os-badge">{sysMeta.os || 'host'}</span>
      </div>

      <div class="host-meta">
        <span class="dot" class:ok={sseStatus === 'live'} class:warn={sseStatus === 'connecting'} class:err={sseStatus === 'error'}></span>
        <span class="mono host-name" style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap;">{sysMeta.hostname}</span>
      </div>

      <nav class="nav" aria-label="Modules">
        {#each sidebarSections as section (section.label)}
          <div class="nav-group">{section.label}</div>
          {#each section.items as item (item.tabId)}
            <button
              class="nav-item"
              class:active={activeTab === item.tabId}
              class:ext-hl={item.isExternal && sysMeta.highlight_external_modules}
              aria-current={activeTab === item.tabId ? 'page' : undefined}
              title={item.isExternal ? `${item.label} (External module · ${item.running ? `PID ${item.pid}` : '0 MB idle'})` : item.label}
              onclick={() => selectTab(item.tabId)}
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" style="flex-shrink: 0;" aria-hidden="true">
                <path d={item.icon} />
              </svg>
              <span class="nav-label" style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap;">{item.label}</span>
              {#if item.id === 'updates' && sysMeta.update_available && sysMeta.update_notify_banner}
                <span class="ext-run-dot" style="background: var(--accent);" title={`Update available: ${sysMeta.update_latest_tag || 'new release'}`}></span>
              {:else if item.isExternal && item.running}
                <span class="ext-run-dot" title={`Running (PID ${item.pid})`}></span>
              {:else if item.isExternal && sysMeta.highlight_external_modules}
                <span class="ext-pill">ext</span>
              {/if}
            </button>
          {/each}
        {/each}
      </nav>

      <div class="sidebar-foot">
        <span class="mono sidebar-ver" style="font-size: 11px; color: var(--text-dim);">v{sysMeta.version}</span>
        <button
          class="btn ghost sm"
          onclick={toggleCompactRail}
          title={sysMeta.sidebar_compact ? 'Expand sidebar' : 'Collapse sidebar'}
          aria-label={sysMeta.sidebar_compact ? 'Expand sidebar' : 'Collapse sidebar'}
        >
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d={sysMeta.sidebar_compact ? 'M9 18l6-6-6-6' : 'M15 18l-6-6 6-6'} />
          </svg>
        </button>
      </div>
    </aside>

    <div class="main">
      <header class="topbar">
        <div class="topbar-title">
          <button
            class="btn ghost sm mobile-menu-btn"
            onclick={() => (mobileMenu = !mobileMenu)}
            aria-label="Toggle navigation"
            aria-expanded={mobileMenu}
          >
            ☰
          </button>
          <span>{currentTitle}</span>
          {#if activeTab === 'vitals' && sseStatus === 'live'}
            <span class="badge ok">LIVE</span>
          {:else if activeExternal}
            <span class={`badge ${activeExternal.running ? 'ok' : ''}`}>
              {activeExternal.running ? `PID ${activeExternal.pid}` : '0 MB idle'}
            </span>
          {/if}
        </div>
        <div style="display: flex; align-items: center; gap: 10px;">
          <button class="btn ghost sm" onclick={() => (paletteOpen = true)} aria-label="Open command palette" title="Search (Ctrl+K)">
            <span class="kbd">Ctrl+K</span>
          </button>

          <div class="theme-seg" role="group" aria-label="Color theme">
            <button class={`theme-btn ${themeChoice === 'dark' ? 'active' : ''}`} onclick={() => setTheme('dark')} title="Dark theme" aria-label="Dark theme">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" />
              </svg>
            </button>
            <button class={`theme-btn ${themeChoice === 'light' ? 'active' : ''}`} onclick={() => setTheme('light')} title="Light theme" aria-label="Light theme">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <circle cx="12" cy="12" r="4" />
                <path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M4.93 19.07l1.41-1.41M17.66 6.34l1.41-1.41" />
              </svg>
            </button>
            <button class={`theme-btn ${themeChoice === 'system' ? 'active' : ''}`} onclick={() => setTheme('system')} title="Match system theme" aria-label="Match system theme">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <rect x="2" y="3" width="20" height="14" rx="2" />
                <path d="M8 21h8M12 17v4" />
              </svg>
            </button>
          </div>

          {#if Number(sysMeta.session_idle_mins || 0) > 0 && idleRemainingSec > 0}
            <button
              class={`btn ghost sm mono ${idleRemainingSec <= 30 ? 'err' : ''}`}
              style={`display:inline-flex;align-items:center;gap:4px;font-size:11.5px;padding:4px 8px;border:1px solid ${idleRemainingSec <= 30 ? 'var(--err, #ef4444)' : idleRemainingSec <= 120 ? 'var(--warn, #f59e0b)' : 'var(--border)'};color:${idleRemainingSec <= 30 ? 'var(--err, #ef4444)' : idleRemainingSec <= 120 ? 'var(--warn, #f59e0b)' : 'var(--text-muted)'};`}
              onclick={() => { resetIdleTimer(true); showToast('Session inactivity timer reset.'); }}
              title="Inactivity auto-logout countdown (resets on activity — click to reset now, configure in Settings)"
              aria-label={`Auto logout in ${fmtIdleCountdown(idleRemainingSec)}`}
            >
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <circle cx="12" cy="12" r="9" /><path d="M12 7v5l3 2" />
              </svg>
              <span>{fmtIdleCountdown(idleRemainingSec)}</span>
            </button>
          {/if}

          <div class="acct-wrap">
            <button
              class="acct-btn"
              onclick={() => (acctMenuOpen = !acctMenuOpen)}
              aria-haspopup="menu"
              aria-expanded={acctMenuOpen}
            >
              <span class="acct-avatar">{(session.username || 'A')[0]}</span>
              <span class="mono" style="font-size: 12px;">{session.username}</span>
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
                <path d="m6 9 6 6 6-6" />
              </svg>
            </button>
            {#if acctMenuOpen}
              <div class="acct-menu" role="menu">
                <div class="acct-head">
                  <div style="display: flex; align-items: center; justify-content: space-between; gap: 6px;">
                    <strong class="mono" style="font-size: 13px;">{session.username}</strong>
                    <span class="badge accent mono">{session.role || 'admin'}</span>
                  </div>
                  <div class="mono" style="font-size: 11px; color: var(--text-dim); margin-top: 2px;">
                    {sysMeta.hostname} · {sysMeta.arch}
                  </div>
                </div>
                <button class="acct-item" role="menuitem" onclick={() => selectTab('auth')}>
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9"><path d="M12 3 4 7v6c0 4.5 3.4 7.7 8 9 4.6-1.3 8-4.5 8-9V7z" /></svg>
                  <span>Security &amp; 2FA</span>
                </button>
                <button class="acct-item" role="menuitem" onclick={() => selectTab('updates')}>
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9"><path d="M21 12a9 9 0 1 1-2.64-6.36M21 3v6h-6" /></svg>
                  <span>Updates{sysMeta.update_available ? ' •' : ''}</span>
                </button>
                <button class="acct-item" role="menuitem" onclick={() => selectTab('settings')}>
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9"><circle cx="12" cy="12" r="3" /><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.6.85 1 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" /></svg>
                  <span>Settings</span>
                </button>
                {#if session?.role === 'admin'}
                  <a class="acct-item" role="menuitem" href="/api/system/support-bundle" download="ferrohelm-support-bundle.tar.gz" onclick={() => (acctMenuOpen = false)}>
                    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5M12 15V3" /></svg>
                    <span>Support Bundle</span>
                  </a>
                {/if}
                <div class="acct-divider"></div>
                <button class="acct-item danger" role="menuitem" onclick={() => logout()}>
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9"><path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4M16 17l5-5-5-5M21 12H9" /></svg>
                  <span>Sign out</span>
                </button>
              </div>
            {/if}
          </div>
        </div>
      </header>

      <main class="content" class:flush={activeTab === 'terminal'}>
        {#if Number(sysMeta.session_idle_mins || 0) > 0 && idleRemainingSec > 0 && idleRemainingSec <= 60}
          <div class="alert" style={`display:flex;align-items:center;gap:10px;flex-wrap:wrap;margin-bottom:12px;border-color:${idleRemainingSec <= 30 ? 'var(--err, #ef4444)' : 'var(--warn, #f59e0b)'};background:var(--warn-soft, var(--surface-elev));`}>
            <span style="flex:1;min-width:200px;">
              Signing out in <strong class="mono">{fmtIdleCountdown(idleRemainingSec)}</strong> due to inactivity.
            </span>
            <button class="btn primary sm" onclick={() => resetIdleTimer(true)}>Stay signed in</button>
          </div>
        {/if}
        {#if newBackendVersion}
          <div class="alert ok" style="display:flex;align-items:center;gap:10px;flex-wrap:wrap;margin-bottom:12px;">
            <span style="flex:1;min-width:200px;">
              FerroHelm updated to <strong class="mono">v{newBackendVersion}</strong> — reload to use the latest interface.
            </span>
            <button class="btn primary sm" onclick={() => window.location.reload()}>Reload UI</button>
          </div>
        {/if}
        {#if sysMeta.update_available && sysMeta.update_notify_banner && !updateBannerDismissed && activeTab !== 'updates'}
          <div class="alert" style="display:flex;align-items:center;gap:10px;flex-wrap:wrap;border-color:var(--accent);background:var(--surface-elev);margin-bottom:12px;">
            <span style="flex:1;min-width:200px;">
              FerroHelm update <strong class="mono">{sysMeta.update_latest_tag || 'available'}</strong> is ready.
            </span>
            <button class="btn primary sm" onclick={() => selectTab('updates')}>View Update</button>
            <button class="btn ghost sm" onclick={() => (updateBannerDismissed = true)}>Dismiss</button>
          </div>
        {/if}
        {#if activeTab === 'overview'}
          <OverviewView
            {session}
            hasWebProxy={externalModules.some((m) => m.id === 'web-proxy')}
            onNavigate={selectTab}
            onOpenPalette={() => (paletteOpen = true)}
          />
        {:else if activeTab === 'specs'}
          <SpecsView />
        {:else if activeTab === 'fleet'}
          <FleetView {session} />
        {:else if activeTab === 'vitals'}
          <VitalsView
            onStatus={(s) => (sseStatus = s)}
            intervalMs={sysMeta.vitals_interval_ms}
            tempUnit={sysMeta.temp_unit}
            defaultChartPoints={sysMeta.chart_points}
          />
        {:else if activeTab === 'processes'}
          <ProcessesView intervalMs={sysMeta.process_interval_ms} onOpenLogs={(u) => selectTab('logs', { unit: u })} />
        {:else if activeTab === 'files'}
          <FilesView />
        {:else if activeTab === 'terminal'}
          {#if session?.role === 'admin'}
            <TerminalView />
          {:else}
            <div class="card">
              <div class="alert err" style="margin-bottom:0;">
                Interactive PTY Terminal requires the <strong>admin</strong> role. Your account ({session?.username}) has role <code>{session?.role}</code>.
              </div>
            </div>
          {/if}
        {:else if activeTab === 'logs'}
          <LogsView initialUnit={logsUnit} />
        {:else if activeTab === 'market'}
          <MarketView
            {session}
            onRefreshModules={loadExternalModules}
            onOpenModule={(id) => selectTab(`ext:${id}`)}
            onCategoriesChanged={onCategoriesChanged}
          />
        {:else if activeTab === 'auth'}
          <AuthView {session} onLogout={logout} onTotpChanged={(v) => (session = { ...session, totp_enabled: v })} />
        {:else if activeTab === 'updates'}
          <UpdatesView
            {session}
            onStatusChanged={(upd) => {
              sysMeta = {
                ...sysMeta,
                update_available: Boolean(upd?.state?.update_available),
                update_latest_tag: upd?.state?.latest_tag || '',
                update_notify_banner: upd?.settings?.update_notify_banner ?? sysMeta.update_notify_banner,
              };
            }}
          />
        {:else if activeTab === 'settings'}
          <SettingsView {session} onApplied={onSettingsApplied} onPreview={applyLiveUiObject} />
        {:else if activeExtId}
          <ExternalModuleView
            modId={activeExtId}
            modVersion={activeExtVersion}
            uiEntry={activeExtEntry}
            role={session?.role || 'viewer'}
            onRefreshModules={loadExternalModules}
          />
        {/if}
      </main>
    </div>

    <CommandPalette
      open={paletteOpen}
      items={paletteItems}
      onSelect={onPaletteSelect}
      onClose={() => (paletteOpen = false)}
    />
  </div>
{/if}

{#if toast}
  <div class="toast-wrap" aria-live="polite">
    <div class="toast ok">{toast}</div>
  </div>
{/if}
