// Save only per-function V8 counters from our own static modules. Never retain
// page HTML, browser storage, request bodies or URLs with session information.
const fs = require('node:fs');
const path = require('node:path');
const sources = path.join(__dirname, '..', 'web');
const modules = fs
  .readdirSync(sources)
  .filter((name) => name.endsWith('.js'))
  .sort();

async function startCoverage(page, suite) {
  const dir = process.env.ARIVO_UI_COVERAGE;
  if (!dir) return async () => {};
  await page.coverage.startJSCoverage({ resetOnNavigation: false });
  const stats = {};
  return async (resume = false) => {
    for (const script of await page.coverage.stopJSCoverage()) {
      if (!script.url?.startsWith('http://')) continue;
      const location = new URL(script.url);
      const file = location.pathname.slice(1);
      if (!['localhost', '127.0.0.1'].includes(location.hostname) || !modules.includes(file))
        continue;
      const source = fs.readFileSync(path.join(sources, file), 'utf8').replaceAll('\r\n', '\n');
      if (script.source && source !== script.source.replaceAll('\r\n', '\n'))
        throw Error('UI coverage and local source differ in ' + file);
      const counters = (stats[file] ??= {});
      for (const fn of script.functions) {
        const entry = fn.ranges[0];
        if (!entry || (entry.startOffset === 0 && !fn.functionName)) continue;
        const key = entry.startOffset + '-' + entry.endOffset;
        const counter = (counters[key] ??= {
          name: fn.functionName,
          line: source.slice(0, entry.startOffset).split('\n').length,
          hit: false,
        });
        counter.hit ||= entry.count > 0;
      }
    }
    if (resume) {
      await page.coverage.startJSCoverage({ resetOnNavigation: false });
      return;
    }
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, suite + '.json'), JSON.stringify(stats));
  };
}

function report(dir) {
  const data = {};
  for (const suite of ['browser', 'installed']) {
    const file = path.join(dir, suite + '.json');
    if (!fs.existsSync(file)) continue;
    for (const [module, entries] of Object.entries(JSON.parse(fs.readFileSync(file, 'utf8')))) {
      const row = (data[module] ??= {});
      for (const [key, item] of Object.entries(entries)) {
        const merged = (row[key] ??= item);
        merged.hit ||= item.hit;
      }
    }
  }
  const unseen = modules.filter((k) => !data[k]);
  if (unseen.length)
    throw Error('UI modules not loaded by browser scenarios: ' + unseen.join(', '));
  console.log('### Browser coverage');
  console.log(
    'V8 entry counters in browser workflows. Includes anonymous callbacks, excludes top-level scripts and Node-only tests.\n',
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
if (require.main === module) report(process.argv[2]);
