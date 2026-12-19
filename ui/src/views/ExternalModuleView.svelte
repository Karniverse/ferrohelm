<script>
  import { untrack } from 'svelte';
  import { apiFetch, fmtBytes } from '../lib/api.js';

  let { modId, modVersion, uiEntry = 'ui.js', onRefreshModules = () => {} } = $props();
  let host = $state(null);
  let loadErr = $state('');

  $effect(() => {
    const el = host;
    const id = modId;
    const ver = modVersion;
    const entry = uiEntry || 'ui.js';
    if (!el || !id) return;

    let cleanup = null;
    let cancelled = false;

    untrack(() => {
      loadErr = '';
      el.innerHTML = `<div class="empty mono">Loading ${id} module UI…</div>`;

      (async () => {
        try {
          const url = `/m/${encodeURIComponent(id)}/${entry}?v=${encodeURIComponent(ver)}`;
          const esMod = await import(/* @vite-ignore */ url);
          if (cancelled) return;
          if (typeof esMod.mount !== 'function') {
            throw new Error(`Module "${id}" UI must export mount(container, ctx)`);
          }
          el.innerHTML = '';
          const ret = esMod.mount(el, {
            apiFetch,
            fmtBytes,
            onRefreshModules: () => onRefreshModules(),
          });
          if (typeof ret === 'function') cleanup = ret;
        } catch (e) {
          if (!cancelled) {
            el.innerHTML = '';
            loadErr = `Failed to load external module UI: ${e.message}`;
          }
        }
      })();
    });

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
