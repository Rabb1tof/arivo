const { createHmac } = require('node:crypto');
function totp(key, offset = 0) {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
  const bits = Array.from(key, (c) => alphabet.indexOf(c).toString(2).padStart(5, '0')).join('');
  const bytes = Buffer.from(bits.match(/.{8}/g).map((s) => parseInt(s, 2)));
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000) + offset));
  const mac = createHmac('sha1', bytes).update(counter).digest();
  return String((mac.readUInt32BE(mac[19] & 15) & 0x7fffffff) % 1000000).padStart(6, '0');
}

// Only the installed owner fixture is shared by consecutive Python and browser
// scenarios. Record the used step, never a one-time code or a new credential.
async function installedOtp(owner) {
  const delay = ((owner.otp_step ?? -1) + 1) * 30000 + 100 - Date.now();
  if (delay > 0) await new Promise((resolve) => setTimeout(resolve, delay));
  if (process.env.RUNNER_ENVIRONMENT === 'github-hosted') {
    const file = require('node:path').join(process.env.RUNNER_TEMP, '.owner-fixture');
    owner.otp_step = Math.floor(Date.now() / 30000);
    require('node:fs').writeFileSync(file, JSON.stringify(owner), { mode: 0o600 });
  }
  return totp(owner.secret);
}
module.exports = { totp, installedOtp };
