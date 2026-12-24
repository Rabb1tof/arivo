// Fixed-resolution pixel landscape. The header only needs a single paint.
function panorama(el) {
  const c = el.getContext('2d'),
    w = (el.width = 600),
    h = (el.height = 104);
  let seed = 444;
  function random() {
    seed = (1664525 * seed + 1013904223) >>> 0;
    return seed / 4294967296;
  }
  const R = (a, b) => a + Math.floor(random() * (b - a + 1));
  function rect(x, y, a, b, col) {
    c.fillStyle = col;
    c.fillRect(Math.floor(x), Math.floor(y), a, b);
  }
  function line(x1, y1, x2, y2, col) {
    const d = Math.max(1, Math.abs(x1 - x2), Math.abs(y1 - y2));
    for (let i = 0; i <= d; i++)
      rect(x1 + ((x2 - x1) * i) / d, y1 + ((y2 - y1) * i) / d, 1, 1, col);
  }
  function gradient(start, end, palette) {
    const g = c.createLinearGradient(0, start, 0, end);
    palette.forEach((v, i) => g.addColorStop(i / (palette.length - 1), v));
    return g;
  }
  rect(
    0,
    0,
    w,
    h,
    gradient(0, 71, ['#282b63', '#5753a4', '#9470bd', '#e7959d', '#ffae79', '#ffdb91']),
  );
  // Sun, thin banks of backlit clouds, evening stars.
  const sun = 423,
    sy = 45;
  const glow = c.createRadialGradient(sun, sy, 7, sun, sy, 98);
  glow.addColorStop(0, '#ffb354e6');
  glow.addColorStop(0.4, '#ff805e57');
  glow.addColorStop(1, '#da638000');
  rect(0, 0, w, h, glow);
  for (let i = 0; i < 82; i++) {
    const x = R(30, 600),
      y = R(1, 32);
    rect(x, y, 1, 1, '#ffe6d2a0');
    if (i % 18 === 1) {
      rect(x - 1, y, 3, 1, '#ffe8cd99');
      rect(x, y - 1, 1, 3, '#ffefe7bb');
    }
  }
  for (let y = -13; y <= 13; y++) {
    let d = Math.round(Math.sqrt(13.3 ** 2 - y ** 2));
    rect(sun - d, sy + y, d * 2 + 1, 1, y < 6 ? '#fff5b3' : '#ffdf89');
  }
  function cloud(x, y, n, color, edge) {
    for (let i = 0; i < n; i++) {
      let l = R(3, n + 6),
        x1 = x + R(-2 * n, 2 * n),
        y1 = y - R(0, Math.floor(n / 3));
      rect(x1, y1, l, y - y1 + 1, color);
      if (i % 2 == 0) rect(x1 + R(0, 4), y + 1, l - 2, 1, edge);
    }
    rect(x - 2 * n, y + 3, n, 1, edge);
    rect(x + n, y + 2, n, 1, edge);
  }
  cloud(319, 27, 17, '#9269ad', '#f399a6');
  cloud(342, 30, 8, '#be7eb8', '#ffac9e');
  cloud(507, 23, 19, '#775ca3', '#ef90ab');
  cloud(475, 27, 9, '#a16daa', '#ffa196');
  cloud(395, 41, 7, '#ffab8b', '#ffd387');
  cloud(442, 48, 5, '#ffb873', '#ffcd81');
  cloud(354, 45, 11, '#eb9495', '#ffbd87');
  function tree(x, y, H, col) {
    rect(x, y - H, 1, H, col);
    for (let dy = 2; dy < H * 0.89; dy++) {
      let a = Math.floor((dy % 5 === 1 ? 0.12 : 0.21) * dy * random() + dy * 0.07);
      rect(x - a, y - H + dy, 1 + a + Math.floor(a * random() + 0.5), 1, col);
    }
  }
  function ridge(points, col, shadow, noise, trees = 0, base = 72) {
    let j = 0,
      rough = 0;
    for (let x = 0; x < w; x++) {
      if (x > points[j + 1][0]) j++;
      const [x0, y0] = points[j],
        [x1, y1] = points[j + 1];
      rough = 0.76 * rough + (random() - 0.5) * noise;
      const y = Math.floor(y0 + ((y1 - y0) * (x - x0)) / (x1 - x0) + rough);
      if (y > base) continue;
      rect(x, y, 1, base - y + 1, col);
      if (shadow) {
        let light = x < sun ? y1 > y0 : y1 < y0;
        if (light)
          rect(
            x,
            y,
            1,
            Math.min(base - y, Math.max(1, Math.floor((x - x0) * 0.62 + rough * 2))),
            shadow,
          );
      }
      if (trees && random() < 0.58) {
        const size = R(2, trees);
        if (y < base - 1) tree(x, y + 1, size, col);
      }
    }
  }
  ridge(
    [
      [0, 37],
      [267, 27],
      [327, 52],
      [350, 38],
      [383, 58],
      [399, 49],
      [421, 62],
      [438, 56],
      [447, 59],
      [468, 40],
      [501, 59],
      [567, 16],
      [600, 23],
    ],
    '#966499',
    '#cc7c91',
    1.8,
  );
  ridge(
    [
      [0, 25],
      [248, 51],
      [307, 32],
      [322, 46],
      [337, 42],
      [365, 60],
      [380, 55],
      [410, 67],
      [436, 64],
      [466, 53],
      [474, 56],
      [498, 35],
      [517, 53],
      [562, 33],
      [600, 26],
    ],
    '#584883',
    '#8561a0',
    2.4,
  );
  ridge(
    [
      [0, 40],
      [295, 29],
      [314, 47],
      [339, 53],
      [357, 63],
      [385, 65],
      [410, 72],
      [439, 72],
      [463, 62],
      [485, 56],
      [510, 64],
      [564, 31],
      [600, 41],
    ],
    '#393a70',
    null,
    1.3,
    3,
  );
  rect(0, 72, 600, 32, gradient(72, 104, ['#f79d85', '#a975a3', '#59569b', '#343b70']));
  for (let i = 0; i < 368; i++) {
    let x = R(302, 550),
      y = R(72, 104),
      l = R(1, 16);
    rect(x, y, l, 1, random() < 0.5 ? '#5c578964' : '#ffac923d');
  }
  for (let i = 0; i < 96; i++) {
    let y = R(72, 101),
      j = R(-4, 4) + R(-1, 1) * (y - 72) * 0.66;
    rect(sun + j - R(1, 5), y, R(1, 10), 1, y < 79 ? '#ffe89a' : '#ffb381');
  }
  ridge(
    [
      [0, 43],
      [270, 40],
      [303, 52],
      [336, 61],
      [363, 70],
      [385, 72],
      [400, 77],
      [437, 79],
      [477, 68],
      [535, 52],
      [600, 33],
    ],
    '#252f59',
    null,
    0.7,
    5,
    75,
  );
  ridge(
    [
      [0, 51],
      [257, 47],
      [287, 61],
      [319, 66],
      [333, 73],
      [366, 79],
      [390, 87],
      [438, 88],
      [454, 81],
      [478, 77],
      [516, 62],
      [600, 43],
    ],
    '#182542',
    null,
    1.3,
    7,
    82,
  );
  // Fire lookout with a beacon on the right bank.
  const ink = '#11172f',
    steel = '#282147',
    x = 515;
  for (let i of [-1, 1]) {
    line(x + i * 7, 48, x + i * 11, 73, ink);
    line(x + i * 6, 48, x + i * 10, 73, ink);
    line(x + i * 7, 51, x - i * 9, 62, ink);
    line(x + i * 9, 62, x - i * 10, 72, ink);
  }
  rect(x - 10, 61, 21, 2, ink);
  rect(x - 13, 48, 27, 3, ink);
  rect(x - 9, 38, 19, 10, ink);
  rect(x - 8, 39, 16, 5, '#ff9b52');
  for (let i = 0; i < 4; i++) {
    rect(x - 8 + 4 * i, 39, 3, 3, i < 2 ? '#ffde81' : '#ffba61');
    rect(x - 5 + 4 * i, 38, 1, 7, steel);
  }
  for (let i = 0; i < 6; i++) rect(x - 2 - 2 * i, 32 + i, 5 + 4 * i, 1, ink);
  rect(x - 1, 26, 1, 8, ink);
  rect(x + 5, 10, 1, 27, ink);
  rect(x + 3, 17, 5, 1, ink);
  line(x + 5, 17, x + 11, 40, steel);
  line(x + 5, 17, x - 3, 33, steel);
  rect(x + 4, 10, 3, 3, '#ff766e80');
  rect(x + 5, 10, 1, 2, '#ffccb3');
  rect(x - 14, 45, 29, 1, ink);
  for (let i = -13; i <= 14; i += 3) rect(x + i, 45, 1, 4, ink);
  line(x - 12, 50, x - 22, 64, ink);
  line(x - 8, 51, x - 17, 65, ink);
  for (let i = 0; i < 5; i++) rect(x - 13 - i * 2, 53 + i * 3, 5, 1, ink);
  for (let i = 0; i < 75; i++) rect(x + 14 + i, 43 + i * 0.42 - i * i * 0.0069, 1, 1, ink);
  ridge(
    [
      [0, 46],
      [228, 45],
      [275, 58],
      [314, 77],
      [350, 88],
      [381, 95],
      [412, 111],
      [443, 102],
      [478, 88],
      [495, 70],
      [521, 66],
      [549, 64],
      [600, 42],
    ],
    ink,
    null,
    3,
    0,
    105,
  );
  for (let i = 0; i < 142; i++) {
    let t = R(0, 1) ? R(202, 373) : R(536, 609);
    let y = t < 400 ? 55 + (t - 213) * 0.31 : 84 - (t - 535) * 0.24;
    tree(
      t,
      y,
      R(6, Math.max(7, Math.floor(Math.abs(442 - t) * 0.31))),
      t < 265 || t > 572 ? '#0c1426' : ink,
    );
  }
  for (let t = 448; t <= 493; t += 3) tree(t, 106 - (t - 449) * 0.54, R(7, 19), ink);
  for (let t = 536; t <= 598; t += 3) tree(t, 99, R(12, 56), '#0a1427');
  tree(570, 90, 68, '#0a1427');
  tree(297, 99, 62, '#0c1426');
  tree(316, 100, 42, '#0c1426');
  for (const [a, b] of [
    [376, 27],
    [387, 23],
    [383, 32],
  ]) {
    rect(a, b, 1, 1, ink);
    rect(a - 2, b - 1, 2, 1, ink);
    rect(a + 1, b - 1, 2, 1, ink);
  }
}
export { panorama };
