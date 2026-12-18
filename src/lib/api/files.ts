import { invoke } from "@tauri-apps/api/core";
import { call, enc } from "./client.ts";

export interface Attachment {
  id: number;
  message_id: number | null;
  from: string | null;
  path: string;
  name: string;
  mime: string;
  bytes: number;
  note: string | null;
  created_at: number;
  /** Absent when the app is using an older Hub that was already running on the port. */
  sha256?: string;
  linked?: boolean;
}

export interface ProjectFile {
  name: string;
  path: string;
  dir: boolean;
  bytes: number | null;
  modified: number | null;
  ignored: boolean;
  sensitive: boolean;
}

export interface ProjectFiles {
  dir: string;
  entries: ProjectFile[];
  recent: ProjectFile[];
  truncated: boolean;
}

export const filesApi = {
  projectFiles: (code: string, dir = "", q = "", ignored = false) =>
    call<ProjectFiles>("GET", `/rooms/${enc(code)}/project-files?${new URLSearchParams({ dir, q, ignored: ignored ? "1" : "0" })}`),
  linkFile: (code: string, path: string, confirmSensitive: boolean) =>
    call<Attachment>("POST", `/rooms/${enc(code)}/files/link`, { path, confirm_sensitive: confirmSensitive }),
  files: (code: string) => call<Attachment[]>("GET", `/rooms/${enc(code)}/files`),
  uploadFile: (code: string, name: string, mime: string, dataBase64: string) =>
    call<Attachment>("POST", `/rooms/${enc(code)}/files`, { name, mime, data_base64: dataBase64 }),
  /** Delete the uploaded but not sent file (leaving the attached chip). */
  deleteFile: (code: string, id: number) => call("DELETE", `/rooms/${enc(code)}/files/${id}`),
  file: (id: number) =>
    invoke<{ mime: string; text: string | null; data_url: string | null; sha256: string }>("api_file", { path: `/files/${id}` }),
  /** Read files on the machine to see in the app (file chip). Read only, not open with an external program. */
  localFile: (path: string) =>
    invoke<{ path: string; mime: string; text: string | null; data_url: string | null; truncated: boolean }>("read_local_file", { path }),
};
