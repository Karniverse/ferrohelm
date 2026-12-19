<script>
  import { onDestroy, onMount } from 'svelte';

  let tabs = $state([]);
  let activeId = $state(null);
  let termHost = $state(null);
  let err = $state('');
  let xtermMod = null;
  let fitMod = null;
  let nextId = 1;
  let resizeObs = null;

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

  async function createTab() {
    err = '';
    try {
      await ensureXterm();
    } catch (e) {
      err = `Failed to load terminal bundle: ${e.message}`;
      return;
    }

    const id = nextId++;
    const proto = location.protocol === 'https:' ? 'wss' : 'ws';
    const ws = new WebSocket(`${proto}://${location.host}/api/terminal/ws`);
    ws.binaryType = 'arraybuffer';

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

    const tab = { id, label: `Shell ${id}`, ws, term, fit, mounted: false };
    tabs = [...tabs, tab];
    activeId = id;

    term.onData((data) => {
      if (ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify({ type: 'input', data }));
      }
    });

    ws.onopen = () => {
      requestAnimationFrame(() => {
        fit.fit();
        ws.send(JSON.stringify({ type: 'resize', cols: term.cols, rows: term.rows }));
      });
    };
    ws.onmessage = (ev) => {
      if (ev.data instanceof ArrayBuffer) {
        term.write(new Uint8Array(ev.data));
      } else {
        term.write(ev.data);
      }
    };
    ws.onclose = () => {
      term.write('\r\n\x1b[38;5;209m[session closed]\x1b[0m\r\n');
    };
    ws.onerror = () => {
      term.write('\r\n\x1b[31m[websocket error]\x1b[0m\r\n');
    };
  }

  function closeTab(id) {
    const t = tabs.find((x) => x.id === id);
    if (t) {
      t.ws.close();
      t.term.dispose();
    }
    tabs = tabs.filter((x) => x.id !== id);
    if (activeId === id) {
      activeId = tabs.at(-1)?.id ?? null;
    }
  }

  $effect(() => {
    const host = termHost;
    const id = activeId;
    if (!host || !id) return;
    host.innerHTML = '';
    const tab = tabs.find((t) => t.id === id);
    if (!tab) return;
    tab.term.open(host);
    tab.mounted = true;
    requestAnimationFrame(() => {
      tab.fit.fit();
      if (tab.ws.readyState === WebSocket.OPEN) {
        tab.ws.send(JSON.stringify({ type: 'resize', cols: tab.term.cols, rows: tab.term.rows }));
      }
      tab.term.focus();
    });
  });

  onMount(() => {
    createTab();
    resizeObs = new ResizeObserver(() => {
      const tab = tabs.find((t) => t.id === activeId);
      if (tab?.mounted) {
        tab.fit.fit();
        if (tab.ws.readyState === WebSocket.OPEN) {
          tab.ws.send(JSON.stringify({ type: 'resize', cols: tab.term.cols, rows: tab.term.rows }));
        }
      }
    });
    if (termHost) resizeObs.observe(termHost);
  });

  onDestroy(() => {
    resizeObs?.disconnect();
    for (const t of tabs) {
      t.ws.close();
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
        onclick={() => (activeId = tab.id)}
      >
        {tab.label}
      </button>
      <button class="btn ghost sm" onclick={() => closeTab(tab.id)} aria-label={`Close ${tab.label}`}>×</button>
    </div>
  {/each}
  <button class="btn sm" onclick={createTab} style="margin-left: 4px;">+ New Shell</button>
  {#if err}
    <span style="color: var(--err); font-size: 12px; margin-left: auto;">{err}</span>
  {/if}
</div>

<div bind:this={termHost} style="flex: 1; background: #0a0c0f; padding: 6px; min-height: 0; overflow: hidden;"></div>
