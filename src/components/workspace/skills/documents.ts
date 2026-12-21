import {
  SKILL_DOCUMENT_EXTENSIONS,
  SKILL_DOCUMENT_MAX_BYTES,
  SKILL_DOCUMENT_NAME_MAX_CHARS,
  SKILL_REVISION_DOCUMENTS_MAX,
  SKILL_REVISION_DOCUMENTS_MAX_BYTES,
  type SkillDocumentMeta,
} from "../../../lib/api";
import { countTrimmedChars, countUtf8Bytes } from "./format";

export type DraftDocument =
  | { status: "saved"; key: string; meta: SkillDocumentMeta }
  | { status: "removed"; key: string; meta: SkillDocumentMeta }
  | { status: "replaced"; key: string; meta: SkillDocumentMeta; name: string; content: string; sizeBytes: number }
  | { status: "new"; key: string; name: string; content: string; sizeBytes: number };

const FORBIDDEN_NAME_CHARS = /[<>:"/\\|?*]/;
const WINDOWS_DEVICE_NAME = /^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])$/i;
const strictUtf8Decoder = new TextDecoder("utf-8", { fatal: true });

export function initDraftDocuments(documents: readonly SkillDocumentMeta[] | undefined): DraftDocument[] {
  return (documents ?? []).map((meta) => ({
    status: "saved",
    key: `saved-${meta.id}`,
    meta,
  }));
}

export function documentName(doc: DraftDocument): string {
  return doc.status === "saved" || doc.status === "removed" ? doc.meta.name : doc.name;
}

export function documentSizeBytes(doc: DraftDocument): number {
  return doc.status === "saved" || doc.status === "removed" ? doc.meta.size_bytes : doc.sizeBytes;
}

export function activeDraftDocuments(items: readonly DraftDocument[]): DraftDocument[] {
  return items.filter((item) => item.status !== "removed");
}

export function totalDraftBytes(items: readonly DraftDocument[]): number {
  return activeDraftDocuments(items).reduce((sum, item) => sum + documentSizeBytes(item), 0);
}

export function hasDocumentChanges(items: readonly DraftDocument[]): boolean {
  return items.some((item) => item.status !== "saved");
}

export function extensionOf(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot).toLowerCase() : "";
}

export function formatDocSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kb = Math.ceil(bytes / 1024);
  return `${kb} KB`;
}

export function foldDocumentName(name: string): string {
  return name.trim().normalize("NFC").toLowerCase();
}

function hasControlChar(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) return true;
  }
  return false;
}

function isPortableName(name: string): boolean {
  const device = name.split(".")[0]?.trimEnd() ?? name;
  return (
    !hasControlChar(name) &&
    !FORBIDDEN_NAME_CHARS.test(name) &&
    !name.includes("..") &&
    !name.endsWith(".") &&
    !name.endsWith(" ") &&
    !WINDOWS_DEVICE_NAME.test(device)
  );
}

export function decodeUtf8Document(
  name: string,
  bytes: Uint8Array,
): { ok: true; content: string; sizeBytes: number } | { ok: false; error: string } {
  const normalizedName = name.trim().normalize("NFC");
  let content: string;
  try {
    content = strictUtf8Decoder.decode(bytes);
  } catch {
    return {
      ok: false,
      error: `${normalizedName} is not valid UTF-8 text. Save it as UTF-8 and try again.`,
    };
  }
  if (content.includes("\0")) {
    return { ok: false, error: `${normalizedName} is not a text file.` };
  }
  return { ok: true, content, sizeBytes: countUtf8Bytes(content) };
}

function validateDocumentName(rawName: string): string | null {
  const name = rawName.trim().normalize("NFC");
  const chars = countTrimmedChars(name);
  if (chars === 0 || chars > SKILL_DOCUMENT_NAME_MAX_CHARS) {
    return `Document names must be 1 to ${SKILL_DOCUMENT_NAME_MAX_CHARS} characters.`;
  }
  if (!isPortableName(name)) {
    return `${name} is not a valid file name. Rename it and try again.`;
  }
  const ext = extensionOf(name);
  if (!(SKILL_DOCUMENT_EXTENSIONS as readonly string[]).includes(ext)) {
    return `${name} is not supported. Add .md, .txt, .csv, or .json files.`;
  }
  return null;
}

export function validateCandidateDocument(
  rawName: string,
  content: string,
  current: readonly DraftDocument[],
  replacingKey?: string,
): string | null {
  const nameError = validateDocumentName(rawName);
  if (nameError) return nameError;
  const name = rawName.trim().normalize("NFC");
  if (content.includes("\0")) {
    return `${name} is not a text file.`;
  }
  const sizeBytes = countUtf8Bytes(content);
  if (sizeBytes > SKILL_DOCUMENT_MAX_BYTES) {
    return `${name} is ${formatDocSize(sizeBytes)}. Each document must be ${formatDocSize(SKILL_DOCUMENT_MAX_BYTES)} or smaller.`;
  }
  const remaining = activeDraftDocuments(current).filter((item) => item.key !== replacingKey);
  if (!replacingKey && remaining.length >= SKILL_REVISION_DOCUMENTS_MAX) {
    return `This revision has ${SKILL_REVISION_DOCUMENTS_MAX} documents. Remove one to add another.`;
  }
  const folded = foldDocumentName(name);
  if (remaining.some((item) => foldDocumentName(documentName(item)) === folded)) {
    return `${name} is already attached. Rename or replace the existing document.`;
  }
  const remainingBytes = remaining.reduce((sum, item) => sum + documentSizeBytes(item), 0);
  if (remainingBytes + sizeBytes > SKILL_REVISION_DOCUMENTS_MAX_BYTES) {
    return `Adding ${name} (${formatDocSize(sizeBytes)}) exceeds the ${formatDocSize(SKILL_REVISION_DOCUMENTS_MAX_BYTES)} limit for this revision.`;
  }
  return null;
}

export function validateRestoreDocument(
  meta: SkillDocumentMeta,
  current: readonly DraftDocument[],
): string | null {
  const active = activeDraftDocuments(current);
  if (active.length >= SKILL_REVISION_DOCUMENTS_MAX) {
    return `This revision has ${SKILL_REVISION_DOCUMENTS_MAX} documents. Remove one to add another.`;
  }
  const folded = foldDocumentName(meta.name);
  if (active.some((item) => foldDocumentName(documentName(item)) === folded)) {
    return `${meta.name} is already attached. Rename or replace the existing document.`;
  }
  const totalBytes = active.reduce((sum, item) => sum + documentSizeBytes(item), 0);
  if (totalBytes + meta.size_bytes > SKILL_REVISION_DOCUMENTS_MAX_BYTES) {
    return `Adding ${meta.name} (${formatDocSize(meta.size_bytes)}) exceeds the ${formatDocSize(SKILL_REVISION_DOCUMENTS_MAX_BYTES)} limit for this revision.`;
  }
  return null;
}

export async function readSelectedFile(
  file: File,
): Promise<{ ok: true; name: string; content: string; sizeBytes: number } | { ok: false; error: string }> {
  const nameError = validateDocumentName(file.name);
  if (nameError) return { ok: false, error: nameError };
  const name = file.name.trim().normalize("NFC");
  // Allow up to 3 extra bytes before decoding so a 64 KB file with a leading UTF-8 BOM is decoded and rechecked below.
  if (file.size > SKILL_DOCUMENT_MAX_BYTES + 3) {
    return {
      ok: false,
      error: `${name} is ${formatDocSize(file.size)}. Each document must be ${formatDocSize(SKILL_DOCUMENT_MAX_BYTES)} or smaller.`,
    };
  }
  let buffer: ArrayBuffer;
  try {
    buffer = await file.arrayBuffer();
  } catch (error) {
    // The file can be moved, locked, or still downloading after it was picked.
    return { ok: false, error: `Could not read ${name}: ${String(error)}` };
  }
  const decoded = decodeUtf8Document(name, new Uint8Array(buffer));
  if (!decoded.ok) return decoded;
  if (decoded.sizeBytes > SKILL_DOCUMENT_MAX_BYTES) {
    return {
      ok: false,
      error: `${name} is ${formatDocSize(decoded.sizeBytes)}. Each document must be ${formatDocSize(SKILL_DOCUMENT_MAX_BYTES)} or smaller.`,
    };
  }
  return {
    ok: true,
    name,
    content: decoded.content,
    sizeBytes: decoded.sizeBytes,
  };
}
