let editorOpen = false;
let replayOpen = false;
export function openWelcomeReplay(): void { replayOpen = true; for (const listener of [...editorListeners]) listener(); }
export const readReplay = () => replayOpen;
export function closeReplay() { replayOpen = false; for (const listener of [...editorListeners]) listener(); }
const editorListeners = new Set<() => void>();
export function setEditorOpen(next: boolean) {
  if (editorOpen === next) return;
  editorOpen = next;
  for (const listener of [...editorListeners]) listener();
}

/** Opens the owner and machine name editor (account menu pencil, Settings › Account). */
export function openIdentityEditor(): void {
  setEditorOpen(true);
}

export function subscribeEditor(listener: () => void) {
  editorListeners.add(listener);
  return () => { editorListeners.delete(listener); };
}
export const readEditor = () => editorOpen;

