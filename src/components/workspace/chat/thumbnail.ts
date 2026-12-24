/** The box a chat thumbnail covers, at twice its CSS size for high-density screens. */
const BOX_WIDTH = 640;
const BOX_HEIGHT = 480;

/** The size to shrink a picture to so that it still covers the box, or null to leave it as it is. */
export function thumbnailSize(width: number, height: number): { width: number; height: number } | null {
  const scale = Math.max(BOX_WIDTH / width, BOX_HEIGHT / height);
  if (!(scale < 1)) return null;
  return { width: Math.round(width * scale), height: Math.round(height * scale) };
}

/**
 * A small copy of a picture's data URL: a decoded photo costs tens of MB for as long as it is on screen.
 * Returns `url` itself when the picture is small, cannot be drawn, or must stay as it is (a GIF would
 * stop moving, and an SVG is already small).
 */
export async function thumbnailUrl(url: string, mime: string): Promise<string> {
  if (mime === "image/gif" || mime === "image/svg+xml") return url;
  try {
    // An image element, not `fetch`: the app's CSP lets images read `data:` URLs, but not requests.
    const image = new Image();
    image.src = url;
    await image.decode();
    const size = thumbnailSize(image.naturalWidth, image.naturalHeight);
    if (!size) return url;
    const canvas = document.createElement("canvas");
    canvas.width = size.width;
    canvas.height = size.height;
    // A canvas kept in main memory: a GPU one also uploads the full-size picture and holds on to it.
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) return url;
    context.drawImage(image, 0, 0, size.width, size.height);
    // WebP keeps transparency. A WebView that cannot write it returns PNG.
    return canvas.toDataURL("image/webp", 0.85);
  } catch {
    return url;
  }
}
