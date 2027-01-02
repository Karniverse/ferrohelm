export function mount(container, ctx) {
  let disposed = false;
  let activeTab = 'pins'; // 'pins' | 'pinout' | 'pwm' | 'watch' | 'i2c' | 'rules'
  let data = null;
  let selectedChip = '';
  let filterText = '';
  let showOnlyFree = false;
  let outputsUnlocked = false;
  let boardPreset = 'opiz2w'; // 'opiz2w' | 'rpi40'
  let pulseMs = 500;
  let notice = null; // { kind: 'ok'|'err', msg }
  let busy = false;
  let i2cResult = null;
  let i2cScanning = false;
  let watching = false;
  let watchChip = 'gpiochip0';
  let watchOffset = 0;
  let watchLog = [];
  let watchRiseCount = 0;
  let watchFallCount = 0;
  let watchAbort = false;
  let autoEvalRules = false;
  let ruleTimer = null;
  let editingLabelKey = null;

  const isAdmin = !ctx.role || ctx.role === 'admin';
  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');

  const getTempUnit = () => {
    try {
      const p = JSON.parse(localStorage.getItem('fh-ui-prefs') || '{}');
      return p.temp_unit === 'f' ? 'f' : 'c';
    } catch {
      return 'c';
    }
  };
  const fmtTemp = (c) => {
    if (c === null || c === undefined || !Number.isFinite(Number(c))) return '—';
    const cv = Number(c);
    return getTempUnit() === 'f' ? `${((cv * 9) / 5 + 32).toFixed(1)}°F` : `${cv.toFixed(1)}°C`;
  };

  // Board reference headers (physical pin, label, kind, gpiochip0 offset or null)
  const BOARD_PINOUTS = {
    opiz2w: {
      title: 'Orange Pi Zero 2W (26-Pin · Allwinner H618 reference)',
      pins: [
        [1, '3.3V', 'pwr3', null], [2, '5V', 'pwr5', null],
        [3, 'PI6 · TWI2-SDA', 'i2c', 262], [4, '5V', 'pwr5', null],
        [5, 'PI5 · TWI2-SCK', 'i2c', 261], [6, 'GND', 'gnd', null],
        [7, 'PH9 · PWM2', 'pwm', 233], [8, 'PH0 · UART0-TX', 'uart', 224],
        [9, 'GND', 'gnd', null], [10, 'PH1 · UART0-RX', 'uart', 225],
        [11, 'PH5 · UART2-TX', 'uart', 229], [12, 'PI1 · PWM0', 'pwm', 257],
        [13, 'PH6 · UART2-RX', 'uart', 230], [14, 'GND', 'gnd', null],
        [15, 'PH7 · UART2-RTS', 'uart', 231], [16, 'PC12 · SPI1-CS1', 'spi', 76],
        [17, '3.3V', 'pwr3', null], [18, 'PC7 · GPIO', 'gpio', 71],
        [19, 'PH2 · SPI1-MOSI', 'spi', 226], [20, 'GND', 'gnd', null],
        [21, 'PH3 · SPI1-MISO', 'spi', 227], [22, 'PC9 · GPIO', 'gpio', 73],
        [23, 'PH4 · SPI1-CLK', 'spi', 228], [24, 'PH8 · SPI1-CS0', 'spi', 232],
        [25, 'GND', 'gnd', null], [26, 'PC14 · GPIO', 'gpio', 78],
      ],
    },
    rpi40: {
      title: 'Raspberry Pi (40-Pin · BCM numbering reference)',
      pins: [
        [1, '3.3V', 'pwr3', null], [2, '5V', 'pwr5', null],
        [3, 'GPIO2 · SDA1', 'i2c', 2], [4, '5V', 'pwr5', null],
        [5, 'GPIO3 · SCL1', 'i2c', 3], [6, 'GND', 'gnd', null],
        [7, 'GPIO4 · GPCLK0', 'gpio', 4], [8, 'GPIO14 · TXD0', 'uart', 14],
        [9, 'GND', 'gnd', null], [10, 'GPIO15 · RXD0', 'uart', 15],
        [11, 'GPIO17', 'gpio', 17], [12, 'GPIO18 · PWM0', 'pwm', 18],
        [13, 'GPIO27', 'gpio', 27], [14, 'GND', 'gnd', null],
        [15, 'GPIO22', 'gpio', 22], [16, 'GPIO23', 'gpio', 23],
        [17, '3.3V', 'pwr3', null], [18, 'GPIO24', 'gpio', 24],
        [19, 'GPIO10 · MOSI', 'spi', 10], [20, 'GND', 'gnd', null],
        [21, 'GPIO9 · MISO', 'spi', 9], [22, 'GPIO25', 'gpio', 25],
        [23, 'GPIO11 · SCLK', 'spi', 11], [24, 'GPIO8 · CE0', 'spi', 8],
        [25, 'GND', 'gnd', null], [26, 'GPIO7 · CE1', 'spi', 7],
        [27, 'GPIO0 · ID_SD', 'i2c', 0], [28, 'GPIO1 · ID_SC', 'i2c', 1],
        [29, 'GPIO5', 'gpio', 5], [30, 'GND', 'gnd', null],
        [31, 'GPIO6', 'gpio', 6], [32, 'GPIO12 · PWM0', 'pwm', 12],
        [33, 'GPIO13 · PWM1', 'pwm', 13], [34, 'GND', 'gnd', null],
        [35, 'GPIO19 · MISO1', 'spi', 19], [36, 'GPIO16', 'gpio', 16],
        [37, 'GPIO26', 'gpio', 26], [38, 'GPIO20 · MOSI1', 'spi', 20],
        [39, 'GND', 'gnd', null], [40, 'GPIO21 · SCLK1', 'spi', 21],
      ],
    },
  };

  const PIN_COLORS = {
    pwr3: '#d99a2b',
    pwr5: '#d64545',
    gnd: '#4f5966',
    i2c: '#3d99d4',
    spi: '#8b68c9',
    uart: '#c97a3a',
    pwm: '#30a87b',
    gpio: '#4e6f5b',
  };

  const stopWatch = () => {
    watching = false;
    watchAbort = true;
  };

  const stopRuleTimer = () => {
    if (ruleTimer) {
      clearInterval(ruleTimer);
      ruleTimer = null;
    }
  };

  async function apiPost(path, body, okMsg) {
    if (busy) return null;
    busy = true;
    notice = null;
    render();
    try {
      const res = await ctx.apiFetch(`/api/m/gpio${path}`, {
        method: 'POST',
        body: JSON.stringify(body),
      });
      if (disposed) return null;
      if (okMsg) notice = { kind: 'ok', msg: okMsg };
      await load();
      return res;
    } catch (e) {
      if (!disposed) notice = { kind: 'err', msg: e.message || 'Operation failed' };
      return null;
    } finally {
      if (!disposed) {
        busy = false;
        render();
      }
    }
  }

  async function watchLoop() {
    watchAbort = false;
    watching = true;
    render();
    while (!disposed && watching && !watchAbort && activeTab === 'watch') {
      try {
        const res = await ctx.apiFetch(`/api/m/gpio/watch?chip=${encodeURIComponent(watchChip)}&offset=${watchOffset}&timeout_ms=1500`);
        if (disposed || watchAbort || !watching) break;
        if (res && (res.edge === 'rising' || res.edge === 'falling')) {
          if (res.edge === 'rising') watchRiseCount += 1;
          else watchFallCount += 1;
          watchLog.unshift({
            ts: new Date().toLocaleTimeString(),
            pin: `${watchChip}:${watchOffset}`,
            edge: res.edge,
            value: res.value,
          });
          if (watchLog.length > 40) watchLog.pop();
          render();
        }
      } catch (e) {
        if (!disposed) {
          notice = { kind: 'err', msg: e.message || 'Edge watch stopped' };
          watching = false;
          render();
        }
        break;
      }
    }
  }

  async function scanI2c() {
    if (i2cScanning) return;
    i2cScanning = true;
    notice = null;
    render();
    try {
      const res = await ctx.apiFetch('/api/m/gpio/i2c');
      if (!disposed) i2cResult = res;
    } catch (e) {
      if (!disposed) notice = { kind: 'err', msg: e.message || 'I2C scan failed' };
    } finally {
      if (!disposed) {
        i2cScanning = false;
        render();
      }
    }
  }

  async function evalRulesNow(silent = false) {
    try {
      const res = await ctx.apiFetch('/api/m/gpio/rules/eval', { method: 'POST', body: '{}' });
      if (disposed) return;
      if (res?.thermals && data) data.thermals = res.thermals;
      if (res?.rules && data) data.rules = res.rules;
      if (!silent) {
        const acts = Array.isArray(res?.actions) ? res.actions.length : 0;
        notice = { kind: 'ok', msg: acts ? `Evaluated rules — triggered ${acts} pin update(s).` : 'Evaluated rules — no state changes needed.' };
      }
      render();
    } catch (e) {
      if (!disposed && !silent) {
        notice = { kind: 'err', msg: e.message || 'Rule evaluation failed' };
        render();
      }
    }
  }

  const renderPinsTab = (chips, held, labels, helperOk) => {
    if (!chips.length) {
      return `<div class="card" style="text-align:center;padding:30px 18px;">
        <div style="font-size:15px;font-weight:600;margin-bottom:6px;">No GPIO controllers detected on this host</div>
        <div style="font-size:12.5px;color:var(--text-muted);max-width:520px;margin:0 auto 14px;">
          ${esc(data?.note || 'x86 laptops/VPS hosts and Windows do not expose /dev/gpiochip* devices. Install this module on an Orange Pi, Raspberry Pi, or Armbian SBC for live hardware control.')}
        </div>
        <button type="button" class="btn sm" data-tab="pinout">Browse SBC Header Pinouts &rarr;</button>
      </div>`;
    }
    if (!selectedChip || !chips.some((c) => c.chip === selectedChip)) {
      selectedChip = chips[0].chip;
    }
    const chip = chips.find((c) => c.chip === selectedChip) || chips[0];
    const chipPills = chips
      .map((c) => `<button type="button" class="btn sm ${c.chip === selectedChip ? 'primary' : ''}" data-sel-chip="${esc(c.chip)}"><span class="mono">${esc(c.chip)}</span> <span style="opacity:0.75;font-size:11px;">${esc(c.lines_count)} lines</span></button>`)
      .join('');

    const q = filterText.trim().toLowerCase();
    const lines = (chip.lines || []).filter((l) => {
      if (showOnlyFree && l.locked) return false;
      if (!q) return true;
      const lbl = (labels[`${chip.chip}:${l.offset}`] || '').toLowerCase();
      return String(l.offset).includes(q)
        || (l.name || '').toLowerCase().includes(q)
        || (l.consumer || '').toLowerCase().includes(q)
        || lbl.includes(q);
    });

    const canWrite = isAdmin && helperOk && outputsUnlocked;
    const rows = lines
      .map((l) => {
        const key = `${chip.chip}:${l.offset}`;
        const customLbl = labels[key] || '';
        const isEditing = editingLabelKey === key;
        const statusBadge = l.held_by_us
          ? `<span class="badge ok">Latched ${l.held_value ? 'HIGH' : 'LOW'}</span>`
          : l.locked
            ? `<span class="badge warn" title="In use by kernel/driver">Locked: ${esc(l.consumer || 'kernel')}</span>`
            : `<span class="badge">Free</span>`;
        const lblCell = isEditing
          ? `<div style="display:flex;gap:4px;"><input class="input" data-lbl-input value="${esc(customLbl)}" maxlength="48" style="width:130px;padding:2px 6px;font-size:12px;" /><button type="button" class="btn primary sm" data-lbl-save="${esc(key)}">Save</button><button type="button" class="btn sm ghost" data-lbl-cancel>&times;</button></div>`
          : `<span style="display:inline-flex;align-items:center;gap:6px;">${customLbl ? `<strong>${esc(customLbl)}</strong>` : '<span style="color:var(--text-dim);">—</span>'}${isAdmin ? `<button type="button" class="btn sm ghost" data-lbl-edit="${esc(key)}" style="padding:1px 5px;font-size:10.5px;">Edit</button>` : ''}</span>`;
        const actionCell = l.locked
          ? '<span style="font-size:11px;color:var(--text-dim);">kernel locked</span>'
          : `<div style="display:flex;gap:4px;flex-wrap:wrap;align-items:center;">
              <button type="button" class="btn sm" data-read-pin="${esc(chip.chip)}:${esc(l.offset)}" ${!helperOk || busy ? 'disabled' : ''}>Read</button>
              <button type="button" class="btn sm ${l.held_by_us && l.held_value === 1 ? 'primary' : ''}" data-set-pin="${esc(chip.chip)}:${esc(l.offset)}:1" ${!canWrite || busy ? 'disabled' : ''}>HIGH</button>
              <button type="button" class="btn sm ${l.held_by_us && l.held_value === 0 ? 'primary' : ''}" data-set-pin="${esc(chip.chip)}:${esc(l.offset)}:0" ${!canWrite || busy ? 'disabled' : ''}>LOW</button>
              <button type="button" class="btn sm" data-pulse-pin="${esc(chip.chip)}:${esc(l.offset)}" ${!canWrite || busy ? 'disabled' : ''} title="Momentary HIGH pulse (${pulseMs}ms)">Pulse</button>
              ${l.held_by_us ? `<button type="button" class="btn sm ghost" data-rel-pin="${esc(chip.chip)}:${esc(l.offset)}" ${!isAdmin || busy ? 'disabled' : ''}>Release</button>` : ''}
            </div>`;
        return `<tr>
          <td class="mono" style="font-weight:600;">${esc(l.offset)}</td>
          <td class="mono" style="font-size:12px;">${esc(l.name || '—')}</td>
          <td>${lblCell}</td>
          <td><span class="badge">${esc(l.direction)}</span></td>
          <td>${statusBadge}</td>
          <td>${actionCell}</td>
        </tr>`;
      })
      .join('');

    return `
      <div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center;margin-bottom:10px;">
        ${chipPills}
        <span style="font-size:12px;color:var(--text-muted);" class="mono">${esc(chip.label || '')}</span>
      </div>
      <div class="card" style="margin-bottom:12px;">
        <div class="toolbar" style="margin-bottom:10px;flex-wrap:wrap;gap:8px;">
          <input class="input" data-pin-filter placeholder="Filter offset, name, label, consumer…" value="${esc(filterText)}" style="max-width:260px;" />
          <label style="font-size:12px;display:inline-flex;align-items:center;gap:5px;cursor:pointer;">
            <input type="checkbox" data-only-free ${showOnlyFree ? 'checked' : ''} /> Free pins only
          </label>
          <label style="font-size:12px;display:inline-flex;align-items:center;gap:5px;">
            Pulse (ms): <input type="number" min="10" max="5000" class="input mono" data-pulse-ms value="${esc(pulseMs)}" style="width:74px;padding:3px 6px;" />
          </label>
          <label style="font-size:12px;display:inline-flex;align-items:center;gap:5px;cursor:pointer;margin-left:auto;color:${outputsUnlocked ? 'var(--warn, #e5a93b)' : 'var(--text-muted)'};font-weight:${outputsUnlocked ? '600' : '400'};">
            <input type="checkbox" data-unlock-out ${outputsUnlocked ? 'checked' : ''} ${!isAdmin ? 'disabled' : ''} /> Unlock Outputs
          </label>
          ${held.length ? `<button type="button" class="btn danger sm" data-rel-all ${!isAdmin || busy ? 'disabled' : ''}>Release All (${held.length})</button>` : ''}
        </div>
        ${!isAdmin ? '<div style="font-size:11.5px;color:var(--text-muted);margin-bottom:8px;">Read-only view (Admin required to drive GPIO pins).</div>' : !outputsUnlocked ? '<div style="font-size:11.5px;color:var(--text-dim);margin-bottom:8px;">Safety lock active — check <strong>Unlock Outputs</strong> above to enable HIGH/LOW/Pulse controls.</div>' : ''}
        <div class="table-wrap" style="max-height:62vh;overflow:auto;">
          <table>
            <thead><tr><th style="width:64px;">Offset</th><th>Line Name</th><th>Custom Label</th><th style="width:56px;">Dir</th><th>Status</th><th>Controls</th></tr></thead>
            <tbody>${rows || '<tr><td colspan="6" class="empty">No lines match the current filter.</td></tr>'}</tbody>
          </table>
        </div>
      </div>
    `;
  };

  const renderPinoutTab = (chips, labels) => {
    const board = BOARD_PINOUTS[boardPreset];
    const lineMap = new Map();
    const chip0 = chips.find((c) => c.chip === 'gpiochip0') || chips[0];
    for (const l of chip0?.lines || []) lineMap.set(l.offset, l);

    const rowsHtml = [];
    for (let i = 0; i < board.pins.length; i += 2) {
      const [numL, nameL, kindL, offL] = board.pins[i];
      const [numR, nameR, kindR, offR] = board.pins[i + 1];
      const renderPin = (num, name, kind, off, side) => {
        const info = off != null ? lineMap.get(off) : null;
        const lbl = off != null && chip0 ? labels[`${chip0.chip}:${off}`] : '';
        const dotCol = PIN_COLORS[kind] || '#666';
        const stateTag = info?.held_by_us ? `<span class="badge ok" style="font-size:10px;">${info.held_value ? 'HIGH' : 'LOW'}</span>`
          : info?.locked ? `<span class="badge warn" style="font-size:10px;">${esc(info.consumer || 'used')}</span>` : '';
        const labelHtml = `<span style="display:flex;flex-direction:column;gap:1px;text-align:${side === 'L' ? 'right' : 'left'};min-width:0;">
          <span class="mono" style="font-size:11.5px;font-weight:600;">${esc(lbl || name)}</span>
          ${lbl ? `<span style="font-size:10px;color:var(--text-dim);">${esc(name)}</span>` : ''}
          ${stateTag ? `<span>${stateTag}</span>` : ''}
        </span>`;
        const circle = `<span class="mono" style="width:26px;height:26px;border-radius:50%;flex:0 0 26px;display:inline-flex;align-items:center;justify-content:center;font-size:10.5px;font-weight:700;color:#fff;background:${dotCol};border:2px solid var(--border);">${num}</span>`;
        return `<div style="display:flex;align-items:center;gap:8px;justify-content:${side === 'L' ? 'flex-end' : 'flex-start'};padding:3px 6px;">${side === 'L' ? `${labelHtml}${circle}` : `${circle}${labelHtml}`}</div>`;
      };
      rowsHtml.push(`<div style="display:grid;grid-template-columns:1fr 1fr;gap:8px;border-bottom:1px solid var(--border);">${renderPin(numL, nameL, kindL, offL, 'L')}${renderPin(numR, nameR, kindR, offR, 'R')}</div>`);
    }

    return `<div class="card">
      <div class="card-head" style="flex-wrap:wrap;gap:8px;">
        <div>
          <span class="card-label">${esc(board.title)}</span>
          <div style="font-size:11px;color:var(--text-dim);margin-top:2px;">Reference pinout — always confirm silkscreen &amp; board revision before wiring.</div>
        </div>
        <div style="display:flex;gap:6px;">
          <button type="button" class="btn sm ${boardPreset === 'opiz2w' ? 'primary' : ''}" data-board="opiz2w">Orange Pi Zero 2W (26p)</button>
          <button type="button" class="btn sm ${boardPreset === 'rpi40' ? 'primary' : ''}" data-board="rpi40">Raspberry Pi (40p)</button>
        </div>
      </div>
      <div style="display:flex;gap:10px;flex-wrap:wrap;font-size:11px;color:var(--text-muted);margin-bottom:12px;">
        ${Object.entries({ '3.3V': 'pwr3', '5V': 'pwr5', GND: 'gnd', I2C: 'i2c', SPI: 'spi', UART: 'uart', PWM: 'pwm', GPIO: 'gpio' })
          .map(([t, k]) => `<span style="display:inline-flex;align-items:center;gap:4px;"><span style="width:9px;height:9px;border-radius:50%;background:${PIN_COLORS[k]};display:inline-block;"></span>${t}</span>`).join('')}
      </div>
      <div style="max-width:620px;margin:0 auto;border:1px solid var(--border);border-radius:var(--radius-sm);padding:8px 10px;background:var(--surface-elev);">
        ${rowsHtml.join('')}
      </div>
    </div>`;
  };

  const renderPwmTab = () => {
    const pwm = data?.pwm || { available: false, chips: [] };
    if (!pwm.available || !pwm.chips?.length) {
      return `<div class="card" style="text-align:center;padding:28px 18px;">
        <div style="font-size:14px;font-weight:600;margin-bottom:6px;">No hardware PWM controllers exposed</div>
        <div style="font-size:12px;color:var(--text-muted);">No <code>/sys/class/pwm/pwmchip*</code> devices found. Enable a PWM overlay in your SBC boot config to control 4-pin fans or LED dimmers.</div>
      </div>`;
    }
    const cards = pwm.chips.flatMap((c) =>
      (c.channels || []).map((ch) => {
        const key = `${c.chip}-${ch.channel}`;
        return `<div class="card" style="margin-bottom:10px;">
          <div class="card-head">
            <span class="card-label mono">pwmchip${esc(c.chip)} · channel ${esc(ch.channel)}</span>
            <span class="badge ${ch.enabled ? 'ok' : ''}">${ch.enabled ? 'Active' : 'Disabled'}</span>
          </div>
          <div style="display:flex;gap:12px;flex-wrap:wrap;align-items:flex-end;">
            <label style="font-size:11.5px;display:inline-flex;align-items:center;gap:5px;">
              <input type="checkbox" data-pwm-en="${key}" ${ch.enabled ? 'checked' : ''} ${!isAdmin ? 'disabled' : ''} /> Enable
            </label>
            <div>
              <label style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:3px;">Frequency (Hz)</label>
              <input type="number" min="1" max="100000" class="input mono" data-pwm-freq="${key}" value="${esc(ch.freq_hz || 25000)}" style="width:110px;" ${!isAdmin ? 'disabled' : ''} />
            </div>
            <div style="flex:1 1 180px;">
              <label style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:3px;">Duty Cycle: <strong class="mono" data-pwm-duty-lbl="${key}">${esc(ch.duty_pct || 0)}%</strong></label>
              <input type="range" min="0" max="100" data-pwm-duty="${key}" value="${esc(ch.duty_pct || 0)}" style="width:100%;" ${!isAdmin ? 'disabled' : ''} />
            </div>
            <button type="button" class="btn primary sm" data-pwm-apply="${c.chip}:${ch.channel}" ${!isAdmin || busy ? 'disabled' : ''}>Apply</button>
          </div>
        </div>`;
      })
    );
    return cards.join('');
  };

  const renderWatchTab = (chips, helperOk) => {
    const chipOpts = chips.map((c) => `<option value="${esc(c.chip)}" ${watchChip === c.chip ? 'selected' : ''}>${esc(c.chip)}</option>`).join('')
      || '<option value="gpiochip0">gpiochip0</option>';
    return `<div class="card">
      <div class="card-head">
        <span class="card-label">Live Edge Watch (Rising / Falling)</span>
        <span class="badge ${watching ? 'ok' : ''} mono">${watching ? 'watching' : 'idle · 0 CPU'}</span>
      </div>
      <div class="toolbar" style="gap:8px;flex-wrap:wrap;margin-bottom:12px;">
        <select class="select" data-watch-chip style="width:140px;" ${watching ? 'disabled' : ''}>${chipOpts}</select>
        <input type="number" min="0" max="511" class="input mono" data-watch-offset value="${esc(watchOffset)}" style="width:90px;" ${watching ? 'disabled' : ''} />
        ${watching
          ? `<button type="button" class="btn danger sm" data-watch-stop>Stop Watching</button>`
          : `<button type="button" class="btn primary sm" data-watch-start ${!helperOk || !chips.length ? 'disabled' : ''}>Start Watching</button>`}
        <button type="button" class="btn sm ghost" data-watch-clear>Clear</button>
        <span class="mono" style="margin-left:auto;font-size:12px;color:var(--text-muted);">Rising: <strong>${watchRiseCount}</strong> · Falling: <strong>${watchFallCount}</strong></span>
      </div>
      <div class="table-wrap" style="max-height:360px;overflow:auto;">
        <table>
          <thead><tr><th>Time</th><th>Pin</th><th>Edge</th><th>Value</th></tr></thead>
          <tbody>
            ${watchLog.length ? watchLog.map((e) => `<tr>
              <td class="mono" style="color:var(--text-muted);">${esc(e.ts)}</td>
              <td class="mono">${esc(e.pin)}</td>
              <td><span class="badge ${e.edge === 'rising' ? 'ok' : 'info'}">${esc(e.edge)}</span></td>
              <td class="mono">${esc(e.value)}</td>
            </tr>`).join('') : '<tr><td colspan="4" class="empty">Click Start Watching on a free input pin to capture edge transitions. Stops automatically when you leave this tab.</td></tr>'}
          </tbody>
        </table>
      </div>
    </div>`;
  };

  const renderI2cTab = (helperOk) => {
    const buses = i2cResult?.buses || [];
    return `<div class="card">
      <div class="card-head">
        <span class="card-label">I2C Bus Scanner (read-only)</span>
        <button type="button" class="btn primary sm" data-scan-i2c ${!helperOk || i2cScanning ? 'disabled' : ''}>${i2cScanning ? 'Scanning…' : 'Scan I2C Buses'}</button>
      </div>
      ${i2cResult?.install_hint ? `<div class="alert warn" style="margin-bottom:10px;font-size:12px;">Install <code>i2c-tools</code> to scan buses: <code class="mono">${esc(i2cResult.install_hint)}</code></div>` : ''}
      ${!i2cResult ? '<div class="empty">Click <strong>Scan I2C Buses</strong> to probe connected OLED displays, sensors (BME280, AHT20, ADS1115), RTCs, and expanders.</div>'
        : !buses.length ? `<div class="empty">${esc(i2cResult.note || 'No /dev/i2c-* buses found on this host.')}</div>`
        : buses.map((b) => `<div style="border:1px solid var(--border);border-radius:var(--radius-sm);padding:12px;margin-bottom:10px;">
            <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px;">
              <strong class="mono">/dev/i2c-${esc(b.bus)}</strong>
              <span class="badge ${b.devices?.length ? 'ok' : ''} mono">${b.devices?.length || 0} device(s)</span>
            </div>
            ${b.devices?.length ? `<div style="display:flex;gap:8px;flex-wrap:wrap;">
              ${b.devices.map((d) => `<div style="padding:6px 10px;border-radius:6px;background:var(--surface-elev);border:1px solid var(--border);font-size:12px;">
                <strong class="mono" style="color:var(--accent, #e07a3f);">${esc(d.addr)}</strong>
                ${d.hint ? `<div style="font-size:10.5px;color:var(--text-muted);margin-top:2px;">${esc(d.hint)}</div>` : ''}
              </div>`).join('')}
            </div>` : '<div style="font-size:12px;color:var(--text-dim);">No responding addresses detected.</div>'}
          </div>`).join('')}
    </div>`;
  };

  const renderRulesTab = (chips, thermals, rules, helperOk) => {
    const zoneOpts = thermals.map((z) => `<option value="${esc(z.type)}">${esc(z.type)} (${fmtTemp(z.temp_c)})</option>`).join('')
      || '<option value="cpu-thermal">cpu-thermal</option>';
    const chipOpts = chips.map((c) => `<option value="${esc(c.chip)}">${esc(c.chip)}</option>`).join('')
      || '<option value="gpiochip0">gpiochip0</option>';

    return `
      <div class="card" style="margin-bottom:12px;">
        <div class="card-head">
          <span class="card-label">Live Thermal Zones</span>
          <div style="display:flex;gap:8px;align-items:center;">
            <label style="font-size:11.5px;display:inline-flex;align-items:center;gap:4px;cursor:pointer;">
              <input type="checkbox" data-auto-eval ${autoEvalRules ? 'checked' : ''} ${!isAdmin || !helperOk ? 'disabled' : ''} /> Auto-eval (5s while open)
            </label>
            <button type="button" class="btn sm" data-eval-rules ${!isAdmin || !helperOk || busy ? 'disabled' : ''}>Evaluate Now</button>
          </div>
        </div>
        <div style="display:flex;gap:8px;flex-wrap:wrap;">
          ${thermals.length ? thermals.map((z) => `<span class="badge mono ${z.temp_c >= 75 ? 'err' : z.temp_c >= 60 ? 'warn' : 'ok'}">${esc(z.type)}: ${fmtTemp(z.temp_c)}</span>`).join('') : '<span style="font-size:12px;color:var(--text-dim);">No /sys/class/thermal sensors reported.</span>'}
        </div>
      </div>

      ${isAdmin ? `<div class="card" style="margin-bottom:12px;">
        <div class="card-head"><span class="card-label">Add Thermal Fan / Relay Rule</span></div>
        <form data-rule-form style="display:flex;flex-wrap:wrap;gap:8px;align-items:flex-end;">
          <div style="flex:1 1 130px;"><label style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:3px;">Rule Name</label><input class="input" data-r-name placeholder="Rack Fan" required maxlength="48" /></div>
          <div style="flex:1 1 140px;"><label style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:3px;">Thermal Zone</label><select class="select" data-r-zone>${zoneOpts}</select></div>
          <div style="flex:0 0 88px;"><label style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:3px;">ON &ge; (°C)</label><input type="number" step="0.5" min="20" max="105" value="60" class="input mono" data-r-thresh /></div>
          <div style="flex:0 0 88px;"><label style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:3px;">Hyst (°C)</label><input type="number" step="0.5" min="0.5" max="25" value="5" class="input mono" data-r-hyst /></div>
          <div style="flex:0 0 118px;"><label style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:3px;">Chip</label><select class="select" data-r-chip>${chipOpts}</select></div>
          <div style="flex:0 0 72px;"><label style="display:block;font-size:11px;color:var(--text-muted);margin-bottom:3px;">Offset</label><input type="number" min="0" max="511" value="73" class="input mono" data-r-offset /></div>
          <button type="submit" class="btn primary sm" style="height:33px;" ${busy ? 'disabled' : ''}>Add Rule</button>
        </form>
      </div>` : ''}

      <div class="card">
        <div class="card-head"><span class="card-label">Configured Rules</span><span class="badge mono">${rules.length}</span></div>
        <div class="table-wrap"><table>
          <thead><tr><th>Name</th><th>Zone</th><th>ON / OFF</th><th>Pin</th><th>Last State</th><th></th></tr></thead>
          <tbody>
            ${rules.length ? rules.map((r) => `<tr>
              <td style="font-weight:600;">${esc(r.name)}</td>
              <td class="mono">${esc(r.zone_type)}</td>
              <td class="mono">&ge; ${fmtTemp(r.threshold_c)} / &le; ${fmtTemp(r.threshold_c - r.hysteresis_c)}</td>
              <td class="mono">${esc(r.chip)}:${esc(r.offset)}</td>
              <td>${r.last_active === true ? '<span class="badge ok">ON</span>' : r.last_active === false ? '<span class="badge">OFF</span>' : '<span class="badge">—</span>'}</td>
              <td>${isAdmin ? `<button type="button" class="btn danger sm" data-del-rule="${esc(r.id)}" ${busy ? 'disabled' : ''}>Delete</button>` : ''}</td>
            </tr>`).join('') : '<tr><td colspan="6" class="empty">No thermal automation rules saved. Note: FerroHelm keeps 0 background threads at idle — rules evaluate when you click Evaluate Now or enable Auto-eval while this view is open.</td></tr>'}
          </tbody>
        </table></div>
      </div>
    `;
  };

  function render() {
    if (disposed || !data) return;
    const chips = Array.isArray(data.chips) ? data.chips : [];
    const held = Array.isArray(data.held) ? data.held : [];
    const labels = data.labels || {};
    const rules = Array.isArray(data.rules) ? data.rules : [];
    const thermals = Array.isArray(data.thermals) ? data.thermals : [];
    const helperOk = Boolean(data.helper_available);

    let body = '';
    if (activeTab === 'pins') body = renderPinsTab(chips, held, labels, helperOk);
    else if (activeTab === 'pinout') body = renderPinoutTab(chips, labels);
    else if (activeTab === 'pwm') body = renderPwmTab();
    else if (activeTab === 'watch') body = renderWatchTab(chips, helperOk);
    else if (activeTab === 'i2c') body = renderI2cTab(helperOk);
    else body = renderRulesTab(chips, thermals, rules, helperOk);

    container.innerHTML = `
      <div class="toolbar" style="flex-wrap:wrap;gap:6px;margin-bottom:10px;">
        <button type="button" class="btn sm ${activeTab === 'pins' ? 'primary' : ''}" data-tab="pins">GPIO Pins</button>
        <button type="button" class="btn sm ${activeTab === 'pinout' ? 'primary' : ''}" data-tab="pinout">Header Pinout</button>
        <button type="button" class="btn sm ${activeTab === 'pwm' ? 'primary' : ''}" data-tab="pwm">PWM</button>
        <button type="button" class="btn sm ${activeTab === 'watch' ? 'primary' : ''}" data-tab="watch">Edge Watch</button>
        <button type="button" class="btn sm ${activeTab === 'i2c' ? 'primary' : ''}" data-tab="i2c">I2C Scanner</button>
        <button type="button" class="btn sm ${activeTab === 'rules' ? 'primary' : ''}" data-tab="rules">Thermal Rules</button>
        <button type="button" class="btn sm" data-refresh>Refresh</button>
        <span class="badge ${helperOk ? 'ok' : ''} mono" style="margin-left:auto;">${helperOk ? 'helper connected' : 'no helper / non-linux'} · ${held.length} latched</span>
      </div>
      ${notice ? `<div class="alert ${notice.kind === 'ok' ? 'ok' : 'err'}" style="margin-bottom:12px;display:flex;justify-content:space-between;align-items:center;"><span>${esc(notice.msg)}</span><button type="button" class="btn sm ghost" data-dismiss-notice>&times;</button></div>` : ''}
      ${body}
    `;

    container.querySelector('[data-refresh]')?.addEventListener('click', load);
    container.querySelector('[data-dismiss-notice]')?.addEventListener('click', () => { notice = null; render(); });
    container.querySelectorAll('[data-tab]').forEach((b) => {
      b.addEventListener('click', () => {
        const next = b.getAttribute('data-tab');
        if (next !== 'watch') stopWatch();
        if (next !== 'rules') { autoEvalRules = false; stopRuleTimer(); }
        activeTab = next;
        render();
      });
    });

    // Pins tab events
    container.querySelectorAll('[data-sel-chip]').forEach((b) => b.addEventListener('click', () => { selectedChip = b.getAttribute('data-sel-chip'); render(); }));
    container.querySelector('[data-pin-filter]')?.addEventListener('input', (e) => { filterText = e.target.value; render(); });
    container.querySelector('[data-only-free]')?.addEventListener('change', (e) => { showOnlyFree = e.target.checked; render(); });
    container.querySelector('[data-pulse-ms]')?.addEventListener('change', (e) => { pulseMs = Math.max(10, Math.min(5000, Number(e.target.value || 500))); });
    container.querySelector('[data-unlock-out]')?.addEventListener('change', (e) => { outputsUnlocked = e.target.checked; render(); });
    container.querySelector('[data-rel-all]')?.addEventListener('click', () => apiPost('/release', { all: true }, 'Released all latched GPIO outputs.'));

    container.querySelectorAll('[data-lbl-edit]').forEach((b) => b.addEventListener('click', () => { editingLabelKey = b.getAttribute('data-lbl-edit'); render(); }));
    container.querySelector('[data-lbl-cancel]')?.addEventListener('click', () => { editingLabelKey = null; render(); });
    container.querySelector('[data-lbl-save]')?.addEventListener('click', (e) => {
      const key = e.currentTarget.getAttribute('data-lbl-save');
      const [chip, off] = key.split(':');
      const label = container.querySelector('[data-lbl-input]')?.value ?? '';
      editingLabelKey = null;
      apiPost('/label', { chip, offset: Number(off), label }, 'Updated pin label.');
    });

    container.querySelectorAll('[data-read-pin]').forEach((b) => b.addEventListener('click', async () => {
      const [chip, off] = b.getAttribute('data-read-pin').split(':');
      try {
        const res = await ctx.apiFetch(`/api/m/gpio/line?chip=${encodeURIComponent(chip)}&offset=${off}`);
        notice = { kind: 'ok', msg: `${chip}:${off} = ${res.value ? 'HIGH (1)' : 'LOW (0)'}` };
      } catch (e) {
        notice = { kind: 'err', msg: e.message || 'Read failed' };
      }
      render();
    }));
    container.querySelectorAll('[data-set-pin]').forEach((b) => b.addEventListener('click', () => {
      const [chip, off, val] = b.getAttribute('data-set-pin').split(':');
      apiPost('/output', { chip, offset: Number(off), value: Number(val) }, `Set ${chip}:${off} -> ${Number(val) ? 'HIGH' : 'LOW'} (latched).`);
    }));
    container.querySelectorAll('[data-pulse-pin]').forEach((b) => b.addEventListener('click', () => {
      const [chip, off] = b.getAttribute('data-pulse-pin').split(':');
      apiPost('/pulse', { chip, offset: Number(off), value: 1, duration_ms: pulseMs }, `Pulsed ${chip}:${off} for ${pulseMs} ms.`);
    }));
    container.querySelectorAll('[data-rel-pin]').forEach((b) => b.addEventListener('click', () => {
      const [chip, off] = b.getAttribute('data-rel-pin').split(':');
      apiPost('/release', { chip, offset: Number(off) }, `Released ${chip}:${off}.`);
    }));

    // Pinout tab
    container.querySelectorAll('[data-board]').forEach((b) => b.addEventListener('click', () => { boardPreset = b.getAttribute('data-board'); render(); }));

    // PWM tab
    container.querySelectorAll('[data-pwm-duty]').forEach((inp) => {
      inp.addEventListener('input', (e) => {
        const key = inp.getAttribute('data-pwm-duty');
        const lbl = container.querySelector(`[data-pwm-duty-lbl="${key}"]`);
        if (lbl) lbl.textContent = `${e.target.value}%`;
      });
    });
    container.querySelectorAll('[data-pwm-apply]').forEach((b) => {
      b.addEventListener('click', () => {
        const [chip, ch] = b.getAttribute('data-pwm-apply').split(':');
        const key = `${chip}-${ch}`;
        const enabled = Boolean(container.querySelector(`[data-pwm-en="${key}"]`)?.checked);
        const freq_hz = Number(container.querySelector(`[data-pwm-freq="${key}"]`)?.value || 25000);
        const duty_pct = Number(container.querySelector(`[data-pwm-duty="${key}"]`)?.value || 0);
        apiPost('/pwm', { chip: Number(chip), channel: Number(ch), enabled, freq_hz, duty_pct }, `Updated pwmchip${chip}/pwm${ch}.`);
      });
    });

    // Edge watch tab
    container.querySelector('[data-watch-chip]')?.addEventListener('change', (e) => { watchChip = e.target.value; });
    container.querySelector('[data-watch-offset]')?.addEventListener('change', (e) => { watchOffset = Number(e.target.value || 0); });
    container.querySelector('[data-watch-start]')?.addEventListener('click', watchLoop);
    container.querySelector('[data-watch-stop]')?.addEventListener('click', () => { stopWatch(); render(); });
    container.querySelector('[data-watch-clear]')?.addEventListener('click', () => { watchLog = []; watchRiseCount = 0; watchFallCount = 0; render(); });

    // I2C tab
    container.querySelector('[data-scan-i2c]')?.addEventListener('click', scanI2c);

    // Rules tab
    container.querySelector('[data-eval-rules]')?.addEventListener('click', () => evalRulesNow(false));
    container.querySelector('[data-auto-eval]')?.addEventListener('change', (e) => {
      autoEvalRules = e.target.checked;
      stopRuleTimer();
      if (autoEvalRules) {
        evalRulesNow(true);
        ruleTimer = setInterval(() => {
          if (!disposed && !document.hidden && activeTab === 'rules' && autoEvalRules) evalRulesNow(true);
        }, 5000);
      }
    });
    container.querySelector('[data-rule-form]')?.addEventListener('submit', (e) => {
      e.preventDefault();
      apiPost('/rules', {
        name: container.querySelector('[data-r-name]')?.value?.trim() || '',
        zone_type: container.querySelector('[data-r-zone]')?.value || '',
        threshold_c: Number(container.querySelector('[data-r-thresh]')?.value || 60),
        hysteresis_c: Number(container.querySelector('[data-r-hyst]')?.value || 5),
        chip: container.querySelector('[data-r-chip]')?.value || 'gpiochip0',
        offset: Number(container.querySelector('[data-r-offset]')?.value || 0),
        active_high: true,
        enabled: true,
      }, 'Saved thermal automation rule.');
    });
    container.querySelectorAll('[data-del-rule]').forEach((b) => b.addEventListener('click', () => {
      apiPost('/rules/delete', { id: b.getAttribute('data-del-rule') }, 'Deleted thermal rule.');
    }));
  }

  async function load() {
    if (!data) container.innerHTML = '<div class="empty mono">Loading GPIO & hardware…</div>';
    try {
      const res = await ctx.apiFetch('/api/m/gpio/overview');
      if (disposed) return;
      data = res;
      render();
      ctx.onRefreshModules?.();
    } catch (e) {
      if (!disposed) container.innerHTML = `<div class="alert err">${esc(e.message)}</div>`;
    }
  }

  load();
  return () => {
    disposed = true;
    stopWatch();
    stopRuleTimer();
    container.innerHTML = '';
  };
}
