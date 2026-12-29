#!/usr/bin/env bash
# Prefer the Chromium build pinned by Playwright. Hosted images generally
# already provide its shared libraries, so verify before installing extras.
set -euo pipefail
npx --no-install playwright install chromium --only-shell
probe() {
    node -e "require('playwright').chromium.launch({headless:true}).then(b=>b.close()).catch(e=>{ console.error(e.message); process.exitCode=1; })"
}
if ! probe; then
    npx --no-install playwright install-deps chromium
    probe
fi
