/** The name an `@` mention of a member uses: the Hub matches it against the label without spaces. */
export function mentionName(label: string): string {
  return label.replace(/\s+/g, "");
}
