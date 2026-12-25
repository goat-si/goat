// GOAT Artifacts P1-D: the 1.75px monochrome SVG marks for artifacts (DESIGN.md ICON-SYSTEM-01).
import type { ReactNode } from "react";
const STROKE = { fill: "none", stroke: "currentColor", strokeWidth: 1.75, strokeLinecap: "round", strokeLinejoin: "round" } as const;

export function ArtifactCloseIcon() {
  return <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" focusable="false"><path d="M6 6l12 12M18 6 6 18" {...STROKE} /></svg>;
}

export function ArtifactStarIcon({ filled = false, size = 15 }: { readonly filled?: boolean; readonly size?: number }) {
  return <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" focusable="false"><path d="m12 3 2.8 5.7 6.2.9-4.5 4.4 1.1 6.2L12 17.3l-5.6 2.9 1.1-6.2L3 9.6l6.2-.9Z" {...STROKE} fill={filled ? "currentColor" : "none"} /></svg>;
}

export function ArtifactMoreIcon() {
  return <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" focusable="false"><circle cx="5" cy="12" r="1" {...STROKE} /><circle cx="12" cy="12" r="1" {...STROKE} /><circle cx="19" cy="12" r="1" {...STROKE} /></svg>;
}

export function ArtifactCopyIcon() {
  return <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" focusable="false"><rect x="8" y="8" width="12" height="12" rx="2" {...STROKE} /><path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2" {...STROKE} /></svg>;
}

export function ArtifactDownloadIcon() {
  return <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" focusable="false"><path d="M12 3v12m-4-4 4 4 4-4M4 17v3h16v-3" {...STROKE} /></svg>;
}

/** Share by link: two joined links of a chain. */
export function ArtifactShareIcon() {
  return <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" focusable="false"><path d="M10 13.5a4 4 0 0 0 5.7.3l3.1-3.1a4 4 0 0 0-5.6-5.7L11.8 6.4M14 10.5a4 4 0 0 0-5.7-.3l-3.1 3.1a4 4 0 0 0 5.6 5.7l1.4-1.4" {...STROKE} /></svg>;
}

/** The rail and sidebar mark: a stack of sheets. */
export function ArtifactsIcon(props: { readonly size?: number }) {
  const size = props.size ?? 15;
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" focusable="false" style={{ flexShrink: 0 }}>
      <path d="M8 3h8l4 4v10a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Z" {...STROKE} />
      <path d="M15 3v5h5" {...STROKE} />
      <path d="M3 7v12a2 2 0 0 0 2 2h10" {...STROKE} />
    </svg>
  );
}

/** One mark per artifact kind; unknown kinds draw the code mark. */
export function ArtifactKindIcon(props: { readonly kind: string; readonly size?: number }) {
  const size = props.size ?? 14;
  const svg = (children: ReactNode) => (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" focusable="false" style={{ flexShrink: 0 }}>{children}</svg>
  );
  switch (props.kind) {
    case "html":
      return svg(<><rect x="3" y="4" width="18" height="16" rx="2" {...STROKE} /><path d="M3 9h18" {...STROKE} /><path d="M7 6.5h.01M10 6.5h.01" {...STROKE} /></>);
    case "markdown":
      return svg(<><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8Z" {...STROKE} /><path d="M14 3v5h5M9 13h6M9 17h4" {...STROKE} /></>);
    case "svg":
      return svg(<><rect x="3" y="3" width="18" height="18" rx="2" {...STROKE} /><circle cx="9" cy="9" r="2" {...STROKE} /><path d="m21 15-5-5L5 21" {...STROKE} /></>);
    case "mermaid":
      return svg(<><rect x="3" y="3" width="7" height="6" rx="1.5" {...STROKE} /><rect x="14" y="15" width="7" height="6" rx="1.5" {...STROKE} /><path d="M6.5 9v3.5a2 2 0 0 0 2 2H17.5V15" {...STROKE} /></>);
    case "chart_json":
      return svg(<><path d="M4 20V10M10 20V4M16 20v-7M21 20H3" {...STROKE} /></>);
    default:
      return svg(<><path d="m8 7-5 5 5 5M16 7l5 5-5 5" {...STROKE} /></>);
  }
}

/** A pushpin: the version is held through retention. */
export function ArtifactPinIcon(props: { readonly size?: number }) {
  const size = props.size ?? 13;
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" focusable="false" style={{ flexShrink: 0 }}>
      <path d="M12 17v5M9 3h6l-1 6 4 4v2H6v-2l4-4Z" {...STROKE} />
    </svg>
  );
}
