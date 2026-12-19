<script>
  import { onMount } from 'svelte';
  import { apiFetch, fmtBytes, fmtDateTime } from '../lib/api.js';

  let currentPath = $state('');
  let parentPath = $state(null);
  let entries = $state([]);
  let err = $state('');
  let msg = $state('');
  let loading = $state(false);
  let editing = $state(null); // { path, content, saving }
  let uploadInput;

  async function openDir(path = '') {
    loading = true;
    err = '';
    msg = '';
    try {
      const qs = path ? `?path=${encodeURIComponent(path)}` : '';
      const data = await apiFetch(`/api/files/list${qs}`);
      currentPath = data.path;
      parentPath = data.parent;
      entries = data.entries || [];
    } catch (e) {
      err = e.message;
    } finally {
      loading = false;
    }
  }

  async function openFile(entry) {
    if (entry.is_dir) {
      openDir(entry.path);
      return;
    }
    err = '';
    msg = '';
    try {
      const data = await apiFetch(`/api/files/read?path=${encodeURIComponent(entry.path)}`);
      editing = { path: data.path, content: data.content, saving: false };
    } catch (e) {
      err = e.message;
    }
  }

  async function saveFile() {
    if (!editing) return;
    editing.saving = true;
    err = '';
    msg = '';
    try {
      const res = await apiFetch('/api/files/write', {
        method: 'POST',
        json: { path: editing.path, content: editing.content },
      });
      msg = res.backup ? `Saved. Previous copy backed up to ${res.backup}.` : 'Saved.';
      openDir(currentPath);
    } catch (e) {
      err = e.message;
    } finally {
      if (editing) editing.saving = false;
    }
  }

  async function createDir() {
    const name = prompt('New folder name:');
    if (!name) return;
    err = '';
    try {
      await apiFetch('/api/files/mkdir', {
        method: 'POST',
        json: { parent: currentPath, name: name.trim() },
      });
      openDir(currentPath);
    } catch (e) {
      err = e.message;
    }
  }

  async function removeEntry(entry) {
    if (!confirm(`Delete "${entry.name}"${entry.is_dir ? ' (empty dir or recursive)' : ''}?`)) return;
    err = '';
    try {
      await apiFetch(`/api/files/delete?path=${encodeURIComponent(entry.path)}`, { method: 'DELETE' });
      msg = `Deleted ${entry.name}.`;
      openDir(currentPath);
    } catch (e) {
      err = e.message;
    }
  }

  async function handleUpload(ev) {
    const file = ev.target.files?.[0];
    if (!file) return;
    err = '';
    try {
      const buf = await file.arrayBuffer();
      await apiFetch(
        `/api/files/upload?dir=${encodeURIComponent(currentPath)}&name=${encodeURIComponent(file.name)}`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/octet-stream' },
          body: buf,
        },
      );
      msg = `Uploaded ${file.name} (${fmtBytes(file.size)}).`;
      openDir(currentPath);
    } catch (e) {
      err = e.message;
    } finally {
      ev.target.value = '';
    }
  }

  onMount(() => openDir(''));
</script>

<div class="toolbar">
  <button class="btn sm" onclick={() => parentPath && openDir(parentPath)} disabled={!parentPath}>↑ Up</button>
  <input class="input mono" style="flex: 1; min-width: 180px;" bind:value={currentPath} onkeydown={(e) => e.key === 'Enter' && openDir(currentPath)} />
  <button class="btn sm" onclick={() => openDir(currentPath)} disabled={loading}>Go</button>
  <button class="btn sm" onclick={createDir}>New Folder</button>
  <button class="btn sm primary" onclick={() => uploadInput.click()}>Upload</button>
  <input type="file" bind:this={uploadInput} style="display: none;" onchange={handleUpload} />
</div>

{#if err}<div class="alert err">{err}</div>{/if}
{#if msg}<div class="alert ok">{msg}</div>{/if}

{#if editing}
  <div class="card" style="margin-bottom: 12px;">
    <div class="card-head">
      <span class="mono" style="font-size: 12.5px; word-break: break-all;">{editing.path}</span>
      <div style="display: flex; gap: 6px;">
        <button class="btn sm primary" onclick={saveFile} disabled={editing.saving}>
          {editing.saving ? 'Saving…' : 'Save (.bak backup)'}
        </button>
        <button class="btn sm" onclick={() => (editing = null)}>Close</button>
      </div>
    </div>
    <textarea class="textarea" rows="18" bind:value={editing.content} spellcheck="false"></textarea>
  </div>
{/if}

<div class="table-wrap" style="max-height: calc(100vh - 170px); overflow-y: auto;">
  <table>
    <thead>
      <tr>
        <th>Name</th>
        <th style="width: 110px;">Size</th>
        <th style="width: 170px;">Modified</th>
        <th style="width: 160px;">Actions</th>
      </tr>
    </thead>
    <tbody>
      {#if !entries.length}
        <tr><td colspan="4" class="empty">Empty directory</td></tr>
      {:else}
        {#each entries as entry (entry.path)}
          <tr>
            <td>
              <button
                class="btn ghost sm mono"
                style="padding: 2px 4px; color: {entry.is_dir ? 'var(--accent)' : 'var(--text)'};"
                onclick={() => openFile(entry)}
              >
                {entry.is_dir ? '▸ ' : '  '}{entry.name}{entry.is_dir ? '/' : ''}
              </button>
            </td>
            <td class="mono" style="color: var(--text-muted);">{entry.is_dir ? '—' : fmtBytes(entry.size)}</td>
            <td class="mono" style="color: var(--text-muted); font-size: 12px;">{fmtDateTime(entry.modified_unix_ms)}</td>
            <td style="display: flex; gap: 6px;">
              {#if !entry.is_dir}
                <a class="btn sm" href={`/api/files/download?path=${encodeURIComponent(entry.path)}`} download>DL</a>
              {/if}
              <button class="btn danger sm" onclick={() => removeEntry(entry)}>Del</button>
            </td>
          </tr>
        {/each}
      {/if}
    </tbody>
  </table>
</div>
