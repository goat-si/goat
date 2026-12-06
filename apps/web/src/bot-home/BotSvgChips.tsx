// Shared monochrome SVG chip system for the Web Bot Chat surface:
// - 14-16px crisp stroke SVGs (viewBox="0 0 24 24", strokeWidth=1.75, round caps/joins, currentColor, aria-hidden)
// - Neutral ink/hairline controls (FE-COLOR-RESTRAINT-01), full 1px perimeter (FE-SIDE-ACCENT-01),
//   zero gradients (FE-GRADIENT-02), and zero tinted icon-tile boxes (FE-ICON-TILE-01).
import type { ButtonHTMLAttributes, ReactNode } from "react";

interface GlyphProps {
  readonly size?: number;
}

function glyphProps(name: string, size: number) {
  return {
    width: size,
    height: size,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.75,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true as const,
    focusable: false,
    "data-bot-icon": name,
  };
}

// ---------------------------------------------------------------------------
// Chat & card action glyphs (14-16px)
// ---------------------------------------------------------------------------

export function CopyGlyph({ size = 14 }: GlyphProps) {
  return (
    <svg {...glyphProps("copy", size)}>
      <rect x="9" y="9" width="11" height="11" rx="2" />
      <path d="M5 15V6a2 2 0 0 1 2-2h8" />
    </svg>
  );
}

export function CheckGlyph({ size = 14 }: GlyphProps) {
  return (
    <svg {...glyphProps("check", size)}>
      <path d="M5 12.5l4.5 4.5L19 7.5" />
    </svg>
  );
}

export function ReplyGlyph({ size = 14 }: GlyphProps) {
  return (
    <svg {...glyphProps("reply", size)}>
      <path d="M10 8L5 12.5 10 17" />
      <path d="M5 12.5h9a5 5 0 0 1 5 5V19" />
    </svg>
  );
}

export function CloseGlyph({ size = 14 }: GlyphProps) {
  return (
    <svg {...glyphProps("close", size)}>
      <path d="M6 6l12 12M18 6L6 18" />
    </svg>
  );
}

export function ArrowDownGlyph({ size = 14 }: GlyphProps) {
  return (
    <svg {...glyphProps("arrow-down", size)}>
      <path d="M12 5v14M6 13l6 6 6-6" />
    </svg>
  );
}

/** Disclosure chevron (Show more / Show less); CSS turns it up while its toggle is expanded. */
export function ChevronDownGlyph({ size = 12 }: GlyphProps) {
  return (
    <svg {...glyphProps("chevron-down", size)}>
      <path d="M6 9l6 6 6-6" />
    </svg>
  );
}

export function TableGlyph({ size = 14 }: GlyphProps) {
  return (
    <svg {...glyphProps("table", size)}>
      <rect x="3.5" y="4.5" width="17" height="15" rx="2" />
      <path d="M3.5 9.5h17M9.5 9.5v10M15 9.5v10" />
    </svg>
  );
}

export function DocumentGlyph({ size = 16 }: GlyphProps) {
  return (
    <svg {...glyphProps("document", size)}>
      <path d="M14 3.5H7a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8.5z" />
      <path d="M14 3.5v5h5M9 13h6M9 16.5h4.5" />
    </svg>
  );
}

export function OpenViewerGlyph({ size = 14 }: GlyphProps) {
  return (
    <svg {...glyphProps("open-viewer", size)}>
      <path d="M14.5 4.5h5v5" />
      <path d="M19.5 4.5L13 11" />
      <path d="M19 13.5V18a1.5 1.5 0 0 1-1.5 1.5H6A1.5 1.5 0 0 1 4.5 18V6.5A1.5 1.5 0 0 1 6 5h4.5" />
    </svg>
  );
}

export function SectionsGlyph({ size = 14 }: GlyphProps) {
  return (
    <svg {...glyphProps("sections", size)}>
      <path d="M9.5 5.5l-1.5 13M16 5.5l-1.5 13M5.5 9.5h13M4.5 14.5h13" />
    </svg>
  );
}

export function WordsGlyph({ size = 14 }: GlyphProps) {
  return (
    <svg {...glyphProps("words", size)}>
      <path d="M5 7h14M5 12h14M5 17h8" />
    </svg>
  );
}

export function FormattedDocGlyph({ size = 14 }: GlyphProps) {
  return (
    <svg {...glyphProps("formatted-doc", size)}>
      <path d="M5 6.5h14M8.5 6.5v11M15.5 11.5h3.5M14 17.5h5" />
    </svg>
  );
}

// ---------------------------------------------------------------------------
// Empty-state starter prompt glyphs (16px)
// ---------------------------------------------------------------------------

export function ResearchGlyph({ size = 16 }: GlyphProps) {
  return (
    <svg {...glyphProps("research", size)}>
      <circle cx="10.5" cy="10.5" r="6" />
      <path d="M15.2 15.2L20 20" />
      <path d="M8.5 10.5h4" />
    </svg>
  );
}

export function PlanGlyph({ size = 16 }: GlyphProps) {
  return (
    <svg {...glyphProps("plan", size)}>
      <path d="M9.5 6.5h10M9.5 12h10M9.5 17.5h10" />
      <path d="M4.5 6.5l1.2 1.2 2-2.2" />
      <circle cx="5.5" cy="12" r="1.2" />
      <circle cx="5.5" cy="17.5" r="1.2" />
    </svg>
  );
}

export function RoutineGlyph({ size = 16 }: GlyphProps) {
  return (
    <svg {...glyphProps("routine", size)}>
      <circle cx="12" cy="12" r="8" />
      <path d="M12 7.5V12l3 2" />
    </svg>
  );
}

export function CodeTaskGlyph({ size = 16 }: GlyphProps) {
  return (
    <svg {...glyphProps("code-task", size)}>
      <rect x="3.5" y="4.5" width="17" height="15" rx="2.5" />
      <path d="M8 10l2.5 2.25L8 14.5M12.5 14.5h3.5" />
    </svg>
  );
}

// ---------------------------------------------------------------------------
// Confirmed execution & model-dock state glyphs (14-16px)
// ---------------------------------------------------------------------------

export function ModelChipGlyph({ size = 14 }: GlyphProps) {
  return (
    <svg {...glyphProps("model", size)}>
      <rect x="6.5" y="6.5" width="11" height="11" rx="2" />
      <path d="M9.5 3.5v3M14.5 3.5v3M9.5 17.5v3M14.5 17.5v3M3.5 9.5h3M3.5 14.5h3M17.5 9.5h3M17.5 14.5h3" />
    </svg>
  );
}

export function MachineChipGlyph({ size = 14 }: GlyphProps) {
  return (
    <svg {...glyphProps("machine", size)}>
      <rect x="3.5" y="5" width="17" height="11" rx="2" />
      <path d="M8.5 19.5h7M12 16v3.5" />
    </svg>
  );
}

export function FallbackChipGlyph({ size = 14 }: GlyphProps) {
  return (
    <svg {...glyphProps("fallback", size)}>
      <path d="M16 4.5l3.5 3.5L16 11.5" />
      <path d="M4.5 8h15" />
      <path d="M8 12.5L4.5 16 8 19.5" />
      <path d="M19.5 16h-15" />
    </svg>
  );
}

export function StatusCheckingGlyph({ size = 16 }: GlyphProps) {
  return (
    <svg {...glyphProps("status-checking", size)}>
      <path d="M20 12a8 8 0 1 1-2.34-5.66" />
      <path d="M20 4.5v4h-4" />
    </svg>
  );
}

export function StatusAlertGlyph({ size = 16 }: GlyphProps) {
  return (
    <svg {...glyphProps("status-alert", size)}>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M12 8.25v4.5M12 16h.01" />
    </svg>
  );
}

// ---------------------------------------------------------------------------
// Shared chip primitives
// ---------------------------------------------------------------------------

export type BotActionChipVariant = "ghost" | "outline" | "pill" | "icon";

export interface BotActionChipProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "type"> {
  readonly variant?: BotActionChipVariant;
  readonly icon?: ReactNode;
  readonly children?: ReactNode;
}

/** Tactile monochrome action chip for chat rows, table headers, document cards, and viewer actions. */
export function BotActionChip({ variant = "ghost", icon, children, className, ...rest }: BotActionChipProps) {
  const classes = className ? `bot-polish-button bot-svg-chip ${className}` : "bot-polish-button bot-svg-chip";
  return (
    <button type="button" className={classes} data-variant={variant} {...rest}>
      {icon ? <span className="bot-chip-icon">{icon}</span> : null}
      {children}
    </button>
  );
}

export interface BotMetaChipProps {
  readonly kind: string;
  readonly icon?: ReactNode;
  readonly children: ReactNode;
}

/** Read-only hairline monochrome micro-chip for confirmed execution metadata and document stats. */
export function BotMetaChip({ kind, icon, children }: BotMetaChipProps) {
  return (
    <span className="bot-meta-chip" data-bot-meta-chip={kind}>
      {icon ? <span className="bot-chip-icon">{icon}</span> : null}
      <span>{children}</span>
    </span>
  );
}
