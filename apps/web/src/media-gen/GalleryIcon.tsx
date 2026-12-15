export interface IconProps {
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

export function svgProps(className: string | undefined) {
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

/**
 * The Media mark (rail, rail menu, gallery): two stacked photos (Lucide `images`, ISC) on the 24-unit grid with the
 * 2-unit stroke the rail's other destinations use, so at the rail's 15px it is as open and light as they are. The
 * former four-tile masonry on the 16-unit grid closed its 1-3px gaps at that size and read as a blurred pinwheel.
 */
export function GalleryIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...svgProps(className)} viewBox="0 0 24 24" strokeWidth={2}>
      <path d="m22 11-1.296-1.296a2.4 2.4 0 0 0-3.408 0L11 16" />
      <path d="M4 8a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2" />
      <circle cx="13" cy="7" r="1" fill="currentColor" />
      <rect x="8" y="2" width="14" height="14" rx="2" />
    </svg>
  );
}
