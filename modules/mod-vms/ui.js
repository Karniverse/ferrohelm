export function mount(container, ctx) {
  let disposed = false;
  let notice = '';
  let err = '';
  let lastData = null;

  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  function fmtMem(bytes) {
    if (bytes === null || bytes === undefined || bytes === '') return '—';
    const v = Number(bytes);
    if (!Number.isFinite(v) || v <= 0) return '—';
    if (v >= 1024 ** 3) return `${(v / 1024 ** 3).toFixed(2)} GiB`;
    return `${(v / 1024 ** 2).toFixed(0)} MiB`;
  }

  function render() {
    if (disposed || !lastData) return;
    const data = lastData;
    const caps = data.capabilities || {};
    const vms = data.vms || [];
    const helperBadge = data.helper_available
      ? '<span class="badge ok">helper connected</span>'
      : '<span class="badge">helper read-only</span>';

    const capChips = data.source === 'windows-hyperv'
      ? `<span class="badge ${caps.hyperv ? 'ok' : ''}">Hyper-V: ${caps.hyperv ? 'available' : 'unavailable'}</span>`
      : `
          <span class="badge ${caps.kvm ? 'ok' : ''}">/dev/kvm: ${caps.kvm ? 'yes' : 'no'}</span>
          <span class="badge ${caps.virsh ? 'ok' : ''}">virsh: ${caps.virsh ? 'found' : 'missing'}</span>
          <span class="badge ${caps.qemu_x86_64 ? 'ok' : ''}">qemu-x86_64: ${caps.qemu_x86_64 ? 'found' : 'missing'}</span>
          <span class="badge ${caps.qemu_aarch64 ? 'ok' : ''}">qemu-aarch64: ${caps.qemu_aarch64 ? 'found' : 'missing'}</span>
        `;

    container.innerHTML = `
      <div class="toolbar">
        <button class="btn sm" data-refresh>Refresh</button>
        <span style="margin-left:auto;display:flex;gap:6px;align-items:center;">
          ${helperBadge}
          <span class="badge ok mono">${esc(data.source)} · pid ${esc(data.pid)}</span>
        </span>
      </div>
      ${err ? `<div class="alert err">${esc(err)}</div>` : ''}
      ${notice ? `<div class="alert ok">${esc(notice)}</div>` : ''}
      ${data.note ? `<div class="alert" style="color:var(--text-muted);">${esc(data.note)}</div>` : ''}
      <div class="card" style="padding:12px;margin-bottom:14px;">
        <div style="display:flex;flex-wrap:wrap;gap:6px;align-items:center;">
          <strong style="margin-right:6px;">Hypervisor Detection</strong>
          ${capChips}
        </div>
      </div>
      <div class="table-wrap"><table>
        <thead><tr><th>ID</th><th>Name</th><th>State</th><th>CPU</th><th>Memory</th><th>Control</th></tr></thead>
        <tbody>
          ${vms.length ? vms.map((vm) => {
            const st = String(vm.state || '').toLowerCase();
            const isRunning = st === 'running';
            const isPaused = st === 'paused';
            const dis = data.helper_available ? '' : 'disabled title="Requires ferrohelm-helper"';
            return `<tr>
              <td class="mono" style="color:var(--text-muted);">${esc(vm.id)}</td>
              <td class="mono">${esc(vm.name)}</td>
              <td><span class="badge ${isRunning ? 'ok' : ''}">${esc(vm.state)}</span></td>
              <td class="mono">${vm.cpu_usage === null || vm.cpu_usage === undefined ? '—' : `${esc(vm.cpu_usage)}%`}</td>
              <td class="mono">${esc(fmtMem(vm.memory_assigned))}</td>
              <td style="display:flex;gap:5px;flex-wrap:wrap;">
                ${isRunning
                  ? `<button class="btn sm" data-vm="${esc(vm.name)}" data-act="pause" ${dis}>Pause</button>
                     <button class="btn sm" data-vm="${esc(vm.name)}" data-act="reboot" ${dis}>Reboot</button>
                     <button class="btn danger sm" data-vm="${esc(vm.name)}" data-act="shutdown" ${dis}>Shutdown</button>`
                  : isPaused
                    ? `<button class="btn primary sm" data-vm="${esc(vm.name)}" data-act="resume" ${dis}>Resume</button>
                       <button class="btn danger sm" data-vm="${esc(vm.name)}" data-act="shutdown" ${dis}>Shutdown</button>`
                    : `<button class="btn primary sm" data-vm="${esc(vm.name)}" data-act="start" ${dis}>Start</button>`}
              </td>
            </tr>`;
          }).join('') : '<tr><td colspan="6" class="empty">No virtual machines found.</td></tr>'}
        </tbody>
      </table></div>
    `;

    container.querySelector('[data-refresh]')?.addEventListener('click', () => { err = ''; notice = ''; load(); });
    container.querySelectorAll('[data-vm]').forEach((b) => {
      b.addEventListener('click', async () => {
        err = ''; notice = '';
        try {
          await ctx.apiFetch('/api/m/vms/action', {
            method: 'POST',
            json: { name: b.dataset.vm, action: b.dataset.act },
          });
          notice = `Sent "${b.dataset.act}" to VM ${b.dataset.vm}.`;
        } catch (ex) { err = ex.message; }
        load();
      });
    });
  }

  async function load() {
    try {
      lastData = await ctx.apiFetch('/api/m/vms/overview');
      if (disposed) return;
      render();
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }

  load();
  return () => { disposed = true; container.innerHTML = ''; };
}
