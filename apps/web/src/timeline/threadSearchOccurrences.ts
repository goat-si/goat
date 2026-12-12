// Counts how often a find query appears in a piece of thread text, for the in-thread find bar. Same matching as GOAT
// 1's countThreadSearchOccurrences in packages/shared/src/threadSearch.ts: case-insensitive, non-overlapping,
// final sigma equal to sigma, curly single quotes equal to the straight one, and a dotted capital I folded to i
// without shifting offsets. Kept local so the seam does not call into the lifted v1 packages.

const foldCharacters = (text: string) => text.replace(/ς/g, "σ").replace(/[‘’]/g, "'");

function foldThreadSearchCase(text: string): string {
  const lowered = foldCharacters(text.toLowerCase());
  if (lowered.length === text.length) return lowered;

  const parts: string[] = [];
  for (const character of text) {
    // A character whose lowercase form is longer (İ becomes i plus a combining dot) would move every later offset,
    // so the dot is dropped, and any other longer form keeps the original character.
    const loweredCharacter = foldCharacters(character.toLowerCase()).replace("i\u0307", "i");
    parts.push(loweredCharacter.length === character.length ? loweredCharacter : character);
  }
  return parts.join("");
}

export function countThreadSearchOccurrences(text: string, query: string): number {
  if (text.length === 0 || query.length === 0) return 0;

  const foldedText = foldThreadSearchCase(text);
  const foldedQuery = foldThreadSearchCase(query);
  let count = 0;
  let cursor = 0;

  while (cursor <= foldedText.length - foldedQuery.length) {
    const offset = foldedText.indexOf(foldedQuery, cursor);
    if (offset === -1) break;
    count += 1;
    cursor = offset + foldedQuery.length;
  }
  return count;
}
