/** A reply's words and the source it quotes; a message ending in no quote block is all words. */
export function parseGoatBotQuote(text: string): { text: string; quote?: string } {
  const match = /^([\s\S]*?)\n\n((?:> [^\n]*(?:\n|$))+)$/.exec(text);
  if (!match || (match[1] ?? "").trim() === "") return { text };
  return {
    text: match[1] ?? "",
    quote: (match[2] ?? "")
      .replace(/\n$/, "")
      .split("\n")
      .map((line) => line.slice(2))
      .join("\n"),
  };
}
