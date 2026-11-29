// Seam (P3-W tab frame): replaces v1 apps/web/src/components/preview/previewBridge.ts @916b5ccc1b2. v1 reads
// window.desktopBridge.preview (Electron preload); GOAT 2's desktop shell exposes no preview bridge until P3-B, so the
// bridge is null, as v1's own non-desktop path is. The tab frame only calls setAudioMuted, guarded by `previewBridge?.`.
// P3-B replaces this seam with the v1 file. docs/PROVENANCE.md bridge table.
export interface Goat2PreviewBridge {
  setAudioMuted(tabId: string, muted: boolean): Promise<void>;
}

export const previewBridge: Goat2PreviewBridge | null = null;
