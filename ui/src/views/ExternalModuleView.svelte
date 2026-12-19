<script>
  import { apiFetch, fmtBytes } from '../lib/api.js';

  let { mod, onRefreshModules = () => {} } = $props();
  let host = $state(null);
  let loadErr = $state('');

  $effect(() => {
    const el = host;
    const current = mod;
    if (!el || !current) return;

    let cleanup = null;
    let cancelled = false;
    loadErr = '';
    el.innerHTML = `<div class="empty mono">Loading ${current.id} module UI…</div>`;

    (async () => {
      try {
        const entry = current.ui_entry || 'ui.js';
        const url = `/m/${encodeURIComponent(current.id)}/${entry}?v=${encodeURIComponent(current.version)}`;
        const esMod = await import(/* @vite-ignore */ url);
        if (cancelled) return;
        if (typeof esMod.mount !== 'function') {
          throw new Error(`Module "${current.id}" UI must export mount(container, ctx)`);
        }
        el.innerHTML = '';
        const ret = esMod.mount(el, { apiFetch, fmtBytes, onRefreshModules });
        if (typeof ret === 'function') cleanup = ret;
      } catch (e) {
        if (!cancelled) {
          el.innerHTML = '';
          loadErr = `Failed to load external module UI: ${e.message}`;
        }
      }
    })();

    return () => {
      cancelled = true;
      try {
        cleanup?.();
      } catch {
        // ignore teardown errors from third-party module UI
      }
    };
  });
</script>

{#if loadErr}
  <div class="alert err">{loadErr}</div>
{/if}
<div bind:this={host}></div>
