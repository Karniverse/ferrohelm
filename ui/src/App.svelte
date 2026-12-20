<script>
  import { onMount } from 'svelte';
  import { apiFetch, setCsrfToken } from './lib/api.js';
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
  import ExternalModuleView from './views/ExternalModuleView.svelte';
  import CommandPalette from './components/CommandPalette.svelte';

  const navGroups = [
    {
      label: 'Overview',
      items: [
        { id: 'overview', label: 'Home & Doctor', icon: 'M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z' },
        { id: 'specs', label: 'System Specs', icon: 'M4 5h16v14H4zM8 9h8M8 13h5M8 17h3' },
        { id: 'fleet', label: 'Fleet Watch', icon: 'M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm-7.5 10h15M12 2a14 14 0 0 1 0 20M12 2a14 14 0 0 0 0 20' },
      ],
    },
    {
      label: 'Observe',
      items: [
        { id: 'vitals', label: 'Vitals', icon: 'M3 12h4l2-7 4 14 2-7h6' },
        { id: 'processes', label: 'Processes', icon: 'M4 6h16M4 12h10M4 18h13' },
        { id: 'logs', label: 'Logs', icon: 'M6 4h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zm3 5h6m-6 4h6m-6 4h4' },
      ],
    },
    {
      label: 'System',
      items: [
        { id: 'files', label: 'Files', icon: 'M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z' },
        { id: 'terminal', label: 'Terminal', icon: 'm4 8 5 4-5 4m7 0h9', adminOnly: true },
        { id: 'market', label: 'Modules', icon: 'M4 4h7v7H4zm9 0h7v7h-7zM4 13h7v7H4zm9 0h7v7h-7z' },
      ],
    },
    {
      label: 'Admin',
      items: [
        { id: 'auth', label: 'Security', icon: 'M12 3 4 7v6c0 4.5 3.4 7.7 8 9 4.6-1.3 8-4.5 8-9V7z' },
        { id: 'settings', label: 'Settings', icon: 'M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6zm7.4-3a7.4 7.4 0 0 0-.1-1l2-1.6-2-3.4-2.4 1a7.3 7.3 0 0 0-1.7-1L14.8 3h-4l-.4 2.6a7.3 7.3 0 0 0-1.7 1l-2.4-1-2 3.4 2 1.6a7.4 7.4 0 0 0 0 2l-2 1.6 2 3.4 2.4-1c.5.4 1.1.8 1.7 1l.4 2.6h4l.4-2.6c.6-.2 1.2-.6 1.7-1l2.4 1 2-3.4-2-1.6c.1-.3.1-.7.1-1z' },
      ],
    },
  ];
  const flatNav = navGroups.flatMap((g) => g.items);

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
    theme: 'dark',
  });
  let externalModules = $state([]);
  let activeTab = $state(readHashTab());
  let mobileMenu = $state(false);
  let paletteOpen = $state(false);
  let sseStatus = $state('idle');
  let theme = $state(document.documentElement.dataset.theme || 'dark');

  // Auth form
  let username = $state('admin');
  let password = $state('');
  let mfaChallenge = $state('');
  let mfaCode = $state('');
  let authErr = $state('');
  let authBusy = $state(false);

  function readHashTab() {
    const h = window.location.hash.replace(/^#\/?/, '').trim();
    return h || 'overview';
  }

  function isNavVisible(item) {
    if (item.id === 'overview' || item.id === 'specs' || item.id === 'fleet' || item.id === 'settings') return true;
    if (item.adminOnly && session?.role && session.role !== 'admin') return false;
    return sysMeta.modules.length === 0 || sysMeta.modules.includes(item.id);
  }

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
      : flatNav.find((n) => n.id === activeTab)?.label || 'FerroHelm',
  );

  const paletteItems = $derived([
    ...flatNav.filter(isNavVisible).map((n) => ({ id: `nav:${n.id}`, tab: n.id, label: n.label, group: 'View' })),
    ...externalModules.map((m) => ({ id: `ext:${m.id}`, tab: `ext:${m.id}`, label: m.name, group: m.running ? `PID ${m.pid}` : '0 MB idle' })),
    { id: 'act:theme', action: 'theme', label: `Switch to ${theme === 'dark' ? 'Light' : 'Dark'} Theme`, group: 'Action' },
    { id: 'act:bundle', action: 'bundle', label: 'Download Redacted Support Bundle (.tar.gz)', group: 'Action' },
    { id: 'act:logout', action: 'logout', label: 'Sign Out', group: 'Action' },
  ]);

  function onPaletteSelect(item) {
    if (item.tab) selectTab(item.tab);
    else if (item.action === 'theme') toggleTheme();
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
    sysMeta = meta;
    if (!localStorage.getItem('fh-theme') && meta.theme) {
      if (meta.theme === 'system') {
        const light = window.matchMedia('(prefers-color-scheme: light)').matches;
        theme = light ? 'light' : 'dark';
      } else {
        theme = meta.theme;
      }
      document.documentElement.dataset.theme = theme;
    }
    if (
      activeTab !== 'overview' &&
      activeTab !== 'specs' &&
      activeTab !== 'fleet' &&
      activeTab !== 'settings' &&
      !activeTab.startsWith('ext:') &&
      meta.modules?.length &&
      !meta.modules.includes(activeTab)
    ) {
      selectTab('overview');
    }
    await loadExternalModules();
  }

  function onSettingsApplied(updated) {
    sysMeta = {
      ...sysMeta,
      vitals_interval_ms: updated.vitals_interval_ms,
      process_interval_ms: updated.process_interval_ms,
      theme: updated.theme,
    };
    theme = document.documentElement.dataset.theme || theme;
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

  async function logout() {
    try {
      await apiFetch('/api/auth/logout', { method: 'POST' });
    } catch {
      // ignore logout error when session already gone
    }
    session = null;
    mfaChallenge = '';
    mfaCode = '';
    setCsrfToken('');
    sseStatus = 'idle';
  }

  function toggleTheme() {
    theme = theme === 'dark' ? 'light' : 'dark';
    document.documentElement.dataset.theme = theme;
    localStorage.setItem('fh-theme', theme);
  }

  function selectTab(id) {
    activeTab = id;
    mobileMenu = false;
    const targetHash = `#/${id}`;
    if (window.location.hash !== targetHash) {
      window.location.hash = targetHash;
    }
  }

  onMount(() => {
    bootstrap();
    const onUnauth = () => {
      session = null;
      setCsrfToken('');
      sseStatus = 'idle';
    };
    const onHash = () => {
      const next = readHashTab();
      if (next !== activeTab) activeTab = next;
    };
    const onKey = (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k' && session) {
        e.preventDefault();
        paletteOpen = !paletteOpen;
      } else if (e.key === 'Escape') {
        paletteOpen = false;
        mobileMenu = false;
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
    return () => {
      mq.removeEventListener('change', onMq);
      window.removeEventListener('fh:unauthorized', onUnauth);
      window.removeEventListener('hashchange', onHash);
      window.removeEventListener('keydown', onKey);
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
        <svg width="24" height="24" viewBox="0 0 32 32" aria-hidden="true">
          <path d="M16 2 28 8v10c0 6-5.2 10.6-12 12C9.2 28.6 4 24 4 18V8z" fill="var(--surface-elev)" stroke="var(--accent)" stroke-width="2.4" />
          <path d="M11 13h10v2.6h-3.7V23h-2.6v-7.4H11z" fill="var(--text)" />
        </svg>
        <span>FerroHelm</span>
        <span class="brand-badge">v0.1</span>
      </div>
      <p style="margin: 0 0 20px; color: var(--text-muted); font-size: 12.5px;">
        {#if mfaChallenge}
          Enter the 6-digit code from your authenticator app or a single-use recovery code.
        {:else if initialized}
          Sign in to manage this node.
        {:else}
          First-run setup: create the local administrator account (stored as Argon2id hash).
        {/if}
      </p>

      {#if authErr}
        <div class="alert err">{authErr}</div>
      {/if}

      {#if mfaChallenge}
        <div class="field">
          <label for="fh-mfa">2FA / Recovery Code</label>
          <input id="fh-mfa" class="input mono" bind:value={mfaCode} autocomplete="one-time-code" required />
        </div>
        <button class="btn primary" type="submit" disabled={authBusy} style="width: 100%; justify-content: center; padding: 8px 12px; margin-top: 6px;">
          {authBusy ? 'Verifying…' : 'Verify Code'}
        </button>
        <button class="btn ghost sm" type="button" style="width: 100%; justify-content: center; margin-top: 6px;" onclick={() => { mfaChallenge = ''; mfaCode = ''; }}>
          Back to password login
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
  <div class="shell">
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="drawer-backdrop" class:open={mobileMenu} onclick={() => (mobileMenu = false)} onkeydown={(e) => { if (e.key === 'Escape') mobileMenu = false; }}></div>

    <aside class="sidebar" class:open={mobileMenu} aria-label="Sidebar">
      <div class="sidebar-head">
        <div class="brand-row" style="font-size: 14.5px;">
          <svg width="20" height="20" viewBox="0 0 32 32" aria-hidden="true">
            <path d="M16 2 28 8v10c0 6-5.2 10.6-12 12C9.2 28.6 4 24 4 18V8z" fill="var(--surface-elev)" stroke="var(--accent)" stroke-width="2.6" />
            <path d="M11 13h10v2.6h-3.7V23h-2.6v-7.4H11z" fill="var(--text)" />
          </svg>
          <span>FerroHelm</span>
        </div>
        <span class="badge mono">{sysMeta.os || 'host'}</span>
      </div>

      <div class="host-meta">
        <span class="dot" class:ok={sseStatus === 'live'} class:warn={sseStatus === 'connecting'} class:err={sseStatus === 'error'}></span>
        <span class="mono" style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap;">{sysMeta.hostname}</span>
      </div>

      <nav class="nav" aria-label="Modules">
        {#each navGroups as group (group.label)}
          {#if group.items.some(isNavVisible)}
            <div class="nav-group">{group.label}</div>
            {#each group.items.filter(isNavVisible) as item (item.id)}
              <button
                class="nav-item"
                class:active={activeTab === item.id}
                aria-current={activeTab === item.id ? 'page' : undefined}
                onclick={() => selectTab(item.id)}
              >
                <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                  <path d={item.icon} />
                </svg>
                <span>{item.label}</span>
              </button>
            {/each}
          {/if}
        {/each}

        {#if externalModules.length}
          <div class="nav-group">External Modules ({externalModules.length})</div>
          {#each externalModules as mod (mod.id)}
            <button
              class="nav-item"
              class:active={activeTab === `ext:${mod.id}`}
              aria-current={activeTab === `ext:${mod.id}` ? 'page' : undefined}
              onclick={() => selectTab(`ext:${mod.id}`)}
            >
              <span class="dot" class:ok={mod.running} title={mod.running ? `Running (PID ${mod.pid})` : 'Idle (0 MB)'}></span>
              <span style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap;">{mod.name}</span>
            </button>
          {/each}
        {/if}
      </nav>

      <div class="sidebar-foot">
        <button class="btn ghost sm" onclick={toggleTheme} title="Toggle theme" aria-label="Toggle theme">
          {theme === 'dark' ? 'Light' : 'Dark'}
        </button>
        <button class="btn ghost sm" onclick={logout}>Sign out</button>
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
        <div style="display: flex; align-items: center; gap: 8px;">
          <button class="btn ghost sm" onclick={() => (paletteOpen = true)} aria-label="Open command palette">
            <span class="kbd">Ctrl+K</span>
          </button>
          <span class="badge mono">{session.role || 'admin'}</span>
          <span class="mono" style="font-size: 11.5px; color: var(--text-muted);">{sysMeta.arch} · {session.username}</span>
        </div>
      </header>

      <main class="content" class:flush={activeTab === 'terminal'}>
        {#if activeTab === 'overview'}
          <OverviewView onNavigate={selectTab} onOpenPalette={() => (paletteOpen = true)} />
        {:else if activeTab === 'specs'}
          <SpecsView />
        {:else if activeTab === 'fleet'}
          <FleetView {session} />
        {:else if activeTab === 'vitals'}
          <VitalsView onStatus={(s) => (sseStatus = s)} intervalMs={sysMeta.vitals_interval_ms} />
        {:else if activeTab === 'processes'}
          <ProcessesView intervalMs={sysMeta.process_interval_ms} />
        {:else if activeTab === 'files'}
          <FilesView />
        {:else if activeTab === 'terminal'}
          <TerminalView />
        {:else if activeTab === 'logs'}
          <LogsView />
        {:else if activeTab === 'market'}
          <MarketView onRefreshModules={loadExternalModules} onOpenModule={(id) => selectTab(`ext:${id}`)} />
        {:else if activeTab === 'auth'}
          <AuthView {session} onLogout={logout} onTotpChanged={(v) => (session = { ...session, totp_enabled: v })} />
        {:else if activeTab === 'settings'}
          <SettingsView onApplied={onSettingsApplied} />
        {:else if activeExtId}
          <ExternalModuleView
            modId={activeExtId}
            modVersion={activeExtVersion}
            uiEntry={activeExtEntry}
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
