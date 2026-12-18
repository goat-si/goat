// Monochrome glyphs of composer controls v23 (Wave 5E), drawn in currentColor on the 1.5-1.75px geometric stroke
// family (DESIGN.md INV-09): the speed bolt (outline = Standard, filled = Fast, two filled = Ultrafast), the Persistent
// infinity, the options sliders and the small dropdown caret.
import type { SpeedLevel } from "./effortModel.ts";

export function SpeedGlyph({ level, size = 13 }: { level: SpeedLevel; size?: number }) {
  if (level === "ultrafast") {
    return (
      <svg data-speed-glyph="ultrafast" width={Math.round(size * 1.25)} height={size} viewBox="0 0 20 16" fill="none" aria-hidden="true" style={{ flexShrink: 0 }}>
        <path d="M8.6 1.5 2.4 9h4.1l-.7 5.5 6.2-7.5H7.9l.7-5.5Z" fill="currentColor" />
        <path d="M14.8 2.4 10.7 7.8h3l-.5 4.3 4.4-5.4h-3.1l.3-4.3Z" fill="currentColor" opacity="0.85" />
      </svg>
    );
  }
  return (
    <svg data-speed-glyph={level} width={size} height={size} viewBox="0 0 16 16" fill="none" aria-hidden="true" style={{ flexShrink: 0 }}>
      {level === "fast"
        ? <path d="M9.1 1.6 3.1 9h4.3l-.7 5.4 6.2-7.4H8.6l.5-5.4Z" fill="currentColor" />
        : <path d="M9.1 1.8 3.3 8.9h4.2l-.6 5.3 5.8-7.1H8.5l.6-5.3Z" stroke="currentColor" strokeWidth="1.35" strokeLinejoin="round" />}
    </svg>
  );
}

export function InfinityGlyph({ size = 15 }: { size?: number }) {
  return (
    <svg data-infinity-glyph="" width={size} height={size} viewBox="0 0 24 24" fill="none" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M18.18 8c5.1 0 5.1 8 0 8-5.1 0-7.14-8-12.74-8-4.58 0-4.58 8 0 8 5.6 0 7.64-8 12.74-8Z" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

export function OptionsGlyph({ size = 14 }: { size?: number }) {
  return (
    <svg data-options-glyph="" width={size} height={size} viewBox="0 0 16 16" fill="none" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M2.5 4.5h6.5M12.5 4.5h1M2.5 11.5h1M7 11.5h6.5" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
      <circle cx="10.75" cy="4.5" r="1.75" stroke="currentColor" strokeWidth="1.5" />
      <circle cx="5.25" cy="11.5" r="1.75" stroke="currentColor" strokeWidth="1.5" />
    </svg>
  );
}

export function CaretGlyph() {
  return (
    <svg data-caret-glyph="" width="8" height="8" viewBox="0 0 8 8" fill="none" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M1.5 3 4 5.5 6.5 3" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

export function CheckGlyph() {
  return (
    <svg data-check-glyph="" width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M3.5 8.4 6.5 11.4 12.5 4.8" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

