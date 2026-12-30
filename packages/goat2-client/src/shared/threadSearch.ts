// Parity-Pair: crates/goat2-client-core/src/domains/conversation_find/find_text.rs
// A typed straight apostrophe finds a curly one: iOS keyboards type "’".
const foldCharacters = (text: string) => text.replace(/ς/g, "σ").replace(/[‘’]/g, "'");

function foldThreadSearchCase(text: string): string {
  const lowered = foldCharacters(text.toLowerCase());
  if (lowered.length === text.length) return lowered;

  const parts: string[] = [];
  for (const character of text) {
    // Lowercasing İ adds a combining dot. Drop that expansion to preserve source offsets.
    const loweredCharacter = foldCharacters(character.toLowerCase()).replace("i\u0307", "i");
    parts.push(loweredCharacter.length === character.length ? loweredCharacter : character);
  }
  return parts.join("");
}

function scanThreadSearchOccurrences(text: string, query: string, offsets?: number[]): number {
  if (text.length === 0 || query.length === 0) return 0;

  const foldedText = foldThreadSearchCase(text);
  const foldedQuery = foldThreadSearchCase(query);
  let count = 0;
  let cursor = 0;

  while (cursor <= foldedText.length - foldedQuery.length) {
    const offset = foldedText.indexOf(foldedQuery, cursor);
    if (offset === -1) break;
    offsets?.push(offset);
    count += 1;
    cursor = offset + foldedQuery.length;
  }
  return count;
}

// Normalizes to NFC before counting so in-thread Cmd+F counts match host FTS5/find.rs on macOS APFS NFD text
// without shifting raw UTF-16 source offsets returned by findThreadSearchOccurrences.
export function countThreadSearchOccurrences(text: string, query: string): number {
  if (text.length === 0 || query.length === 0) return 0;
  return scanThreadSearchOccurrences(text.normalize("NFC"), query.normalize("NFC"));
}

export function findThreadSearchOccurrences(text: string, query: string): number[] {
  const offsets: number[] = [];
  scanThreadSearchOccurrences(text, query, offsets);
  return offsets;
}
