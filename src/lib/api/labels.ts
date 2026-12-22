import { call } from "./client.ts";

export interface Label {
  id: number;
  name: string;
  builtin: boolean;
  writes_code: boolean;
  instructions: string;
}

/** Compare the label name to skip the white space and the usual flowers, matching the `text::same_name` on the Hub side. */
export function sameLabelName(a: string, b: string): boolean {
  const norm = (s: string) => s.replace(/\s+/g, "").toLowerCase();
  return norm(a) === norm(b);
}

export const labelsApi = {
  labels: () => call<Label[]>("GET", "/labels"),
  createLabel: (name: string) => call<Label>("POST", "/labels", { name }),
};
