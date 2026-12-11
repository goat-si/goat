import { useId } from "react";

interface IconProps {
  readonly className?: string | undefined;
}

/**
 * The icon's pixel size from its `size-*` class (`size-3.5` = 14px, `size-[15px]` = 15px), written as width and
 * height so the icon is sized on pages outside the v1 boundary too, where utility classes are not loaded.
 */
function iconPixels(className: string | undefined): number {
  const match = /(?:^|\s)size-(?:\[(\d+(?:\.\d+)?)px\]|(\d+(?:\.\d+)?))(?:\s|$)/.exec(className ?? "");
  if (!match) return 14;
  return match[1] ? Number(match[1]) : Number(match[2]) * 4;
}

function svgProps(className: string | undefined) {
  const px = iconPixels(className);
  return { ...SVG_BASE, className, width: px, height: px };
}

const SVG_BASE = {
  viewBox: "0 0 16 16",
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.75,
  strokeLinecap: "round" as const,
  strokeLinejoin: "round" as const,
  "aria-hidden": true as const,
};

export function MediaImageIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <rect x="2" y="2.5" width="12" height="11" rx="2" />
      <circle cx="5.75" cy="6" r="1" />
      <path d="M2.5 11.5 6 8.25l2.5 2.25 2-1.75 3 2.75" />
    </svg>
  );
}

export function MediaVideoIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <rect x="1.75" y="3.25" width="9" height="9.5" rx="1.75" />
      <path d="M10.75 6.5 14.25 4.5v7l-3.5-2" />
    </svg>
  );
}

export function SavePathIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M8 2.5v7" />
      <path d="M5.25 6.75 8 9.5l2.75-2.75" />
      <path d="M2.75 11.75v1a1 1 0 0 0 1 1h8.5a1 1 0 0 0 1-1v-1" />
    </svg>
  );
}

export function CopyPathIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <rect x="5.5" y="5.5" width="8" height="8" rx="1.5" />
      <path d="M10.5 5.5V3.75a1.25 1.25 0 0 0-1.25-1.25h-5.5A1.25 1.25 0 0 0 2.5 3.75v5.5A1.25 1.25 0 0 0 3.75 10.5H5.5" />
    </svg>
  );
}

export function CheckSmallIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M3.25 8.25 6.5 11.5l6.25-6.75" />
    </svg>
  );
}

export function ExpandViewerIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M9.75 2.5h3.75v3.75M6.25 13.5H2.5V9.75M13.5 2.5 9 7M2.5 13.5 7 9" />
    </svg>
  );
}

export function RerollIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M13 8a5 5 0 1 1-1.35-3.42" />
      <path d="M13 2.75v2.75h-2.75" />
    </svg>
  );
}

export function EditPencilIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M10.75 2.75 13.25 5.25 5.75 12.75 2.5 13.5l.75-3.25 7.5-7.5Z" />
    </svg>
  );
}

export function CloseSmallIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M4 4l8 8M12 4l-8 8" />
    </svg>
  );
}

export function AlertSmallIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M8 2.25 14 13H2L8 2.25Z" />
      <path d="M8 6.5v2.75" />
      <circle cx="8" cy="11.25" r="0.5" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function StarIcon({ className = "size-3.5", filled = false }: IconProps & { readonly filled?: boolean }) {
  return (
    <svg {...svgProps(className)}>
      <path
        d="m8 2.25 1.7 3.45 3.8.55-2.75 2.68.65 3.79L8 10.93l-3.4 1.79.65-3.79L2.5 6.25l3.8-.55Z"
        fill={filled ? "currentColor" : "none"}
      />
    </svg>
  );
}

export function DownloadIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M8 2.5v7.25M5 7l3 3 3-3M3 12.75h10" />
    </svg>
  );
}

export function TrashIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M2.75 4.25h10.5M6.25 4.25V2.75h3.5v1.5M4.25 4.25l.6 8.5c.05.6.5 1 1.1 1h4.1c.6 0 1.05-.4 1.1-1l.6-8.5" />
    </svg>
  );
}

/** "Use as reference": an image entering a frame. */
export function ReferenceIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <rect x="5.25" y="5.25" width="8.5" height="8.5" rx="1.75" />
      <path d="M2.25 9.5V3.75c0-.85.65-1.5 1.5-1.5H9.5M7.5 12l2-2.25 1.5 1.5 1-1" />
    </svg>
  );
}

export function PlayIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M5 3.25v9.5l7.5-4.75Z" fill="currentColor" />
    </svg>
  );
}

export function PlusIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M8 3v10M3 8h10" />
    </svg>
  );
}

export function KeyIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <circle cx="5.5" cy="10.5" r="2.75" />
      <path d="m7.5 8.5 5.75-5.75M11 5l1.75 1.75M9.5 6.5l1.25 1.25" />
    </svg>
  );
}

export function InfoIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <circle cx="8" cy="8" r="6" />
      <path d="M8 7.25v3.5M8 5.1v.01" />
    </svg>
  );
}

export function ChevronLeftIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M10 3.5 5.5 8l4.5 4.5" />
    </svg>
  );
}

export function ChevronRightIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M6 3.5 10.5 8 6 12.5" />
    </svg>
  );
}

export function ChevronDownIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M4 6l4 4 4-4" />
    </svg>
  );
}

export function ArrowUpIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M8 13V3.5M4 7.25 8 3.25l4 4" />
    </svg>
  );
}

/**
 * The Media mark (rail, rail menu, gallery): two stacked photos (Lucide `images`, ISC) on the 24-unit grid with the
 * 2-unit stroke the rail's other destinations use, so at the rail's 15px it is as open and light as they are. The
 * former four-tile masonry on the 16-unit grid closed its 1-3px gaps at that size and read as a blurred pinwheel.
 */
export function GalleryIcon({ className = "size-3.5" }: IconProps) {
  const px = iconPixels(className);
  return (
    <svg {...SVG_BASE} viewBox="0 0 24 24" strokeWidth={2} className={className} width={px} height={px}>
      <path d="m22 11-1.296-1.296a2.4 2.4 0 0 0-3.408 0L11 16" />
      <path d="M4 8a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2" />
      <circle cx="13" cy="7" r="1" fill="currentColor" />
      <rect x="8" y="2" width="14" height="14" rx="2" />
    </svg>
  );
}

/** Official Google Gemini 4-point star brand mark (unique `useId` gradient per render). */
export function GeminiBrandIcon({ size = 14, className }: { readonly size?: number; readonly className?: string | undefined }) {
  const gradId = `gemini-star-${useId().replace(/[^A-Za-z0-9_-]/g, "")}`;
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      className={className}
      aria-hidden="true"
    >
      <defs>
        <linearGradient id={gradId} x1="2" y1="2" x2="22" y2="22" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#1BA1E3" />
          <stop offset="35%" stopColor="#5489D6" />
          <stop offset="70%" stopColor="#9B72CB" />
          <stop offset="100%" stopColor="#D96570" />
        </linearGradient>
      </defs>
      <path
        d="M12 1C12 7.075 16.925 12 23 12C16.925 12 12 16.925 12 23C12 16.925 7.075 12 1 12C7.075 12 12 7.075 12 1Z"
        fill={`url(#${gradId})`}
      />
    </svg>
  );
}

export function SparkleIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M8 2.25c.35 2.9 1.85 4.4 4.75 4.75C9.85 7.35 8.35 8.85 8 11.75 7.65 8.85 6.15 7.35 3.25 7 6.15 6.65 7.65 5.15 8 2.25Z" />
      <path d="M12.5 11v2.5M11.25 12.25h2.5" />
    </svg>
  );
}

export function MaskBrushIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)}>
      <path d="M13 3 7.25 8.75M6.5 9.5c-1.75-.25-3 .75-3 2.5 0 .6-.35 1.25-1.25 1.5 2.5.75 5 0 5-2.25" />
    </svg>
  );
}

/** A rectangle drawn at the given aspect inside a 16px box (the ratio picker's glyph). */
export function RatioGlyph({ ratio, className = "size-3.5" }: { readonly ratio: number; readonly className?: string | undefined }) {
  const max = 11;
  const w = ratio >= 1 ? max : Math.max(4, max * ratio);
  const h = ratio >= 1 ? Math.max(4, max / ratio) : max;
  return (
    <svg {...svgProps(className)} strokeWidth={1.5}>
      <rect x={8 - w / 2} y={8 - h / 2} width={w} height={h} rx="1.5" />
    </svg>
  );
}
