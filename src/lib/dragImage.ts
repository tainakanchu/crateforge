/**
 * 曲のドラッグ画像: アプリのアイコン + 曲数のバッジを canvas に描いて PNG にする (docs/drag-out/design.md §6.3)。
 * 曲ごとには描かない。曲数ごと (と倍率ごと) にキャッシュする。
 * macOS は複数の項目に AppKit が件数のバッジを付けるので、バッジ無しにする。
 */
import appIconUrl from "../assets/app-icon.png";

const SIZE_CSS = 64;
const cache = new Map<string, Uint8Array>();
let iconPromise: Promise<HTMLImageElement | null> | null = null;

function loadIcon(): Promise<HTMLImageElement | null> {
  if (!iconPromise) {
    iconPromise = new Promise((resolve) => {
      const img = new Image();
      img.onload = () => resolve(img);
      img.onerror = () => resolve(null);
      img.src = appIconUrl;
    });
  }
  return iconPromise;
}

function toPng(canvas: HTMLCanvasElement): Promise<Uint8Array | null> {
  return new Promise((resolve) => {
    canvas.toBlob((blob) => {
      if (!blob) return resolve(null);
      blob
        .arrayBuffer()
        .then((b) => resolve(new Uint8Array(b)))
        .catch(() => resolve(null));
    }, "image/png");
  });
}

/** `count` 曲のドラッグ画像 (PNG)。描けなければ null (Rust 側の組み込みアイコンを使う)。 */
export async function dragImagePng(count: number, noBadge: boolean): Promise<Uint8Array | null> {
  const dpr = Math.min(3, Math.max(1, window.devicePixelRatio || 1));
  const key = `${noBadge ? 0 : count}@${dpr}`;
  const hit = cache.get(key);
  if (hit) return hit;
  const icon = await loadIcon();
  const px = Math.round(SIZE_CSS * dpr);
  const canvas = document.createElement("canvas");
  canvas.width = px;
  canvas.height = px;
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;
  ctx.scale(dpr, dpr);
  const pad = 8;
  if (icon) {
    ctx.globalAlpha = 0.92;
    ctx.drawImage(icon, pad, pad, SIZE_CSS - pad * 2, SIZE_CSS - pad * 2);
    ctx.globalAlpha = 1;
  } else {
    ctx.fillStyle = "rgba(230,120,40,0.9)";
    ctx.beginPath();
    ctx.roundRect(pad, pad, SIZE_CSS - pad * 2, SIZE_CSS - pad * 2, 10);
    ctx.fill();
  }
  if (!noBadge && count > 0) {
    const label = count > 9999 ? "9999+" : String(count);
    ctx.font = "bold 12px system-ui, -apple-system, 'Segoe UI', sans-serif";
    const w = Math.max(20, ctx.measureText(label).width + 10);
    const h = 20;
    const x = SIZE_CSS - w - 1;
    const y = 1;
    ctx.fillStyle = "#e5484d";
    ctx.beginPath();
    ctx.roundRect(x, y, w, h, h / 2);
    ctx.fill();
    ctx.lineWidth = 1.5;
    ctx.strokeStyle = "#fff";
    ctx.stroke();
    ctx.fillStyle = "#fff";
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText(label, x + w / 2, y + h / 2 + 0.5);
  }
  const png = await toPng(canvas);
  if (png) cache.set(key, png);
  return png;
}
