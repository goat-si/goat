import { HostErrorText } from "../i18n/HostErrorText";
// Small building blocks of the provider boards (1PBB-2 and siblings). Every value is copied from the board export
// (design/paper/part2/*.jsx): type sizes, colours, radii, spacing. No values that are not on the boards.
import { useId, useState, type CSSProperties, type ReactNode } from "react";
import { ProviderGlyph } from "@goat2/provider-icons";
import { resolveOfficialAcpRegistryIconUrl } from "@goat2/contracts";
import { DOT_COLOR, type Dot } from "./view.ts";
import "./focus.css";
import { HintTooltip } from "../HintTooltip.tsx";
import { CARD_SURFACE } from "../cardSurface.ts";

export const FONT =
  'var(--font-sans, -apple-system, BlinkMacSystemFont, "Pretendard Variable", "Pretendard", "Apple SD Gothic Neo", "Malgun Gothic", system-ui, sans-serif)';
export const INK = "var(--goat2-ink, #0D0D0D)",
  MUTED = "var(--goat2-muted, var(--fg-secondary))",
  FAINT = "var(--goat2-faint, var(--fg-faint))",
  LINE = "var(--goat2-line, var(--border-subtle))";
const TEXT_LINE_HEIGHT: Record<12 | 13 | 14 | 15 | 18 | 20, string> = {
  12: "17px",
  13: "18px",
  14: "20px",
  15: "21px",
  18: "25px",
  20: "28px",
};
export const text = (size: 11 | 12 | 13 | 14 | 15 | 18 | 20, color = INK, weight?: 500 | 600): CSSProperties => {
  const effectiveSize: 12 | 13 | 14 | 15 | 18 | 20 = size === 11 ? 12 : size;
  return {
    fontFamily: FONT,
    fontSize: effectiveSize,
    color,
    lineHeight: TEXT_LINE_HEIGHT[effectiveSize],
    ...(weight ? { fontWeight: weight } : {}),
  };
};

export function Button({ children, primary, danger, actionId, onClick, disabled, title, label }: {
  children: ReactNode; primary?: boolean; danger?: boolean; actionId?: string; onClick?: () => void; disabled?: boolean; title?: string; label?: string;
}) {
  const isDanger = Boolean(danger && !primary);
  const fg = primary
    ? "var(--goat2-primary-ink, var(--fg-on-primary))"
    : isDanger
      ? "var(--goat2-danger, #D83A3A)"
      : INK;
  return (
    <HintTooltip label={title} describe>
      <button type="button" onClick={onClick} disabled={disabled} aria-label={label}
        data-danger-button={isDanger ? "" : undefined}
        data-provider-action={actionId}
        data-provider-primary={primary ? "" : undefined}
        style={{ all: "unset", boxSizing: "border-box", display: "flex", alignItems: "center", gap: 6, height: 28, paddingInline: 12, borderRadius: "calc(var(--radius-control) - 2px)", cursor: disabled ? "default" : "pointer",
          opacity: disabled ? (isDanger ? 0.65 : 0.5) : 1, flexShrink: 0, color: fg,
          ...(primary
            ? { backgroundColor: INK }
            : { boxShadow: isDanger ? "var(--goat2-danger-border, #F2C9C9) 0px 0px 0px 1px inset" : "var(--goat2-border-strong, var(--border-strong)) 0px 0px 0px 1px inset" }) }}>
        <span style={{ ...text(13, fg, 500), display: "inline-flex", alignItems: "center", gap: 6, lineHeight: "16px", whiteSpace: "nowrap" }}>{children}</span>
      </button>
    </HintTooltip>
  );
}

export function DotMark({ dot }: { dot: Dot }) {
  return <span data-dot={dot} style={{ backgroundColor: DOT_COLOR[dot], borderRadius: 99, flexShrink: 0, height: 7, width: 7, display: "inline-block" }} />;
}

export function Toggle({ on, onChange, disabled, label, title }: { on: boolean; onChange?: (on: boolean) => void; disabled?: boolean; label: string; title?: string }) {
  return (
    <HintTooltip label={title} describe>
      <button type="button" role="switch" aria-checked={on} aria-label={label} disabled={disabled} onClick={() => onChange?.(!on)}
        data-settings-toggle=""
        style={{ all: "unset", boxSizing: "border-box", display: "flex", alignItems: "center", justifyContent: "flex-start", flexShrink: 0, height: 18, width: 30, padding: 2,
          borderRadius: 99, backgroundColor: on ? INK : "var(--goat2-toggle-off, var(--border-strong))", cursor: disabled ? "default" : "pointer", opacity: disabled ? 0.6 : 1 }}>
        <span data-settings-toggle-thumb="" style={{ backgroundColor: "var(--goat2-primary-ink, var(--fg-on-primary))", borderRadius: 99, height: 14, width: 14,
          transform: on ? "translateX(12px)" : "translateX(0px)" }} />
      </button>
    </HintTooltip>
  );
}

function isMonochromeRegistryIconUrl(url: string): boolean {
  if (resolveOfficialAcpRegistryIconUrl(url) !== null) return true;
  if (!url.startsWith("data:image/svg+xml")) return false;
  try {
    return /\bcurrentColor\b/i.test(decodeURIComponent(url));
  } catch {
    return /\bcurrentColor\b/i.test(url);
  }
}

/** Crisp monochrome fallback glyph when a registry or custom agent lacks a brand icon or its CDN asset fails. */
function FallbackAgentGlyph({ size, color }: { readonly size: number; readonly color: string }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke={color}
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      data-provider-fallback-icon=""
      aria-hidden="true"
      style={{ flexShrink: 0 }}
    >
      <rect x="4" y="4" width="16" height="16" rx="3.5" />
      <path d="m9 10 2.5 2L9 14" />
      <path d="M13 14h2.5" />
    </svg>
  );
}

/** Matches v1 AcpRegistryIcon: recolor monochrome external/data SVGs via a local SVG filter (works despite CDN CORS),
 *  and always keeps a crisp monochrome fallback SVG visible while loading or when the remote asset cannot load. */
function RegistryIcon({ url, size, dark }: { url: string; size: number; dark?: boolean | undefined }) {
  const filterId = useId();
  const trimmed = url.trim();
  const isDataUri = trimmed.startsWith("data:image/");
  const [imgState, setImgState] = useState<{
    readonly url: string;
    readonly status: "loaded" | "failed";
  } | null>(null);
  const color = dark === undefined ? INK : dark ? "rgb(255 255 255)" : "rgb(0 0 0)";
  if (!trimmed) {
    return <FallbackAgentGlyph size={size} color={color} />;
  }
  const status: "loading" | "loaded" | "failed" =
    imgState?.url === trimmed ? imgState.status : isDataUri ? "loaded" : "loading";
  if (status === "failed") {
    return <FallbackAgentGlyph size={size} color={color} />;
  }
  const monochrome = isMonochromeRegistryIconUrl(trimmed);
  const imgStyle: CSSProperties = {
    flexShrink: 0,
    height: size,
    objectFit: "contain",
    width: size,
    ...(monochrome ? { filter: `url(#${filterId})` } : {}),
    ...(status !== "loaded"
      ? { inset: 0, opacity: 0, pointerEvents: "none", position: "absolute" }
      : {}),
  };
  return (
    <span
      data-registry-icon={monochrome ? "monochrome" : undefined}
      style={{
        alignItems: "center",
        color,
        display: "inline-flex",
        flexShrink: 0,
        height: size,
        justifyContent: "center",
        position: "relative",
        width: size,
      }}
    >
      {monochrome ? (
        <svg aria-hidden="true" focusable="false" style={{ height: 0, pointerEvents: "none", position: "absolute", width: 0 }}>
          <defs>
            <filter id={filterId} colorInterpolationFilters="sRGB">
              <feFlood floodColor="currentColor" />
              <feComposite in2="SourceAlpha" operator="in" />
            </filter>
          </defs>
        </svg>
      ) : null}
      {status !== "loaded" ? <FallbackAgentGlyph size={size} color={color} /> : null}
      <img
        alt=""
        src={trimmed}
        decoding="async"
        referrerPolicy="no-referrer"
        style={imgStyle}
        onLoad={() => setImgState({ url: trimmed, status: "loaded" })}
        onError={() => setImgState({ url: trimmed, status: "failed" })}
      />
    </span>
  );
}

/** Provider logo: the real mark (@goat2/provider-icons) or a registry icon, on the board's grey tile when sized.
 * accountIndex 2 and up cuts the account's number into the mark's corner; the default account keeps the plain mark. */
export function Logo({ icon, tile, size = 16, dark, accountIndex }: { icon: { driver: string } | { url: string }; tile?: 32 | 36; size?: number; dark?: boolean | undefined; accountIndex?: number | undefined }) {
  const fallbackColor = dark === undefined ? INK : dark ? "rgb(255 255 255)" : "rgb(0 0 0)";
  const mark = "url" in icon
    ? <RegistryIcon url={icon.url} size={size} dark={dark} />
    : icon.driver === "acpRegistry"
      ? <FallbackAgentGlyph size={size} color={fallbackColor} />
      : <ProviderGlyph driver={icon.driver} size={size} dark={dark} accountIndex={accountIndex} />;
  if (!tile) return <span style={{ display: "flex", flexShrink: 0, height: size, width: size, alignItems: "center", justifyContent: "center" }}>{mark}</span>;
  return <span style={{ alignItems: "center", backgroundColor: "var(--surface-code-well, var(--goat2-surface-muted))", borderRadius: "calc(var(--radius-control) - 2px)", display: "flex", flexShrink: 0, height: tile, width: tile, justifyContent: "center" }}>{mark}</span>;
}

/** One group of a card page: a quiet label 8px above its card, 24px below the group before it (DESIGN.md §2.1). */
export function Section({ title, children, label }: { title: string; children: ReactNode; label?: string }) {
  return (
    <section aria-label={label ?? title} style={{ display: "flex", flexDirection: "column", gap: 8, paddingTop: 24 }}>
      <div style={{ ...text(12, MUTED, 500), paddingInline: 4 }}>{title}</div>
      <div style={{ ...CARD_SURFACE, display: "flex", flexDirection: "column", gap: 10, padding: "14px 16px" }}>{children}</div>
    </section>
  );
}

export function Row({ label, children, actions }: { label: string; children: ReactNode; actions?: ReactNode }) {
  return (
    <div data-settings-field="" style={{ alignItems: "center", display: "flex", gap: 12, minHeight: 44 }}>
      <div data-settings-field-label="" style={{ ...text(13, MUTED), flexShrink: 1, minWidth: 0, overflowWrap: "anywhere", width: 120 }}>{label}</div>
      <div data-settings-field-value="" style={{ flex: "1 1 0%", minWidth: 0, overflowWrap: "anywhere", ...text(13) }}>{children}</div>
      {actions ? <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>{actions}</div> : null}
    </div>
  );
}

export function Chevron({ open }: { open?: boolean }) {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0, transform: open ? "rotate(90deg)" : undefined }}>
      <path d="m9 18 6-6-6-6" fill="none" stroke={FAINT} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

export function Plus() {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M12 5v14M5 12h14" fill="none" stroke={MUTED} strokeWidth="2" strokeLinecap="round" />
    </svg>
  );
}

/** A text-like button: "Add another account", "Details", "Use another way to sign in". */
export function LinkButton({ children, onClick, disabled, title, expanded }: { children: ReactNode; onClick?: () => void; disabled?: boolean; title?: string; expanded?: boolean }) {
  return (
    <HintTooltip label={title} describe>
      <button type="button" onClick={onClick} disabled={disabled} {...(expanded === undefined ? {} : { "aria-expanded": expanded })}
        style={{ all: "unset", boxSizing: "border-box", alignItems: "center", display: "flex", gap: 8, cursor: disabled ? "default" : "pointer", opacity: disabled ? 0.6 : 1 }}>
        {children}
      </button>
    </HintTooltip>
  );
}

export function ErrorLine({ error }: { error: string | null }) {
  return error ? <div role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)") }}><HostErrorText message={error} /></div> : null;
}

