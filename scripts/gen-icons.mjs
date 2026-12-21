import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";

const dir = path.resolve("apps/cloudnotes/src-tauri/icons");
fs.mkdirSync(dir, { recursive: true });

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) {
    c ^= buf[i];
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return (c ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const t = Buffer.from(type, "ascii");
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([t, data])), 0);
  return Buffer.concat([len, t, data, crc]);
}

function makePng(size) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8;
  ihdr[9] = 6; // 8-bit RGBA
  const raw = Buffer.alloc((size * 4 + 1) * size);
  for (let y = 0; y < size; y++) {
    const row = y * (size * 4 + 1);
    raw[row] = 0;
    for (let x = 0; x < size; x++) {
      const p = row + 1 + x * 4;
      const dx = (x + 0.5) / size - 0.5;
      const dy = (y + 0.5) / size - 0.5;
      const inBox = Math.abs(dx) < 0.42 && Math.abs(dy) < 0.42;
      const inLock = Math.abs(dx) < 0.16 && dy > -0.04 && dy < 0.22;
      const inShackle = Math.abs(Math.hypot(dx, dy + 0.08) - 0.11) < 0.035 && dy < -0.02;
      if (inLock || inShackle) {
        raw[p] = 255; raw[p + 1] = 255; raw[p + 2] = 255; raw[p + 3] = 255;
      } else if (inBox) {
        raw[p] = 37; raw[p + 1] = 99; raw[p + 2] = 235; raw[p + 3] = 255;
      }
    }
  }
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk("IHDR", ihdr),
    chunk("IDAT", zlib.deflateSync(raw)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

const p32 = makePng(32);
const p128 = makePng(128);
const p256 = makePng(256);
fs.writeFileSync(path.join(dir, "32x32.png"), p32);
fs.writeFileSync(path.join(dir, "128x128.png"), p128);
fs.writeFileSync(path.join(dir, "icon.png"), p256);

const icoHeader = Buffer.alloc(6);
icoHeader.writeUInt16LE(0, 0);
icoHeader.writeUInt16LE(1, 2);
icoHeader.writeUInt16LE(1, 4);
const icoEntry = Buffer.alloc(16);
icoEntry[0] = 32;
icoEntry[1] = 32;
icoEntry.writeUInt16LE(1, 4);
icoEntry.writeUInt16LE(32, 6);
icoEntry.writeUInt32LE(p32.length, 8);
icoEntry.writeUInt32LE(22, 12);
fs.writeFileSync(path.join(dir, "icon.ico"), Buffer.concat([icoHeader, icoEntry, p32]));
console.log("Generated Tauri icons in", dir);
