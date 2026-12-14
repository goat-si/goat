// Dubeolsik puts the Latin control chords on the same physical keys. Do not
// reinterpret other layouts, AltGr, shortcut modifiers or an IME candidate.
export function hangulControl(
  event: Pick<KeyboardEvent, "key" | "code" | "ctrlKey" | "altKey" | "metaKey" | "isComposing">,
): string | null {
  if (
    !event.ctrlKey ||
    event.altKey ||
    event.metaKey ||
    event.isComposing ||
    !/^[ㄱ-ㅣᄀ-ᇿ가-힣]$/u.test(event.key) ||
    !/^Key[A-Z]$/.test(event.code)
  )
    return null;
  return String.fromCharCode(event.code.charCodeAt(3) - 64);
}
