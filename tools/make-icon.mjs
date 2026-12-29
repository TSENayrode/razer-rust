// Génère l'icône de Razer-Rust : assets/icon.png (256 px) et assets/icon.ico (16 à 256 px).
// Tout est dessiné par calcul (formes à distance signée, anticrénelage analytique) : aucune dépendance.
//   node tools/make-icon.mjs
import zlib from "node:zlib";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = path.join(root, "assets");

const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const mix = (a, b, t) => a + (b - a) * t;
const hex = (h) => [((h >> 16) & 255) / 255, ((h >> 8) & 255) / 255, (h & 255) / 255];

// ---- Palette (celle de l'interface) ----
const ACCENT = hex(0x44d62c);
const ACCENT_LIGHT = hex(0x9dff7c);
const ACCENT_DARK = hex(0x1f9e14);

// Distance signée à un rectangle arrondi (négative à l'intérieur).
function sdRoundRect(px, py, cx, cy, hx, hy, r) {
  const qx = Math.abs(px - cx) - (hx - r);
  const qy = Math.abs(py - cy) - (hy - r);
  return Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) + Math.min(Math.max(qx, qy), 0) - r;
}

// Éclair (polygone) : distance signée + test d'intérieur (lancer de rayon).
const BOLT = [
  [0.18, -0.5], [-0.26, 0.04], [-0.02, 0.04], [-0.16, 0.5], [0.28, -0.08], [0.04, -0.08],
].map(([x, y]) => [0.5 + x * 0.42, 0.492 + y * 0.42]);

function sdPolygon(px, py, pts) {
  let d = Infinity;
  let inside = false;
  for (let i = 0, j = pts.length - 1; i < pts.length; j = i++) {
    const [xi, yi] = pts[i];
    const [xj, yj] = pts[j];
    const ex = xi - xj;
    const ey = yi - yj;
    const wx = px - xj;
    const wy = py - yj;
    const t = clamp((wx * ex + wy * ey) / (ex * ex + ey * ey), 0, 1);
    d = Math.min(d, Math.hypot(wx - ex * t, wy - ey * t));
    if ((yi > py) !== (yj > py) && px < ((xj - xi) * (py - yi)) / (yj - yi) + xi) inside = !inside;
  }
  return inside ? -d : d;
}

// Rend l'icône à la taille demandée (RGBA droit, 8 bits par canal).
function render(size) {
  const data = Buffer.alloc(size * size * 4);
  const px = 1 / size;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const u = (x + 0.5) / size;
      const v = (y + 0.5) / size;

      // 1) Fond : carré arrondi sombre, dégradé vertical.
      const dTile = sdRoundRect(u, v, 0.5, 0.5, 0.5, 0.5, 0.225);
      const alpha = clamp(0.5 - dTile / px, 0, 1);
      if (alpha <= 0) continue;
      const bgTop = hex(0x1c2530);
      const bgBottom = hex(0x090c10);
      const tg = clamp(v, 0, 1);
      let R = mix(bgTop[0], bgBottom[0], tg);
      let G = mix(bgTop[1], bgBottom[1], tg);
      let B = mix(bgTop[2], bgBottom[2], tg);

      // Halo vert qui monte du bas derrière la touche.
      const gd = Math.hypot((u - 0.5) / 0.62, (v - 0.92) / 0.5);
      const glowBg = Math.pow(clamp(1 - gd, 0, 1), 2) * 0.5;
      R += ACCENT[0] * glowBg;
      G += ACCENT[1] * glowBg;
      B += ACCENT[2] * glowBg;

      // 2) Tranche de la touche (effet de relief, sous la face supérieure).
      const dSlab = sdRoundRect(u, v, 0.5, 0.556, 0.306, 0.296, 0.135);
      const covSlab = clamp(0.5 - dSlab / px, 0, 1);
      if (covSlab > 0) {
        const sc = hex(0x070a0e);
        R = mix(R, sc[0], covSlab);
        G = mix(G, sc[1], covSlab);
        B = mix(B, sc[2], covSlab);
        // Le bas de la tranche capte la lumière verte.
        const rim = clamp(1 - Math.abs(dSlab - 0.004) / 0.016, 0, 1) * clamp((v - 0.62) / 0.22, 0, 1);
        R += ACCENT[0] * rim * 0.55;
        G += ACCENT[1] * rim * 0.55;
        B += ACCENT[2] * rim * 0.55;
      }

      // 3) Face supérieure de la touche : dégradé bleu-gris, liseré clair en haut.
      const dTop = sdRoundRect(u, v, 0.5, 0.497, 0.30, 0.292, 0.125);
      const covTop = clamp(0.5 - dTop / px, 0, 1);
      if (covTop > 0) {
        const kt = clamp((v - 0.205) / 0.585, 0, 1);
        const top = hex(0x36455a);
        const bot = hex(0x141b24);
        let kr = mix(top[0], bot[0], kt);
        let kg = mix(top[1], bot[1], kt);
        let kb = mix(top[2], bot[2], kt);
        // Liseré : plus marqué en haut (lumière venant du haut).
        const edge = clamp(1 - Math.abs(dTop + 0.014) / 0.012, 0, 1);
        const hi = edge * (0.25 + 0.75 * (1 - kt)) * 0.55;
        kr += 0.62 * hi;
        kg += 0.72 * hi;
        kb += 0.82 * hi;
        R = mix(R, kr, covTop);
        G = mix(G, kg, covTop);
        B = mix(B, kb, covTop);
      }

      // 4) Éclair : lueur verte diffuse, puis forme pleine en dégradé.
      const dB = sdPolygon(u, v, BOLT);
      const near = Math.max(dB, 0);
      const covBolt = clamp(0.5 - dB / px, 0, 1);
      // La lueur est ajoutée autour de l'éclair, pas par-dessus : la forme reste nette.
      const halo = (Math.exp(-Math.pow(near / 0.075, 2)) * 0.55 + Math.exp(-Math.pow(near / 0.2, 2)) * 0.2) * (1 - covBolt);
      R += ACCENT[0] * halo;
      G += ACCENT[1] * halo;
      B += ACCENT[2] * halo;
      if (covBolt > 0) {
        const tb = clamp((v - 0.282) / 0.42, 0, 1);
        let br, bg, bb;
        if (tb < 0.5) {
          const t = tb * 2;
          br = mix(ACCENT_LIGHT[0], ACCENT[0], t);
          bg = mix(ACCENT_LIGHT[1], ACCENT[1], t);
          bb = mix(ACCENT_LIGHT[2], ACCENT[2], t);
        } else {
          const t = (tb - 0.5) * 2;
          br = mix(ACCENT[0], ACCENT_DARK[0], t);
          bg = mix(ACCENT[1], ACCENT_DARK[1], t);
          bb = mix(ACCENT[2], ACCENT_DARK[2], t);
        }
        R = mix(R, br, covBolt);
        G = mix(G, bg, covBolt);
        B = mix(B, bb, covBolt);
      }

      const o = (y * size + x) * 4;
      data[o] = Math.round(clamp(R, 0, 1) * 255);
      data[o + 1] = Math.round(clamp(G, 0, 1) * 255);
      data[o + 2] = Math.round(clamp(B, 0, 1) * 255);
      data[o + 3] = Math.round(alpha * 255);
    }
  }
  return data;
}

// ---- Encodage PNG ----
const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c >>> 0;
  }
  return t;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 255] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function chunk(type, body) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(body.length, 0);
  const td = Buffer.concat([Buffer.from(type, "ascii"), body]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(td), 0);
  return Buffer.concat([len, td, crc]);
}

function encodePng(size, rgba) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // 8 bits par canal
  ihdr[9] = 6; // RGBA
  const stride = size * 4;
  const raw = Buffer.alloc((stride + 1) * size);
  for (let y = 0; y < size; y++) {
    raw[y * (stride + 1)] = 0; // filtre : aucun
    rgba.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride);
  }
  const idat = zlib.deflateSync(raw, { level: 9 });
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", ihdr),
    chunk("IDAT", idat),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

// ---- Fichiers ----
fs.mkdirSync(outDir, { recursive: true });
const sizes = [256, 128, 64, 48, 32, 16];
const pngs = sizes.map((s) => ({ size: s, png: encodePng(s, render(s)) }));
fs.writeFileSync(path.join(outDir, "icon.png"), pngs[0].png);

// ICO : en-tête + répertoire + images PNG (format accepté par Windows Vista et plus, y compris windres).
const count = pngs.length;
const header = Buffer.alloc(6);
header.writeUInt16LE(0, 0);
header.writeUInt16LE(1, 2);
header.writeUInt16LE(count, 4);
const dir = Buffer.alloc(16 * count);
let offset = 6 + 16 * count;
pngs.forEach((p, i) => {
  const o = i * 16;
  dir[o] = p.size >= 256 ? 0 : p.size;
  dir[o + 1] = p.size >= 256 ? 0 : p.size;
  dir[o + 2] = 0;
  dir[o + 3] = 0;
  dir.writeUInt16LE(1, o + 4);
  dir.writeUInt16LE(32, o + 6);
  dir.writeUInt32LE(p.png.length, o + 8);
  dir.writeUInt32LE(offset, o + 12);
  offset += p.png.length;
});
fs.writeFileSync(path.join(outDir, "icon.ico"), Buffer.concat([header, dir, ...pngs.map((p) => p.png)]));

for (const p of pngs) console.log(`icon ${p.size} px : ${p.png.length} octets`);
console.log("assets/icon.png et assets/icon.ico écrits.");