<script>
  import { onMount } from 'svelte';
  import { apiFetch, fmtBytes, fmtDateTime } from '../lib/api.js';

  let currentPath = $state('');
  let parentPath = $state(null);
  let entries = $state([]);
  let viaOsUser = $state('');
  let linkedOsUser = $state('');
  let osFileRw = $state(false);
  let err = $state('');
  let msg = $state('');
  let loading = $state(false);
  let editing = $state(null); // { path, content, saving }
  let diffView = $state(null); // { path, backup, changed_lines, lines }
  let showMkdir = $state(false);
  let newDirName = $state('');
  let pendingDelete = $state(null);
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
      viaOsUser = data.via_os_user || '';
      linkedOsUser = data.linked_os_user || data.via_os_user || '';
      osFileRw = Boolean(data.os_file_rw);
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

  async function showDiff(path) {
    err = '';
    msg = '';
    try {
      diffView = await apiFetch(`/api/files/diff?path=${encodeURIComponent(path)}`);
    } catch (e) {
      err = e.message;
    }
  }

  async function restoreBak(path) {
    err = '';
    msg = '';
    try {
      await apiFetch('/api/files/restore', { method: 'POST', json: { path } });
      msg = `Restored ${path} from .bak snapshot.`;
      diffView = null;
      const data = await apiFetch(`/api/files/read?path=${encodeURIComponent(path)}`);
      editing = { path: data.path, content: data.content, saving: false };
      openDir(currentPath);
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

  function createDir() {
    showMkdir = true;
    newDirName = '';
  }

  async function submitMkdir(e) {
    e.preventDefault();
    const name = newDirName.trim();
    if (!name) return;
    err = '';
    try {
      await apiFetch('/api/files/mkdir', {
        method: 'POST',
        json: { parent: currentPath, name },
      });
      showMkdir = false;
      newDirName = '';
      openDir(currentPath);
    } catch (ex) {
      err = ex.message;
    }
  }

  function removeEntry(entry) {
    pendingDelete = entry;
  }

  async function confirmDelete() {
    const entry = pendingDelete;
    if (!entry) return;
    pendingDelete = null;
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
  const readOnlyViaLink = $derived(Boolean(viaOsUser) && !osFileRw);
</script>

<div class="toolbar">
  <button class="btn sm" onclick={() => parentPath && openDir(parentPath)} disabled={!parentPath}>↑ Up</button>
  <input class="input mono" style="flex: 1; min-width: 180px;" bind:value={currentPath} onkeydown={(e) => e.key === 'Enter' && openDir(currentPath)} />
  <button class="btn sm" onclick={() => openDir(currentPath)} disabled={loading}>Go</button>
  {#if linkedOsUser}
    <span class={`badge mono ${osFileRw ? 'ok' : 'warn'}`} title={viaOsUser ? 'Currently reading via linked OS user' : 'Linked OS user active on permission-denied paths'}>
      as {linkedOsUser} · {osFileRw ? 'RW' : 'RO'}
    </span>
  {/if}
  <button class="btn sm" onclick={createDir} disabled={readOnlyViaLink}>New Folder</button>
  <button class="btn sm primary" onclick={() => uploadInput.click()} disabled={readOnlyViaLink}>Upload</button>
  <input type="file" bind:this={uploadInput} style="display: none;" onchange={handleUpload} />
</div>

{#if err}<div class="alert err">{err}</div>{/if}
{#if msg}<div class="alert ok">{msg}</div>{/if}
{#if showMkdir}
  <form class="alert" onsubmit={submitMkdir} style="display:flex;align-items:center;gap:8px;flex-wrap:wrap;">
    <input class="input mono" style="max-width:260px;" bind:value={newDirName} placeholder="New folder name…" required />
    <button class="btn primary sm" type="submit">Create</button>
    <button class="btn sm" type="button" onclick={() => (showMkdir = false)}>Cancel</button>
  </form>
{/if}
{#if pendingDelete}
  <div class="alert" style="display:flex;align-items:center;gap:10px;border-color:var(--warn);background:var(--warn-soft);">
    <span style="flex:1;">Delete <strong class="mono">{pendingDelete.name}</strong>{pendingDelete.is_dir ? ' (and its contents)' : ''}?</span>
    <button class="btn danger sm" onclick={confirmDelete}>Confirm Delete</button>
    <button class="btn sm" onclick={() => (pendingDelete = null)}>Cancel</button>
  </div>
{/if}

{#if editing}
  <div class="card" style="margin-bottom: 12px;">
    <div class="card-head">
      <span class="mono" style="font-size: 12.5px; word-break: break-all;">{editing.path}</span>
      <div style="display: flex; gap: 6px;">
        <button class="btn sm" onclick={() => showDiff(editing.path)}>Diff .bak</button>
        <button class="btn sm primary" onclick={saveFile} disabled={editing.saving || readOnlyViaLink}>
          {editing.saving ? 'Saving…' : 'Save (.bak backup)'}
        </button>
        <button class="btn sm" onclick={() => { editing = null; diffView = null; }}>Close</button>
      </div>
    </div>
    {#if diffView}
      <div style="background: var(--bg); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 8px; margin-bottom: 10px; max-height: 220px; overflow: auto;">
        <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;font-size:11.5px;">
          <span class="mono">Time-Machine diff ({diffView.changed_lines} changed line(s))</span>
          <div style="display:flex;gap:6px;">
            <button class="btn danger sm" disabled={readOnlyViaLink} onclick={() => restoreBak(diffView.path)}>Restore .bak</button>
            <button class="btn ghost sm" onclick={() => (diffView = null)}>Hide</button>
          </div>
        </div>
        <pre class="mono" style="margin:0;font-size:11.5px;line-height:1.45;">{#each diffView.lines as l}<span style={`display:block;padding:0 4px;background:${l.op === 'add' ? 'var(--ok-soft)' : l.op === 'del' ? 'var(--err-soft)' : 'transparent'};color:${l.op === 'add' ? 'var(--ok)' : l.op === 'del' ? 'var(--err)' : 'var(--text-muted)'};`}>{l.op === 'add' ? '+' : l.op === 'del' ? '-' : ' '} {String(l.line).padStart(3, ' ')} │ {l.text}</span>{/each}</pre>
      </div>
    {/if}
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
              <button class="btn danger sm" disabled={readOnlyViaLink} onclick={() => removeEntry(entry)}>Del</button>
            </td>
          </tr>
        {/each}
      {/if}
    </tbody>
  </table>
</div>
