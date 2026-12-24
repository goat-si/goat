// Glyphs of the bot home's split header (24px grid, currentColor, the chrome stroke). Kept beside the header in the entry
// chunk; the multiplexer's own set lives in mux/muxIcons.tsx.
import type { ReactNode } from "react";

function Glyph({ size = 14, children }: { readonly size?: number; readonly children: ReactNode }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">{children}</svg>;
}

export const CloseIcon = () => <Glyph size={12}><path d="M4 4l8 8M12 4l-8 8" /></Glyph>;
export const BackIcon = () => <Glyph><path d="M9.5 3.5 5 8l4.5 4.5" /></Glyph>;
export const SwitchIcon = () => <Glyph><path d="M3 5.5h9.5M10 3l2.5 2.5L10 8M13 10.5H3.5M6 8l-2.5 2.5L6 13" /></Glyph>;
export const WidthIcon = () => <Glyph><path d="M2.5 3v10M13.5 3v10M5 8h6M6.5 6 4.75 8l1.75 2M9.5 6l1.75 2L9.5 10" /></Glyph>;
export const OpenFullIcon = () => <Glyph><path d="M9.5 2.5h4v4M6.5 13.5h-4v-4M13.5 2.5 9 7M2.5 13.5 7 9" /></Glyph>;
export const CheckIcon = () => <Glyph><path d="M3.5 8.5 6.5 11.5l6-7" /></Glyph>;
