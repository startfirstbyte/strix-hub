import { invoke } from "@tauri-apps/api/core";

export function call<T>(method: "GET" | "POST" | "DELETE", path: string, body?: unknown): Promise<T> {
  return invoke<T>("api", { method, path, body: body ?? null });
}

export const enc = encodeURIComponent;
