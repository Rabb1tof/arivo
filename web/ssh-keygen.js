// The recipient's browser generates the key. Only the OpenSSH public line
// belongs in a form, a profile or an HTTP request.
const bytes = (text) => new TextEncoder().encode(text);
const join = (...parts) => {
  const blob = new Uint8Array(parts.reduce((size, p) => size + p.length, 0));
  let offset = 0;
  for (const p of parts) {
    blob.set(p, offset);
    offset += p.length;
  }
  return blob;
};
function number(n) {
  const buf = new Uint8Array(4);
  new DataView(buf.buffer).setUint32(0, n);
  return buf;
}
function field(data) {
  const raw = typeof data === 'string' ? bytes(data) : data;
  return join(number(raw.length), raw);
}
function decode(s) {
  return Uint8Array.from(atob(s.replaceAll('-', '+').replaceAll('_', '/')), (c) => c.charCodeAt(0));
}
const encode = (raw) => btoa(String.fromCharCode(...raw));

export async function generateKeyPair(label = 'Arivo') {
  if (globalThis.location?.protocol !== 'https:' || !globalThis.crypto?.subtle)
    throw Error('Для создания ключа на этом устройстве откройте панель по HTTPS.');
  const comment =
    String(label)
      .replace(/[^a-zA-Z0-9._@ -]/g, '')
      .trim()
      .slice(0, 64) || 'Arivo';
  let pair;
  try {
    pair = await crypto.subtle.generateKey('Ed25519', true, ['sign', 'verify']);
  } catch {
    throw Error(
      'Браузер не поддерживает создание Ed25519. Обновите его или добавьте готовый файл .pub.',
    );
  }
  const jwk = await crypto.subtle.exportKey('jwk', pair.privateKey);
  const pub = decode(jwk.x);
  const seed = decode(jwk.d);
  const keyType = field('ssh-ed25519');
  const publicBlob = join(keyType, field(pub));
  const check = crypto.getRandomValues(new Uint8Array(4));
  const record = join(check, check, publicBlob, field(join(seed, pub)), field(comment));
  const padding = Uint8Array.from({ length: (8 - (record.length % 8)) % 8 }, (_, i) => i + 1);
  const body = join(
    bytes('openssh-key-v1\0'),
    field('none'),
    field('none'),
    field(''),
    number(1),
    field(publicBlob),
    field(join(record, padding)),
  );
  const lines = encode(body).match(/.{1,70}/g);
  seed.fill(0);
  record.fill(0);
  body.fill(0);
  return {
    publicKey: 'ssh-ed25519 ' + encode(publicBlob) + ' ' + comment,
    privateKey: [
      '-----BEGIN OPENSSH PRIVATE KEY-----',
      ...lines,
      '-----END OPENSSH PRIVATE KEY-----',
      '',
    ].join('\n'),
  };
}

export function downloadKey(privateKey, filename = 'arivo_ed25519') {
  const url = URL.createObjectURL(new Blob([privateKey], { type: 'application/octet-stream' }));
  try {
    const link = document.createElement('a');
    link.download = filename.replace(/[^a-zA-Z0-9_.-]/g, '_').slice(0, 96) || 'arivo_ed25519';
    link.href = url;
    link.click();
  } finally {
    setTimeout(() => URL.revokeObjectURL(url), 30000);
  }
}
