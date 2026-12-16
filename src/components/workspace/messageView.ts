import { marked, type Token } from "marked";

export function messageTokens(body: string) {
  return marked.lexer(body, { gfm: true, breaks: true }).filter((token) => token.type !== "space");
}

export function hasTable(tokens: Token[]) {
  let found = false;
  marked.walkTokens(tokens, (token) => {
    if (token.type === "table") found = true;
  });
  return found;
}
