interface IconProps {
  readonly className?: string | undefined;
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
    <svg {...SVG_BASE} className={className}>
      <rect x="2" y="2.5" width="12" height="11" rx="2" />
      <circle cx="5.75" cy="6" r="1" />
      <path d="M2.5 11.5 6 8.25l2.5 2.25 2-1.75 3 2.75" />
    </svg>
  );
}

export function MediaVideoIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...SVG_BASE} className={className}>
      <rect x="1.75" y="3.25" width="9" height="9.5" rx="1.75" />
      <path d="M10.75 6.5 14.25 4.5v7l-3.5-2" />
    </svg>
  );
}

export function MediaStudioIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...SVG_BASE} className={className}>
      <rect x="2" y="2.5" width="12" height="11" rx="2" />
      <path d="M5.5 6.25h5M5.5 9.75h3" />
      <circle cx="10.75" cy="9.75" r="0.75" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function SavePathIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...SVG_BASE} className={className}>
      <path d="M8 2.5v7" />
      <path d="M5.25 6.75 8 9.5l2.75-2.75" />
      <path d="M2.75 11.75v1a1 1 0 0 0 1 1h8.5a1 1 0 0 0 1-1v-1" />
    </svg>
  );
}

export function CopyPathIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...SVG_BASE} className={className}>
      <rect x="5.5" y="5.5" width="8" height="8" rx="1.5" />
      <path d="M10.5 5.5V3.75a1.25 1.25 0 0 0-1.25-1.25h-5.5A1.25 1.25 0 0 0 2.5 3.75v5.5A1.25 1.25 0 0 0 3.75 10.5H5.5" />
    </svg>
  );
}

export function CheckSmallIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...SVG_BASE} className={className}>
      <path d="M3.25 8.25 6.5 11.5l6.25-6.75" />
    </svg>
  );
}

export function ExpandViewerIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...SVG_BASE} className={className}>
      <path d="M9.75 2.5h3.75v3.75M6.25 13.5H2.5V9.75M13.5 2.5 9 7M2.5 13.5 7 9" />
    </svg>
  );
}

export function RerollIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...SVG_BASE} className={className}>
      <path d="M13 8a5 5 0 1 1-1.35-3.42" />
      <path d="M13 2.75v2.75h-2.75" />
    </svg>
  );
}

export function EditPencilIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...SVG_BASE} className={className}>
      <path d="M10.75 2.75 13.25 5.25 5.75 12.75 2.5 13.5l.75-3.25 7.5-7.5Z" />
    </svg>
  );
}

export function CloseSmallIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...SVG_BASE} className={className}>
      <path d="M4 4l8 8M12 4l-8 8" />
    </svg>
  );
}

export function AlertSmallIcon({ className = "size-3.5" }: IconProps) {
  return (
    <svg {...SVG_BASE} className={className}>
      <path d="M8 2.25 14 13H2L8 2.25Z" />
      <path d="M8 6.5v2.75" />
      <circle cx="8" cy="11.25" r="0.5" fill="currentColor" stroke="none" />
    </svg>
  );
}
