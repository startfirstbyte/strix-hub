const IMAGE_DATA_URL = /data:(image\/[a-z0-9.+-]+)(?:;[a-z0-9=._-]+)*;base64,([a-z0-9+/]+={0,2})/gi;
/** A shorter data URL inside other text is likely an icon in copied code, which must stay as it is. */
const MIN_EMBEDDED_CHARS = 4096;

function decodeImage(mime: string, base64: string): File | null {
  try {
    const bytes = Uint8Array.from(atob(base64), (char) => char.charCodeAt(0));
    return new File([bytes], "", { type: mime.toLowerCase() });
  } catch {
    return null;
  }
}

/** Some apps, such as Codex, copy a picture as a base64 data URL. Split those pictures from the text around them. */
export function splitPastedImages(text: string): { images: File[]; rest: string } {
  const images: File[] = [];
  const whole = text.trim();
  const rest = text.replace(IMAGE_DATA_URL, (url: string, mime: string, base64: string) => {
    if (url !== whole && url.length < MIN_EMBEDDED_CHARS) return url;
    const image = decodeImage(mime, base64);
    if (!image) return url;
    images.push(image);
    return "";
  });
  return { images, rest: images.length ? rest.trim() : text };
}
