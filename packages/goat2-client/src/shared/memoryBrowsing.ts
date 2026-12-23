// The memory browser's wording and limits, free of the memory contract. Building scopes, forget and move requests
// and submitting moves stay in packages/client-runtime/src/memoryBrowsing.ts.

export function memoryPreview(text: string) {
  const parts: string[] = [];
  let length = 0;
  for (const character of text) {
    if (length++ === 120) break;
    parts.push(character);
  }
  return parts.join("");
}

export function memoryHiddenSelectionLabel(memoryId: string) {
  return `Memory ${memoryId.slice(-8)} · Text hidden`;
}
