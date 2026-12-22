let csrfToken = '';

export function setCsrfToken(token) {
  csrfToken = token || '';
}

export async function apiFetch(path, options = {}) {
  const headers = new Headers(options.headers || {});
  const method = (options.method || 'GET').toUpperCase();
  if (csrfToken && method !== 'GET' && method !== 'HEAD') {
    headers.set('X-FerroHelm-CSRF', csrfToken);
  }
  if (options.json !== undefined) {
    headers.set('Content-Type', 'application/json');
  }
  const res = await fetch(path, {
    credentials: 'same-origin',
    ...options,
    headers,
    body: options.json !== undefined ? JSON.stringify(options.json) : options.body,
  });
  if (res.status === 401 && !path.startsWith('/api/auth/')) {
    window.dispatchEvent(new CustomEvent('fh:unauthorized'));
  }
  const ct = res.headers.get('content-type') || '';
  const data = ct.includes('application/json') ? await res.json() : await res.text();
  if (!res.ok) {
    const msg = typeof data === 'object' && data?.error ? data.error : `HTTP ${res.status}`;
    throw new Error(msg);
  }
  return data;
}

export function fmtBytes(bytes) {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  const i = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  const val = bytes / 1024 ** i;
  return `${val >= 100 ? val.toFixed(0) : val >= 10 ? val.toFixed(1) : val.toFixed(2)} ${units[i]}`;
}

export function fmtRate(bps) {
  return `${fmtBytes(bps)}/s`;
}

export function fmtUptime(secs) {
  if (!Number.isFinite(secs) || secs < 0) return '—';
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (d > 0) return `${d}d ${h}h ${m}m`;
  if (h > 0) return `${h}h ${m}m`;
  return `${m}m ${Math.floor(secs % 60)}s`;
}

function clockIs24h() {
  try {
    const raw = localStorage.getItem('fh-ui-prefs');
    if (raw) {
      const p = JSON.parse(raw);
      if (typeof p.clock_24h === 'boolean') return p.clock_24h;
    }
  } catch {
    // ignore
  }
  return true;
}

export function fmtTemp(celsius, unit = 'c') {
  if (!Number.isFinite(Number(celsius))) return '—';
  const c = Number(celsius);
  if (unit === 'f') return `${(c * 9 / 5 + 32).toFixed(1)} °F`;
  return `${c.toFixed(1)} °C`;
}

export function fmtTime(unixMs) {
  if (!unixMs) return '—';
  return new Date(unixMs).toLocaleTimeString([], {
    hour12: !clockIs24h(),
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  });
}

export function fmtDateTime(unixMs) {
  if (!unixMs) return '—';
  return new Date(unixMs).toLocaleString([], {
    year: 'numeric',
    month: 'short',
    day: '2-digit',
    hour12: !clockIs24h(),
    hour: '2-digit',
    minute: '2-digit',
  });
}
