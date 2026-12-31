<script>
  import { onDestroy, onMount, tick } from 'svelte';

  let tabs = $state([]);
  let activeId = $state(null);
  let paneEls = $state({});
  let err = $state('');
  let xtermMod = null;
  let fitMod = null;
  let nextId = 1;
  let resizeObs = null;
  let stageEl = $state(null);

  async function ensureXterm() {
    if (xtermMod) return;
    const [xm, fm] = await Promise.all([
      import('@xterm/xterm'),
      import('@xterm/addon-fit'),
      import('@xterm/xterm/css/xterm.css'),
    ]);
    xtermMod = xm;
    fitMod = fm;
  }

  function safeFit(tab) {
    try {
      const el = paneEls[tab.id];
      if (!el || el.clientWidth < 20 || el.clientHeight < 20) return false;
      tab.fit.fit();
      return true;
    } catch {
      return false;
    }
  }

  function sendResize(tab) {
    if (tab.ws && tab.ws.readyState === WebSocket.OPEN && tab.term.cols >= 2 && tab.term.rows >= 2) {
      tab.ws.send(JSON.stringify({ type: 'resize', cols: tab.term.cols, rows: tab.term.rows }));
    }
  }

  function connectSocket(tab) {
    if (tab.ws && tab.ws.readyState <= WebSocket.OPEN) {
      tab.ws.close();
    }
    const proto = location.protocol === 'https:' ? 'wss' : 'ws';
    const cols = Math.max(20, tab.term.cols || 80);
    const rows = Math.max(5, tab.term.rows || 24);
    const ws = new WebSocket(`${proto}://${location.host}/api/terminal/ws?cols=${cols}&rows=${rows}`);
    ws.binaryType = 'arraybuffer';
    tab.ws = ws;
    tab.status = 'connecting';

    ws.onopen = () => {
      tab.status = 'connected';
      safeFit(tab);
      sendResize(tab);
      tab.term.focus();
    };
    ws.onmessage = (ev) => {
      if (ev.data instanceof ArrayBuffer) {
        tab.term.write(new Uint8Array(ev.data));
      } else {
        tab.term.write(ev.data);
      }
    };
    ws.onclose = (ev) => {
      tab.status = 'closed';
      if (!tab.disposed) {
        tab.term.write(`\r\n\x1b[38;5;209m[session closed (${ev.code})]\x1b[0m\r\n`);
      }
    };
    ws.onerror = () => {
      tab.status = 'error';
      if (!tab.disposed) {
        tab.term.write('\r\n\x1b[31m[websocket error — check session or proxy WS headers]\x1b[0m\r\n');
      }
    };
  }

  async function createTab() {
    err = '';
    try {
      await ensureXterm();
    } catch (e) {
      err = `Failed to load terminal bundle: ${e.message}`;
      return;
    }

    const id = nextId++;
    const term = new xtermMod.Terminal({
      cursorBlink: true,
      fontSize: 13,
      fontFamily: "'JetBrains Mono', 'Cascadia Code', ui-monospace, monospace",
      theme: {
        background: '#0a0c0f',
        foreground: '#e8ebf0',
        cursor: '#e07a3f',
        selectionBackground: 'rgba(224, 122, 63, 0.3)',
      },
    });
    const fit = new fitMod.FitAddon();
    term.loadAddon(fit);

    const rawTab = {
      id,
      label: `Shell ${id}`,
      ws: null,
      term,
      fit,
      status: 'connecting',
      disposed: false,
    };

    tabs = [...tabs, rawTab];
    const tab = tabs.find((t) => t.id === id);

    term.onData((data) => {
      if (tab.ws && tab.ws.readyState === WebSocket.OPEN) {
        tab.ws.send(JSON.stringify({ type: 'input', data }));
      }
    });

    activeId = id;
    await tick();

    // Open xterm into its persistent DOM container FIRST so DSR (\x1b[6n]) and input
    // handlers are live before the WebSocket / ConPTY handshake begins!
    const el = paneEls[id];
    if (!el) {
      err = 'Terminal mount container missing.';
      return;
    }
    term.open(el);
    await new Promise((r) => requestAnimationFrame(r));
    safeFit(tab);
    connectSocket(tab);
  }

  async function selectTab(id) {
    activeId = id;
    await tick();
    const tab = tabs.find((t) => t.id === id);
    if (tab) {
      requestAnimationFrame(() => {
        safeFit(tab);
        sendResize(tab);
        tab.term.focus();
      });
    }
  }

  function closeTab(id) {
    const t = tabs.find((x) => x.id === id);
    if (t) {
      t.disposed = true;
      t.ws?.close();
      t.term.dispose();
    }
    delete paneEls[id];
    tabs = tabs.filter((x) => x.id !== id);
    if (activeId === id) {
      activeId = tabs.at(-1)?.id ?? null;
    }
  }

  onMount(() => {
    resizeObs = new ResizeObserver(() => {
      const tab = tabs.find((t) => t.id === activeId);
      if (tab && safeFit(tab)) {
        sendResize(tab);
      }
    });
    if (stageEl) resizeObs.observe(stageEl);
  });

  onDestroy(() => {
    resizeObs?.disconnect();
    for (const t of tabs) {
      t.disposed = true;
      t.ws?.close();
      t.term.dispose();
    }
  });
</script>

<div style="display: flex; align-items: center; gap: 6px; padding: 8px 12px; border-bottom: 1px solid var(--border); background: var(--surface);">
  {#each tabs as tab (tab.id)}
    <div style="display: inline-flex; align-items: center; gap: 4px;">
      <button
        class="btn sm"
        class:primary={activeId === tab.id}
        onclick={() => selectTab(tab.id)}
      >
        <span class="dot" class:ok={tab.status === 'connected'} class:warn={tab.status === 'connecting'} class:err={tab.status === 'error'}></span>
        {tab.label}
      </button>
      <button class="btn ghost sm" onclick={() => closeTab(tab.id)} aria-label={`Close ${tab.label}`}>×</button>
    </div>
  {/each}
  <button class="btn sm" onclick={createTab} style="margin-left: 4px;">{tabs.length ? '+ New Shell' : 'Launch Terminal'}</button>
  {#if activeId && tabs.find((t) => t.id === activeId)?.status !== 'connected'}
    <button class="btn sm" onclick={() => { const t = tabs.find((x) => x.id === activeId); if (t) connectSocket(t); }}>Reconnect</button>
  {/if}
  {#if err}
    <span style="color: var(--err); font-size: 12px; margin-left: auto;">{err}</span>
  {/if}
</div>

<div bind:this={stageEl} style="flex: 1; background: #0a0c0f; padding: 6px; min-height: 0; position: relative; overflow: hidden;">
  {#if !tabs.length}
    <div style="height: 100%; display: grid; place-items: center; padding: 24px;">
      <div style="max-width: 420px; width: 100%; background: var(--surface); border: 1px solid var(--border-strong); border-radius: 12px; padding: 26px; text-align: center;">
        <div style="width: 44px; height: 44px; margin: 0 auto 14px; border-radius: 10px; background: var(--accent-soft); color: var(--accent); display: grid; place-items: center;">
          <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <polyline points="4 17 10 11 4 5" /><line x1="12" y1="19" x2="20" y2="19" />
          </svg>
        </div>
        <h3 style="margin: 0 0 6px; font-size: 16px;">Interactive Host Terminal</h3>
        <p style="margin: 0 0 18px; font-size: 13px; color: var(--text-muted); line-height: 1.5;">
          No shell session is started automatically. Click below to open an interactive PTY running as the FerroHelm service user.
        </p>
        <button class="btn primary" onclick={createTab}>Launch Terminal</button>
      </div>
    </div>
  {/if}
  {#each tabs as tab (tab.id)}
    <div
      bind:this={paneEls[tab.id]}
      style={`width: 100%; height: 100%; display: ${activeId === tab.id ? 'block' : 'none'};`}
    ></div>
  {/each}
</div>
