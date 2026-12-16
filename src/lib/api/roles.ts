import { call } from "./client.ts";

export interface Label {
  id: number;
  name: string;
  builtin: boolean;
  writes_code: boolean;
  instructions: string;
}

export interface LibraryRole {
  id: string;
  name: string;
  summary: string;
  instructions: string;
  added: boolean;
}

export interface Role {
  id: number;
  name: string;
  icon: string;
  color: string | null;
  template: string | null;
  instructions: string;
  edited: boolean;
}

/** The role of Master is identified by template, not name. */
export const isMasterRole = (r: Role) => r.template === "master";

export const ROLE_COLOR: Record<string, string> = {
  Master: "var(--accent)",
  Architect: "var(--arch)",
  Coder: "var(--coder)",
  Reviewer: "var(--rev)",
  Designer: "var(--rev)",
  Tester: "var(--test)",
  Debugger: "var(--test)",
  Security: "var(--rev)",
  DevOps: "var(--arch)",
  Writer: "var(--coder)",
  Researcher: "var(--arch)",
};

export function roleColor(role: string | null | undefined): string {
  return (role && ROLE_COLOR[role]) || "var(--ink-2)";
}

/** Compare the label name to skip the white space and the usual flowers, matching the `text::same_name` on the Hub side. */
export function sameLabelName(a: string, b: string): boolean {
  const norm = (s: string) => s.replace(/\s+/g, "").toLowerCase();
  return norm(a) === norm(b);
}

export const rolesApi = {
  labels: () => call<Label[]>("GET", "/labels"),
  createLabel: (name: string) => call<Label>("POST", "/labels", { name }),
  /** Master is at the top of the list. */
  roles: () => call<Role[]>("GET", "/roles").then((rs) => rs.sort((a, b) => Number(isMasterRole(b)) - Number(isMasterRole(a)))),
  createRole: (name: string, instructions: string) => call<{ id: number }>("POST", "/roles", { name, instructions }),
  roleLibrary: () => call<LibraryRole[]>("GET", "/roles/library"),
  addLibraryRole: (id: string) => call<{ id: number }>("POST", "/roles/library", { id }),
  updateRole: (id: number, instructions: string) => call("POST", `/roles/${id}`, { instructions }),
};
