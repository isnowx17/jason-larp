// Makes assets/logo.png from tools/logo-source.png: the white around the logo becomes transparent and the
// picture is cut to the logo. The white inside the letters stays: only the white connected to the picture's
// border is taken away (the black outline closes the letters), and the soft edge of the outline there becomes
// black with the matching alpha, so the outline keeps its smooth edge on any background.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { PNG } from 'pngjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const source = path.join(here, 'logo-source.png');
const target = path.join(here, '..', 'assets', 'logo.png');

const png = PNG.sync.read(fs.readFileSync(source));
const { width, height, data } = png;
const lum = (i) => 0.299 * data[i] + 0.587 * data[i + 1] + 0.114 * data[i + 2];

// The outside: light pixels reachable from the border without crossing the outline.
const PASS = 100;
const outside = new Uint8Array(width * height);
const stack = [];
const push = (x, y) => {
  if (x < 0 || y < 0 || x >= width || y >= height) return;
  const p = y * width + x;
  if (outside[p] || lum(p * 4) < PASS) return;
  outside[p] = 1;
  stack.push(p);
};
for (let x = 0; x < width; x++) { push(x, 0); push(x, height - 1); }
for (let y = 0; y < height; y++) { push(0, y); push(width - 1, y); }
while (stack.length) {
  const p = stack.pop();
  const x = p % width, y = (p - x) / width;
  push(x + 1, y); push(x - 1, y); push(x, y + 1); push(x, y - 1);
}

// Outside pixels: black, as opaque as they are dark (white 235 and up clear, 30 and down solid).
const CLEAR = 235, SOLID = 30;
for (let p = 0; p < width * height; p++) {
  if (!outside[p]) continue;
  const i = p * 4;
  const a = Math.max(0, Math.min(1, (CLEAR - lum(i)) / (CLEAR - SOLID)));
  data[i] = data[i + 1] = data[i + 2] = 0;
  data[i + 3] = Math.round(a * 255);
}

// Cut to the visible pixels, with a margin.
let x0 = width, y0 = height, x1 = -1, y1 = -1;
for (let y = 0; y < height; y++) {
  for (let x = 0; x < width; x++) {
    if (data[(y * width + x) * 4 + 3] > 8) {
      if (x < x0) x0 = x; if (x > x1) x1 = x;
      if (y < y0) y0 = y; if (y > y1) y1 = y;
    }
  }
}
const M = 12;
x0 = Math.max(0, x0 - M); y0 = Math.max(0, y0 - M);
x1 = Math.min(width - 1, x1 + M); y1 = Math.min(height - 1, y1 + M);
const out = new PNG({ width: x1 - x0 + 1, height: y1 - y0 + 1 });
for (let y = y0; y <= y1; y++) {
  const from = (y * width + x0) * 4;
  data.copy(out.data, ((y - y0) * out.width) * 4, from, from + out.width * 4);
}
fs.mkdirSync(path.dirname(target), { recursive: true });
fs.writeFileSync(target, PNG.sync.write(out));
console.log(`assets/logo.png ${out.width}x${out.height}`);
