const paths = {
  download: 'M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4',
  external: 'M14 4h6v6M20 4 10 14M10 5H5a1 1 0 0 0-1 1v13a1 1 0 0 0 1 1h13a1 1 0 0 0 1-1v-5',
  cleanup:
    'M3.5 6.5h17M9 6.5V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2.5m-9.5 0 1 12.5a2 2 0 0 0 2 2h7a2 2 0 0 0 2-2l1-12.5M10 10v7m4-7v7',
  palette:
    'M12 2a10 10 0 1 0 0 20h1a2.1 2.1 0 0 0 1.5-3.5 2.3 2.3 0 0 1 1.6-4h2.5A3.5 3.5 0 0 0 22 11 10 10 0 0 0 12 2Zm-5.8 9h.1M9 7h.1M14 6.5h.1M18 10h.1',
  overview: 'M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z',
  monitor: 'M2 12h5l3-9 4 18 3-9h5',
  projects: 'M12 2 3 7l9 5 9-5-9-5ZM3 7v10l9 5 9-5V7M12 12v10M7.5 4.5l9 5',
  domains:
    'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0M2 12h20M12 2c5 5.5 5 14.5 0 20-5-5.5-5-14.5 0-20Z',
  events: 'M5 4v5H1M4 9a9 9 0 1 1 .5 7M12 7v5l3 2',
  telegram: 'M2 10.5 22 3l-3.5 18-7.5-5.5-4 3v-5l10-7-8 8',
  alerts: 'M6 9a6 6 0 1 1 12 0c0 6 3 6 3 8H3c0-2 3-2 3-8Zm4 11q2 3 4 0M12 2V1',
  settings: 'M3 6h6m4 0h8M3 18h10m4 0h4M3 12h2m4 0h12M9 4h4v4H9zM5 10h4v4H5zM13 16h4v4h-4z',
  cpu: 'M5 5h14v14H5zM9 9h6v6H9zM9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3',
  ram: 'M2 6h20v11H2zM5 10v3m4-3v3m4-3v3m5-3v3M5 17v2m4-2v2m6-2v2m4-2v2',
  disk: 'M2 13h20v6a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1zM2 13l3-9h14l3 9M6 16.5h.3m3 0h.3',
  net: 'M7 3v17M3 16l4 4 4-4M17 21V4m-4 4 4-4 4 4',
  up: 'M12 20V4m-6 6 6-6 6 6',
  down: 'M12 4v16m-6-6 6 6 6-6',
  list: 'M4 5h16M4 12h16M4 19h16',
  table: 'M3 4h18v16H3zM3 9h18M3 14h18M9 9v11',
  sun: 'M17 12a5 5 0 1 1-10 0 5 5 0 0 1 10 0ZM12 1v2m0 18v2M1 12h2m18 0h2M4 4l1.5 1.5m13 13L20 20M20 4l-1.5 1.5m-13 13L4 20',
  moon: 'M21 13A9 9 0 1 1 11 3a7 7 0 0 0 10 10Z',
  plus: 'M5 12h14M12 5v14',
  close: 'M5 5l14 14M19 5 5 19',
  more: 'M5 12h.2M12 12h.2M19 12h.2',
  check: 'M4 12l5 5L20 6',
  cloud: 'M7 18H6a5 5 0 1 1 0-10 7 7 0 0 1 13.5 2 4 4 0 0 1-.5 8h-2M12 22V12m-4 4 4-4 4 4',
  terminal: 'M4 5l7 7-7 7m9-1h7',
  layers: 'M2 7l10-5 10 5-10 5-10-5Zm0 5 10 5 10-5M2 17l10 5 10-5',
  lock: 'M5 10h14v11H5zM8 10V7a4 4 0 0 1 8 0v3M12 15v2',
  info: 'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0M12 11v6M12 7h.1',
  rotate: 'M4 10a8 8 0 1 1 1 7M4 4v6h6',
  database:
    'M3 6a9 3.5 0 1 0 18 0 9 3.5 0 1 0-18 0M3 6v12a9 3.5 0 0 0 18 0V6M3 12a9 3.5 0 0 0 18 0',
  server: 'M3 4h18v6H3zM3 14h18v6H3zM6 7h.3M6 17h.3',
  language:
    'M2 5h12M8 3v2m4 0c-.8 4.7-4.1 8.7-9 11m2-8c1.4 3.2 3.4 5.2 6.3 6.3M12 21l4.8-12H18l4 12m-8.3-4h6.6',
  switchServer: 'M3 7h17m-4-4 4 4-4 4M21 17H4m4-4-4 4 4 4',
  users: 'M3 21v-2a7 5 0 0 1 14 0v2M14 7a4 4 0 1 1-8 0 4 4 0 1 1 8 0ZM17 12l2 2 3-4',
  people:
    'M2 21v-2a7 5 0 0 1 14 0v2M13 7a4 4 0 1 1-8 0 4 4 0 1 1 8 0ZM16 3a4 4 0 0 1 0 8M18 14a5 5 0 0 1 4 5v2',
  clock: 'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0M12 6v6l4 2',
};
function I(k, n = 18) {
  return `<svg width="${n}" height="${n}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${k === 'more' ? 3.4 : 1.75}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="${paths[k]}"/></svg>`;
}
const $ = (s) => document.querySelector(s),
  esc = (s) =>
    String(s).replace(
      /[&<>"']/g,
      (v) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[v],
    );

Object.assign(paths, {
  nodes: paths.server,
  traffic: paths.net,
  journal: paths.list,
  services: paths.layers,
  security: 'M12 2l8 3v6c0 6-5 9-8 11-3-2-8-5-8-11V5zM8 11l3 3 5-5',
});
Object.assign(paths, {
  branch:
    'M6 3v12m12-6c0 5-12 1-12 8M9 19a3 3 0 1 1-6 0 3 3 0 0 1 6 0M21 6a3 3 0 1 1-6 0 3 3 0 1 1 6 0',
  pause: 'M8 5v14m8-14v14',
  play: 'M6 4v16l13-8z',
});
paths.scenic =
  'M5 4H19A2 2 0 0 1 21 6V18A2 2 0 0 1 19 20H5A2 2 0 0 1 3 18V6A2 2 0 0 1 5 4ZM3 16L9 10L14 15L17 12L21 16M14 8H15';
Object.assign(paths, {
  integrations: 'M8 3v5m8-5v5M5 8h14v2a7 7 0 0 1-14 0zM12 17v4',
  discord:
    'M8 4 4 6Q1 12 2 17l5 3 2-3m7-13 4 2q3 6 2 11l-5 3-2-3M7 16q5 3 10 0M8 6q4-1.6 8 0M9 11v2m6-2v2',
  mail: 'M3 5h18v14H3z M3 6l9 7 9-7',
  hook: 'M2 12a5 5 0 0 1 5-5h3m4 0h3a5 5 0 1 1 0 10h-3M10 17H7a5 5 0 0 1-5-5M8 12h8',
  outline: 'M4 10V6l8-4 8 4v12l-8 4-8-4v-4h5m5-4v4l-2 2-2-2v-4l2-2z',
});
export { I, $, esc };
