// Save only per-function V8 counters from our own static modules. Never retain
// page HTML, browser storage, request bodies or URLs with session information.
const fs = require('node:fs');
const { createHash } = require('node:crypto');
const path = require('node:path');
const sources = path.join(__dirname, '..', 'web');
const controlled = [
  'controls',
  'language-controls',
  'profile-languages',
  'pseudo-language',
  'channel-languages',
  'package-languages',
  'event-languages',
  'release-languages',
  'release-languages-peer',
  'docker-browser',
  'basic-access',
  'basic-launch',
  'basic-system',
  'source-logs',
  'diagnostics',
  'server-observation',
  'connection-usage',
  'launch-impact',
  'first-step-dns',
  'domain-languages',
  'compose-link',
  'navigation-controls',
  'operations-review-controls',
  'ssh-identity-controls',
  'ssh-admin-controls',
  'ssh-protection-controls',
  'ssh-ports',
  'deployment-review-controls',
  'automation-regression',
  'cleanup-controls',
  'update-review-controls',
  'template-tag-controls',
  'node-route-controls',
  'dashboard-controls',
  'backup-placement-controls',
  'ports',
  'proxy',
  'tooltips',
  'tooltips-mobile',
  'domain-detach',
  'instance-removal',
  'lifecycle',
  'proxy-bootstrap',
  'session-controls',
];
const loopback = ['browser', 'installed', 'installed-outline', 'installed-headscale'];
const local = new Set(['localhost', '127.0.0.1', '::1', '[::1]', '::ffff:127.0.0.1']);
const modules = fs
  .readdirSync(sources)
  .filter((name) => name.endsWith('.js'))
  .sort();

function source(file) {
  return fs.readFileSync(path.join(sources, file), 'utf8').replaceAll('\r\n', '\n');
}
function version() {
  const hash = createHash('sha256');
  for (const name of modules) hash.update(name).update(source(name));
  return hash.digest('hex');
}
async function startCoverage(page, suite) {
  const dir = process.env.ARIVO_UI_COVERAGE;
  if (!dir) return async () => {};
  const fixture = controlled.includes(suite);
  if (!fixture && !loopback.includes(suite)) throw Error('Unknown UI coverage suite ' + suite);
  let phase = fixture ? 'controlled' : 'live';
  // A local URL alone is insufficient: route.fulfill can replace an API
  // response without opening a socket. Demote the whole interval if Chromium
  // cannot confirm a real loopback response, even if a future scenario forgets
  // to mark a controlled phase. Never persist URLs, bodies or peer addresses.
  const transports = [];
  const observe = (response) => {
    if (phase !== 'live') return;
    const url = new URL(response.url());
    if (!url.pathname.startsWith('/api/v1/')) return;
    transports.push(
      response.serverAddr().then(
        (peer) => local.has(url.hostname) && local.has(peer?.ipAddress) && peer.port > 0,
        () => false,
      ),
    );
  };
  if (!fixture) page.on('response', observe);
  await page.coverage.startJSCoverage({ resetOnNavigation: false });
  const stats = {};
  const intervals = { live: 0, controlled: 0, unverified: 0 };
  return async (resume = false, next = phase) => {
    if (!['controlled', 'live'].includes(next) || (fixture && next !== 'controlled'))
      throw Error('Invalid UI coverage phase');
    const scripts = await page.coverage.stopJSCoverage();
    const verified = (await Promise.all(transports.splice(0))).every(Boolean);
    const live = phase === 'live' && verified;
    intervals[live ? 'live' : phase === 'controlled' ? 'controlled' : 'unverified'] += 1;
    for (const script of scripts) {
      if (!script.url) continue;
      const location = new URL(script.url);
      const file = location.pathname.slice(1);
      const app = fixture
        ? location.origin === 'https://panel.arivo.test'
        : local.has(location.hostname);
      if (!app || !modules.includes(file)) continue;
      const code = source(file);
      if (script.source && code !== script.source.replaceAll('\r\n', '\n'))
        throw Error('UI coverage and local source differ in ' + file);
      const counters = (stats[file] ??= {});
      for (const fn of script.functions) {
        const entry = fn.ranges[0];
        if (!entry || (entry.startOffset === 0 && !fn.functionName)) continue;
        const key = entry.startOffset + '-' + entry.endOffset;
        const counter = (counters[key] ??= {
          name: fn.functionName,
          line: code.slice(0, entry.startOffset).split('\n').length,
          hit: false,
          live: false,
        });
        counter.hit ||= entry.count > 0;
        counter.live ||= live && entry.count > 0;
      }
    }
    if (resume) {
      phase = next;
      await page.coverage.startJSCoverage({ resetOnNavigation: false });
      return;
    }
    if (!fixture) page.off('response', observe);
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(
      path.join(dir, suite + '.json'),
      JSON.stringify({ format: 2, version: version(), stats, intervals }),
    );
  };
}

function report(dir, liveOnly, requireAll) {
  const data = {};
  const suites = [...loopback, ...controlled];
  const intervals = { live: 0, controlled: 0, unverified: 0 };
  const sourceVersion = version();
  for (const suite of suites) {
    const file = path.join(dir, suite + '.json');
    if (!fs.existsSync(file)) {
      if (requireAll) throw Error('Missing UI coverage suite: ' + suite);
      continue;
    }
    const snapshot = JSON.parse(fs.readFileSync(file, 'utf8'));
    if (snapshot.format !== 2 || snapshot.version !== sourceVersion)
      throw Error('Stale UI counters for ' + suite);
    if (requireAll && !Object.keys(snapshot.stats).length)
      throw Error('Empty UI coverage suite: ' + suite);
    for (const kind of Object.keys(intervals)) intervals[kind] += snapshot.intervals[kind];
    for (const [module, entries] of Object.entries(snapshot.stats)) {
      const row = (data[module] ??= {});
      for (const [key, item] of Object.entries(entries)) {
        // Both views have the same denominator, including modules or
        // callbacks discovered only by controlled-response scenarios.
        const merged = (row[key] ??= { ...item, hit: false });
        merged.hit ||= liveOnly ? item.live === true : item.hit;
      }
    }
  }
  const unseen = modules.filter((k) => !data[k]);
  if (unseen.length)
    throw Error('UI modules not loaded by browser scenarios: ' + unseen.join(', '));
  console.log(
    liveOnly
      ? '### Browser coverage with real APIs'
      : '### Browser coverage including controlled API responses',
  );
  console.log(
    'V8 entry counters in browser workflows. Includes anonymous callbacks, excludes top-level scripts and Node-only tests.\n',
  );
  if (liveOnly && !intervals.live) throw Error('No live UI coverage intervals');
  console.log(
    'Both reports count the same V8 entries. Intervals with loopback APIs: ' +
      intervals.live +
      ', controlled: ' +
      intervals.controlled +
      ', unverified transport: ' +
      intervals.unverified +
      '. The live report excludes controlled and unverified intervals. Entry hits do not prove every branch.\n',
  );
  console.log('| Module | Entered | Reported by V8 |');
  console.log('| --- | ---: | ---: |');
  let hit = 0,
    total = 0;
  const gaps = [];
  for (const module of modules) {
    const entries = Object.values(data[module]);
    const coverage = entries.filter((row) => row.hit).length;
    console.log('| ' + module + ' | ' + coverage + ' | ' + entries.length + ' |');
    total += entries.length;
    hit += coverage;
    for (const row of entries.filter((row) => !row.hit))
      gaps.push(module + ':' + row.line + ' ' + (row.name || '(anonymous)'));
  }
  if (!total) throw Error('No V8 counters');
  console.log('| **Total** | **' + hit + '** | **' + total + '** |');
  if (gaps.length)
    console.log(
      '\n<details><summary>Functions without browser hits</summary>\n\n```\n' +
        gaps.join('\n') +
        '\n```\n</details>',
    );
}
module.exports = { startCoverage };
if (require.main === module)
  report(
    process.argv[2],
    process.argv.includes('--live-only'),
    process.argv.includes('--require-all'),
  );
