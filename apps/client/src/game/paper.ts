// A procedural paper texture: tone, grain and fibres. No generated art (D17),
// just noise.

import { Texture } from "pixi.js";

export function paperTexture(size = 256): Texture {
  const c = document.createElement("canvas");
  c.width = c.height = size;
  const g = c.getContext("2d")!;
  g.fillStyle = "#f3eee2";
  g.fillRect(0, 0, size, size);
  // Seeded so the paper is the same for everyone.
  let s = 0x2f6b9e1;
  const rnd = () => {
    s ^= s << 13;
    s ^= s >>> 17;
    s ^= s << 5;
    return ((s >>> 0) % 10000) / 10000;
  };
  const img = g.getImageData(0, 0, size, size);
  for (let i = 0; i < img.data.length; i += 4) {
    const n = (rnd() - 0.5) * 14;
    img.data[i] += n;
    img.data[i + 1] += n;
    img.data[i + 2] += n * 0.9;
  }
  g.putImageData(img, 0, 0);
  g.lineCap = "round";
  for (let i = 0; i < 70; i++) {
    const x = rnd() * size;
    const y = rnd() * size;
    const a = rnd() * Math.PI * 2;
    const l = 4 + rnd() * 16;
    g.strokeStyle = rnd() < 0.5 ? "rgba(120,100,70,0.07)" : "rgba(255,255,255,0.25)";
    g.lineWidth = 0.6 + rnd();
    g.beginPath();
    g.moveTo(x, y);
    g.quadraticCurveTo(x + Math.cos(a) * l * 0.5 + rnd() * 3, y + Math.sin(a) * l * 0.5 + rnd() * 3, x + Math.cos(a) * l, y + Math.sin(a) * l);
    g.stroke();
  }
  return Texture.from(c);
}
