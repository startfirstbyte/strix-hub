import {
  hub,
  SKILL_DOCUMENT_EXTENSIONS,
  SKILL_DOCUMENT_MAX_BYTES,
  SKILL_DOCUMENT_NAME_MAX_CHARS,
  SKILL_REVISION_DOCUMENTS_MAX,
  SKILL_REVISION_DOCUMENTS_MAX_BYTES,
  SKILL_REVISION_SCRIPTS_MAX,
  SKILL_SCRIPT_EXTENSIONS,
  SKILL_SCRIPT_INTERPRETERS,
  SKILL_SCRIPT_MAX_BYTES,
  SKILL_SCRIPT_NAME_MAX_CHARS,
  type SkillDocumentMeta,
  type SkillScriptMeta,
} from "../../../lib/api";
import { countTrimmedChars, countUtf8Bytes } from "./format";

/** What every saved file (reference document or script) carries that the editor reads. */
export interface FileMeta {
  id: number;
  name: string;
  size_bytes: number;
}

export type DraftFile<M extends FileMeta = FileMeta> =
  | { status: "saved"; key: string; meta: M }
  | { status: "removed"; key: string; meta: M }
  | { status: "replaced"; key: string; meta: M; name: string; content: string; sizeBytes: number }
  | { status: "new"; key: string; name: string; content: string; sizeBytes: number };

export type DraftDocument = DraftFile<SkillDocumentMeta>;
export type DraftScript = DraftFile<SkillScriptMeta>;

/** The rules and wording that tell reference documents and scripts apart. */
export interface FileKind {
  noun: "document" | "script";
  extensions: readonly string[];
  maxBytes: number;
  maxCount: number;
  /** Cap on the total size of one revision's files; null when only the per-file cap applies. */
  maxTotalBytes: number | null;
  nameMaxChars: number;
  /** Shown when the revision already has `maxCount` files. */
  countLimitMessage: string;
  /** Short label in each row: the extension for a document, the interpreter for a script. */
  typeLabel: (name: string) => string;
  /** Reads one saved file's content from the Hub. */
  load: (skillId: number, revision: number, fileId: number) => Promise<{ content: string }>;
}

const FORBIDDEN_NAME_CHARS = /[<>:"/\\|?*]/;
const WINDOWS_DEVICE_NAME = /^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])$/i;
const strictUtf8Decoder = new TextDecoder("utf-8", { fatal: true });

export function extensionOf(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot).toLowerCase() : "";
}

function scriptInterpreterOf(name: string): string | null {
  const ext = extensionOf(name);
  const known = SKILL_SCRIPT_EXTENSIONS.find((candidate) => candidate === ext);
  return known ? SKILL_SCRIPT_INTERPRETERS[known] : null;
}

export const DOCUMENT_KIND: FileKind = {
  noun: "document",
  extensions: SKILL_DOCUMENT_EXTENSIONS,
  maxBytes: SKILL_DOCUMENT_MAX_BYTES,
  maxCount: SKILL_REVISION_DOCUMENTS_MAX,
  maxTotalBytes: SKILL_REVISION_DOCUMENTS_MAX_BYTES,
  nameMaxChars: SKILL_DOCUMENT_NAME_MAX_CHARS,
  countLimitMessage: `This revision has ${SKILL_REVISION_DOCUMENTS_MAX} documents. Remove one to add another.`,
  typeLabel: (name) => extensionOf(name) || "text",
  load: (skillId, revision, fileId) => hub.skillDocument(skillId, revision, fileId),
};

export const SCRIPT_KIND: FileKind = {
  noun: "script",
  extensions: SKILL_SCRIPT_EXTENSIONS,
  maxBytes: SKILL_SCRIPT_MAX_BYTES,
  maxCount: SKILL_REVISION_SCRIPTS_MAX,
  maxTotalBytes: null,
  nameMaxChars: SKILL_SCRIPT_NAME_MAX_CHARS,
  countLimitMessage: `A revision can have ${SKILL_REVISION_SCRIPTS_MAX} scripts. Remove one to add another.`,
  typeLabel: (name) => scriptInterpreterOf(name) ?? "script",
  load: (skillId, revision, fileId) => hub.skillScript(skillId, revision, fileId),
};

export function initDraftFiles<M extends FileMeta>(files: readonly M[] | undefined): DraftFile<M>[] {
  return (files ?? []).map((meta) => ({
    status: "saved",
    key: `saved-${meta.id}`,
    meta,
  }));
}

export function fileName(file: DraftFile): string {
  return file.status === "saved" || file.status === "removed" ? file.meta.name : file.name;
}

export function fileSizeBytes(file: DraftFile): number {
  return file.status === "saved" || file.status === "removed" ? file.meta.size_bytes : file.sizeBytes;
}

export function activeDraftFiles<M extends FileMeta>(items: readonly DraftFile<M>[]): DraftFile<M>[] {
  return items.filter((item) => item.status !== "removed");
}

export function totalDraftBytes(items: readonly DraftFile[]): number {
  return activeDraftFiles(items).reduce((sum, item) => sum + fileSizeBytes(item), 0);
}

export function hasFileChanges(items: readonly DraftFile[]): boolean {
  return items.some((item) => item.status !== "saved");
}

export function formatFileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kb = Math.ceil(bytes / 1024);
  return `${kb} KB`;
}

export function foldFileName(name: string): string {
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

/** ".md, .txt, .csv, or .json" */
function listExtensions(extensions: readonly string[]): string {
  if (extensions.length < 2) return extensions.join("");
  return `${extensions.slice(0, -1).join(", ")}, or ${extensions[extensions.length - 1]}`;
}

function tooLargeMessage(kind: FileKind, name: string, sizeBytes: number): string {
  return `${name} is ${formatFileSize(sizeBytes)}. Each ${kind.noun} must be ${formatFileSize(kind.maxBytes)} or smaller.`;
}

function overTotalMessage(kind: FileKind, name: string, sizeBytes: number): string {
  return `Adding ${name} (${formatFileSize(sizeBytes)}) exceeds the ${formatFileSize(kind.maxTotalBytes ?? 0)} limit for this revision.`;
}

function exceedsTotal(kind: FileKind, remaining: readonly DraftFile[], addedBytes: number): boolean {
  if (kind.maxTotalBytes === null) return false;
  const remainingBytes = remaining.reduce((sum, item) => sum + fileSizeBytes(item), 0);
  return remainingBytes + addedBytes > kind.maxTotalBytes;
}

export function decodeUtf8File(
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

function validateFileName(kind: FileKind, rawName: string): string | null {
  const name = rawName.trim().normalize("NFC");
  const chars = countTrimmedChars(name);
  if (chars === 0 || chars > kind.nameMaxChars) {
    const label = kind.noun === "script" ? "Script" : "Document";
    return `${label} names must be 1 to ${kind.nameMaxChars} characters.`;
  }
  if (!isPortableName(name)) {
    return `${name} is not a valid file name. Rename it and try again.`;
  }
  if (!kind.extensions.includes(extensionOf(name))) {
    return `${name} is not supported. Add ${listExtensions(kind.extensions)} files.`;
  }
  return null;
}

export function validateCandidateFile(
  kind: FileKind,
  rawName: string,
  content: string,
  current: readonly DraftFile[],
  replacingKey?: string,
): string | null {
  const nameError = validateFileName(kind, rawName);
  if (nameError) return nameError;
  const name = rawName.trim().normalize("NFC");
  if (content.includes("\0")) {
    return `${name} is not a text file.`;
  }
  const sizeBytes = countUtf8Bytes(content);
  if (sizeBytes > kind.maxBytes) {
    return tooLargeMessage(kind, name, sizeBytes);
  }
  const remaining = activeDraftFiles(current).filter((item) => item.key !== replacingKey);
  if (!replacingKey && remaining.length >= kind.maxCount) {
    return kind.countLimitMessage;
  }
  const folded = foldFileName(name);
  if (remaining.some((item) => foldFileName(fileName(item)) === folded)) {
    return `${name} is already attached. Rename or replace the existing ${kind.noun}.`;
  }
  if (exceedsTotal(kind, remaining, sizeBytes)) {
    return overTotalMessage(kind, name, sizeBytes);
  }
  return null;
}

export function validateRestoreFile(
  kind: FileKind,
  meta: FileMeta,
  current: readonly DraftFile[],
): string | null {
  const active = activeDraftFiles(current);
  if (active.length >= kind.maxCount) {
    return kind.countLimitMessage;
  }
  const folded = foldFileName(meta.name);
  if (active.some((item) => foldFileName(fileName(item)) === folded)) {
    return `${meta.name} is already attached. Rename or replace the existing ${kind.noun}.`;
  }
  if (exceedsTotal(kind, active, meta.size_bytes)) {
    return overTotalMessage(kind, meta.name, meta.size_bytes);
  }
  return null;
}

export async function readSelectedFile(
  kind: FileKind,
  file: File,
): Promise<{ ok: true; name: string; content: string; sizeBytes: number } | { ok: false; error: string }> {
  const nameError = validateFileName(kind, file.name);
  if (nameError) return { ok: false, error: nameError };
  const name = file.name.trim().normalize("NFC");
  // Allow up to 3 extra bytes before decoding so a file at the limit with a leading UTF-8 BOM is decoded and rechecked below.
  if (file.size > kind.maxBytes + 3) {
    return { ok: false, error: tooLargeMessage(kind, name, file.size) };
  }
  let buffer: ArrayBuffer;
  try {
    buffer = await file.arrayBuffer();
  } catch (error) {
    // The file can be moved, locked, or still downloading after it was picked.
    return { ok: false, error: `Could not read ${name}: ${String(error)}` };
  }
  const decoded = decodeUtf8File(name, new Uint8Array(buffer));
  if (!decoded.ok) return decoded;
  if (decoded.sizeBytes > kind.maxBytes) {
    return { ok: false, error: tooLargeMessage(kind, name, decoded.sizeBytes) };
  }
  return {
    ok: true,
    name,
    content: decoded.content,
    sizeBytes: decoded.sizeBytes,
  };
}
