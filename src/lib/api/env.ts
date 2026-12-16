import { call, enc } from "./client.ts";

export interface Pr {
  repo: string;
  number: number;
  linked_by: string;
  title: string;
  url: string;
  state: string;
  checks: string;
  failing: string;
  review: string;
  conflict: boolean;
  additions: number;
  deletions: number;
  comments: number;
  checked_at: number | null;
}

export interface EnvMember {
  id: number;
  label: string;
  role: string | null;
  status: string;
  folder: string | null;
  branch: string | null;
  app: string;
}

export interface Env {
  room: string;
  project: string | null;
  folder: string | null;
  /** Project ID (to see the rights rule); missing if Hub has not paid. */
  project_id?: number | null;
  pending_permissions: number;
  git: {
    branch: string | null;
    upstream: string | null;
    ahead: number;
    behind: number;
    dirty: number;
    repo: string | null;
    checked_at: number;
  } | null;
  members: EnvMember[];
  agents: number;
  agents_connected: number;
  context: { used: number; budget: number };
  prs: Pr[];
  canvas_version: number;
  warning?: string | null;
}

export const envApi = {
  env: (code: string) => call<Env>("GET", `/rooms/${enc(code)}/env`),
  refreshEnv: (code: string) => call<Env>("POST", `/rooms/${enc(code)}/env/refresh`),
  linkPr: (code: string, pr: string) => call<{ linked: string }>("POST", `/rooms/${enc(code)}/prs`, { pr }),
};
