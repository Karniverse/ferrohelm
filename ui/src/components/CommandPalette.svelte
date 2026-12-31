<script>
  let { open = false, items = [], onSelect = () => {}, onClose = () => {} } = $props();
  let query = $state('');
  let idx = $state(0);
  let inputEl = $state(null);

  const filtered = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q) return items;
    return items.filter(
      (it) =>
        it.label.toLowerCase().includes(q) ||
        (it.group || '').toLowerCase().includes(q) ||
        (it.id || '').toLowerCase().includes(q) ||
        (it.keywords || '').toLowerCase().includes(q),
    );
  });

  $effect(() => {
    if (open) {
      query = '';
      idx = 0;
      setTimeout(() => inputEl?.focus(), 0);
    }
  });

  function onKey(e) {
    if (e.key === 'Escape') {
      e.preventDefault();
      onClose();
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      idx = Math.min(idx + 1, Math.max(0, filtered.length - 1));
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      idx = Math.max(0, idx - 1);
    } else if (e.key === 'Enter' && filtered[idx]) {
      e.preventDefault();
      onSelect(filtered[idx]);
      onClose();
    }
  }
</script>

{#if open}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="palette-backdrop" onclick={(e) => { if (e.target === e.currentTarget) onClose(); }} onkeydown={onKey}>
    <div class="palette-box" role="dialog" aria-modal="true" aria-label="Command palette">
      <input
        bind:this={inputEl}
        class="palette-input"
        bind:value={query}
        placeholder="Jump to module or action…"
        aria-label="Search modules and actions"
      />
      <div class="palette-list">
        {#if !filtered.length}
          <div class="empty" style="padding: 18px;">No matching commands.</div>
        {:else}
          {#each filtered as item, i (item.id)}
            <button
              class="palette-item"
              class:selected={i === idx}
              onclick={() => { onSelect(item); onClose(); }}
              onmouseenter={() => (idx = i)}
            >
              <span>{item.label}</span>
              <span class="badge mono">{item.group}</span>
            </button>
          {/each}
        {/if}
      </div>
    </div>
  </div>
{/if}
