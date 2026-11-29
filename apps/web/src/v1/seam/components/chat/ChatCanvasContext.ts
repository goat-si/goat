// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/ChatCanvasContext.ts @916b5cc. GOAT 2's thread view has no canvas with a preview mini player; v1 reads null as no canvas.
// Listed in docs/PROVENANCE.md (v1 bridge table).
// The shape v1's canvas context carries (ChatCanvasContext.ts:5-15); GOAT 2 always reports none.
export interface Goat2ChatCanvas {
  readonly container: { width: number; height: number };
  readonly narrowestWidth?: number | undefined;
  readonly lane: { padding: number; minChatWidth: number };
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  readonly layout: any;
  readonly previewKey: string | null;
  readonly reportPreview: (preview: unknown) => void;
  readonly clearPreview: (key: string) => void;
  readonly registerTimeline: (element: HTMLElement | null) => void;
  readonly reportDetailsCard: (card: unknown) => void;
  readonly detailsCardTopInset: number;
}

export const useChatCanvas = (): Goat2ChatCanvas | null => null;
