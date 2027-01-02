// Shared UI preference presets, external module icons, and sidebar category mapping.

export const SIDEBAR_CATEGORIES = [
  'Overview',
  'Observe',
  'System',
  'Server Stack',
  'Ops & Automation',
  'Admin',
];

export const ACCENT_PRESETS = [
  { id: 'orange', label: 'Iron Orange', dark: '#e07a3f', light: '#a84f1d' },
  { id: 'blue', label: 'Slate Blue', dark: '#4c9aff', light: '#1d5eb8' },
  { id: 'emerald', label: 'Emerald', dark: '#34c77b', light: '#147a47' },
  { id: 'violet', label: 'Violet', dark: '#9b7bff', light: '#623dc2' },
  { id: 'rose', label: 'Rose', dark: '#f06284', light: '#b3284d' },
  { id: 'amber', label: 'Amber', dark: '#e5a93b', light: '#9a6209' },
];

export const DEFAULT_UI_PREFS = {
  theme: 'dark',
  accent_color: 'orange',
  font_size: 'md',
  density: 'comfortable',
  corner_radius: 'default',
  reduce_motion: false,
  temp_unit: 'c',
  clock_24h: true,
  chart_points: 60,
  default_view: 'overview',
  sidebar_compact: false,
  sidebar_grouping: 'category',
  highlight_external_modules: true,
};

export const DEFAULT_MODULE_CATEGORIES = {
  'metrics-history': 'Observe',
  alerts: 'Observe',
  services: 'System',
  storage: 'System',
  'disk-usage': 'System',
  gpio: 'System',
  network: 'System',
  firewall: 'System',
  users: 'System',
  packages: 'System',
  scheduler: 'System',
  power: 'System',
  'web-proxy': 'Server Stack',
  containers: 'Server Stack',
  vms: 'Server Stack',
  shares: 'Server Stack',
  databases: 'Server Stack',
  dns: 'Server Stack',
  mail: 'Server Stack',
  backups: 'Server Stack',
  apps: 'Server Stack',
  tunnels: 'Ops & Automation',
  scripts: 'Ops & Automation',
};

// Unique crisp 24x24 stroke icons for every external module (replaces generic dots).
export const MODULE_ICONS = {
  alerts: 'M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9M13.7 21a2 2 0 0 1-3.4 0',
  apps: 'M12 2 2 7l10 5 10-5-10-5zM2 17l10 5 10-5M2 12l10 5 10-5',
  backups: 'M21 8v13H3V8M1 3h22v5H1zM10 12h4',
  containers: 'M21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16zM3.3 7 12 12l8.7-5M12 22V12',
  databases: 'M12 3c-4.97 0-9 1.34-9 3v12c0 1.66 4.03 3 9 3s9-1.34 9-3V6c0-1.66-4.03-3-9-3zM3 6c0 1.66 4.03 3 9 3s9-1.34 9-3M3 12c0 1.66 4.03 3 9 3s9-1.34 9-3',
  'disk-usage': 'M3 3h18v18H3zM3 12h18M12 3v9M14 12v9',
  dns: 'M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zM2 12h20M12 2a14 14 0 0 1 0 20',
  firewall: 'M12 2 4 5v6c0 5.25 3.4 9.74 8 11 4.6-1.26 8-5.75 8-11V5l-8-3zM8 11h8M12 8v8',
  gpio: 'M9 3v3M15 3v3M9 18v3M15 18v3M3 9h3M3 15h3M18 9h3M18 15h3M6 6h12v12H6zM10 10h4v4h-4z',
  mail: 'M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zm18 2-10 7L2 6',
  'metrics-history': 'M3 3v18h18M7 14l4-4 4 3 5-6',
  network: 'M9 3h6v4H9zM3 17h6v4H3zM15 17h6v4h-6zM12 7v5M6 17v-5h12v5',
  packages: 'M16.5 9.4 7.5 4.2M21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16zM12 12v10',
  power: 'M12 2v10M18.36 6.64a9 9 0 1 1-12.73 0',
  scheduler: 'M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm0 5v5l3.5 2',
  scripts: 'M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM10 13l4 2.5-4 2.5v-5z',
  services: 'M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8zM12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M4.93 19.07l1.41-1.41M17.66 6.34l1.41-1.41',
  shares: 'M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM9 14l3-3 3 3M12 11v6',
  storage: 'M2 12h20M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11zM6 16h.01M10 16h.01',
  tunnels: 'M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71',
  users: 'M17 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM23 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75',
  updates: 'M21 12a9 9 0 1 1-2.64-6.36M21 3v6h-6',
  vms: 'M2 4h20v12H2zM8 20h8M12 16v4M6 8h4M6 12h8',
  'web-proxy': 'M3 12h6l3-7 3 14 3-7h3',
};

const DEFAULT_EXT_ICON = 'M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z';

export function moduleIcon(id) {
  return MODULE_ICONS[id] || DEFAULT_EXT_ICON;
}

export function moduleCategory(id, overrides = {}) {
  const custom = overrides?.[id];
  if (custom && SIDEBAR_CATEGORIES.includes(custom)) return custom;
  return DEFAULT_MODULE_CATEGORIES[id] || 'Server Stack';
}

export function resolveTheme(choice) {
  if (choice === 'system') {
    return window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
  }
  return choice === 'light' ? 'light' : 'dark';
}

export function loadCachedUiPrefs() {
  try {
    const raw = localStorage.getItem('fh-ui-prefs');
    return raw ? { ...DEFAULT_UI_PREFS, ...JSON.parse(raw) } : { ...DEFAULT_UI_PREFS };
  } catch {
    return { ...DEFAULT_UI_PREFS };
  }
}

export function applyUiPrefs(input = {}) {
  const p = { ...DEFAULT_UI_PREFS, ...input };
  const root = document.documentElement;
  const resolved = resolveTheme(p.theme);
  root.dataset.theme = resolved;
  root.dataset.accent = p.accent_color || 'orange';
  root.dataset.density = p.density === 'compact' ? 'compact' : 'comfortable';
  root.dataset.radius = ['sharp', 'rounded'].includes(p.corner_radius) ? p.corner_radius : 'default';
  root.dataset.motion = p.reduce_motion ? 'reduced' : 'full';
  root.dataset.font = ['sm', 'md', 'lg', 'xl', '2xl', '3xl'].includes(p.font_size) ? p.font_size : 'md';
  try {
    localStorage.setItem('fh-theme', p.theme);
    localStorage.setItem('fh-ui-prefs', JSON.stringify(p));
  } catch {
    // ignore storage quota
  }
  return resolved;
}
