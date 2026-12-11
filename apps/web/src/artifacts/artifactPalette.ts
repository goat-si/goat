export type ArtifactPaletteAction = "rename" | "star" | "copy" | "download" | "delete";
export interface ArtifactPaletteTarget { readonly perform: (action: ArtifactPaletteAction) => void; }

let target: ArtifactPaletteTarget | null = null;
const listeners = new Set<() => void>();
export function setArtifactPaletteTarget(next: ArtifactPaletteTarget | null): void {
  target = next;
  for (const listener of listeners) listener();
}
export function getArtifactPaletteTarget(): ArtifactPaletteTarget | null { return target; }
export function clearArtifactPaletteTarget(expected: ArtifactPaletteTarget): void {
  if (target === expected) setArtifactPaletteTarget(null);
}
export function subscribeArtifactPaletteTarget(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
