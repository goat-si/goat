// GOAT 2: one entry point that draws the real provider mark for a driver kind.
// Mirrors goat apps/web/src/components/chat/ProviderInstanceIcon.tsx (PROVIDER_ICON_BY_PROVIDER for
// codex/claudeAgent/antigravity, provider client `icon` defs for the rest).
import { useId, type CSSProperties, type ReactNode } from "react";
import { AntigravityIcon, ClaudeAI, OpenAI } from "./Icons.tsx";
import {
  asideIcon,
  devinCloudIcon,
  fxIcon,
  grokIcon,
  mhcIcon,
  museIcon,
  omoIcon,
  opencodeIcon,
  piIcon,
  type ProviderIcon,
} from "./providerIconDefs.ts";

const DEF_BY_DRIVER: Record<string, ProviderIcon> = {
  aside: asideIcon,
  pi: piIcon,
  opencode: opencodeIcon,
  grok: grokIcon,
  muse: museIcon,
  fx: fxIcon,
  omo: omoIcon,
  mhc: mhcIcon,
  devinCloud: devinCloudIcon,
};

function DefIcon(props: {
  def: ProviderIcon;
  size: number;
  dark?: boolean | undefined;
  style?: CSSProperties | undefined;
}) {
  const gid = useId();
  const { def, size, dark, style } = props;
  const autoTheme = dark === undefined;
  const svgStyle: CSSProperties | undefined = autoTheme
    ? ({
        "--goat2-icon-light": def.fill.light,
        "--goat2-icon-dark": def.fill.dark,
        ...style,
      } as CSSProperties)
    : style;
  return (
    <svg
      width={size}
      height={size}
      viewBox={def.viewBox}
      fill={autoTheme ? def.fill.light : undefined}
      data-goat2-provider-icon={autoTheme ? "" : undefined}
      style={svgStyle}
      aria-hidden="true"
    >
      {def.paths.map((path, index) => {
        const gradientId = `${gid}-g${index}`;
        const explicitFill = path.gradient
          ? `url(#${gradientId})`
          : (dark ? path.fill?.dark : path.fill?.light) ?? (dark ? def.fill.dark : def.fill.light);
        const pathFill = autoTheme
          ? path.gradient
            ? `url(#${gradientId})`
            : path.fill?.light
          : explicitFill;
        const pathFillDef = autoTheme && !path.gradient ? path.fill : undefined;
        const pathStyle: CSSProperties | undefined = pathFillDef
          ? ({
              "--goat2-path-light": pathFillDef.light,
              "--goat2-path-dark": pathFillDef.dark,
            } as CSSProperties)
          : undefined;
        return (
          <g key={index}>
            {path.gradient ? (
              <defs>
                <linearGradient
                  id={gradientId}
                  gradientUnits="userSpaceOnUse"
                  x1={path.gradient.x1}
                  y1={path.gradient.y1}
                  x2={path.gradient.x2}
                  y2={path.gradient.y2}
                >
                  {path.gradient.stops.map((stop) => (
                    <stop key={stop.offset} offset={stop.offset} stopColor={stop.color} />
                  ))}
                </linearGradient>
              </defs>
            ) : null}
            <path
              d={path.d}
              fill={pathFill}
              fillRule={path.fillRule}
              data-goat2-provider-path={pathFillDef ? "" : undefined}
              style={pathStyle}
            />
          </g>
        );
      })}
    </svg>
  );
}

const COMPONENT_MARKS: ReadonlySet<string> = new Set(["codex", "claudeAgent", "claude", "claudeCloud", "antigravity"]);
const GLYPH_DRIVER_PREFIXES: ReadonlyArray<readonly [string, string]> = [
  ["claudecloud", "claudeCloud"],
  ["claude-cloud", "claudeCloud"],
  ["claude_cloud", "claudeCloud"],
  ["claudeagent", "claudeAgent"],
  ["claude-agent", "claudeAgent"],
  ["claude_agent", "claudeAgent"],
  ["claude", "claudeAgent"],
  ["codex", "codex"],
  ["antigravity", "antigravity"],
  ["aside", "aside"],
  ["grok", "grok"],
  ["devincloud", "devinCloud"],
  ["devin-cloud", "devinCloud"],
  ["devin_cloud", "devinCloud"],
  ["devin", "devinCloud"],
  ["opencode", "opencode"],
  ["muse", "muse"],
  ["omo", "omo"],
  ["mhc", "mhc"],
  ["pi", "pi"],
  ["fx", "fx"],
];

function normalizeProviderGlyphDriver(driver: string): string {
  if (COMPONENT_MARKS.has(driver) || Object.hasOwn(DEF_BY_DRIVER, driver)) return driver;
  const lowered = driver.trim().toLowerCase();
  for (const [prefix, canonical] of GLYPH_DRIVER_PREFIXES) {
    if (lowered === prefix) return canonical;
    if (lowered.startsWith(prefix)) {
      const rest = lowered.slice(prefix.length);
      const sep = rest.charAt(0);
      if (sep === "-" || sep === "_" || sep === ":" || /^\d+$/.test(rest)) return canonical;
    }
  }
  return driver;
}

/** Whether the driver has its own SVG mark (an unknown driver falls back to its initials). */
const hasMark = (driver: string) => {
  const canonical = normalizeProviderGlyphDriver(driver);
  return COMPONENT_MARKS.has(canonical) || Object.hasOwn(DEF_BY_DRIVER, canonical);
};

interface ProviderGlyphProps {
  driver: string;
  size?: number | undefined;
  dark?: boolean | undefined;
  style?: CSSProperties | undefined;
  /** 1-based position of the account among its provider's accounts. Absent or 1 (the default) draws the plain mark. */
  accountIndex?: number | undefined;
}

/**
 * Cuts a rounded corner out of any provider mark and sets the account number in it. The corner is a real hole (an SVG
 * mask), so the surface behind the mark shows through on every theme and hover state.
 */
function AccountCutout(props: {
  accountIndex: number;
  size: number;
  style?: CSSProperties | undefined;
  children: ReactNode;
}) {
  const maskId = "goat2-account-" + useId().replace(/[^a-zA-Z0-9_-]/g, "");
  const wide = props.accountIndex > 9;
  const hole = wide ? { x: 26, width: 74 } : { x: 48, width: 52 };
  return (
    <svg
      width={props.size}
      height={props.size}
      viewBox="0 0 100 100"
      data-provider-account-index={props.accountIndex}
      style={props.style}
      aria-hidden="true"
    >
      <defs>
        <mask id={maskId} maskUnits="userSpaceOnUse" x="0" y="0" width="100" height="100">
          <rect x="0" y="0" width="100" height="100" fill="white" />
          <rect x={hole.x} y="42" width={hole.width} height="58" rx="14" fill="black" />
        </mask>
      </defs>
      <g mask={"url(#" + maskId + ")"}>{props.children}</g>
      <text
        x={wide ? 63 : 75}
        y="95"
        textAnchor="middle"
        fontSize="58"
        fontWeight="600"
        fill="var(--fg-primary, currentColor)"
        style={{ fontVariantNumeric: "tabular-nums" }}
      >
        {wide ? "9+" : props.accountIndex}
      </text>
    </svg>
  );
}

export function ProviderGlyph({ accountIndex, ...props }: ProviderGlyphProps) {
  if (accountIndex === undefined || accountIndex <= 1) return <BareProviderGlyph {...props} />;
  const { style, ...mark } = props;
  return (
    <AccountCutout accountIndex={accountIndex} size={props.size ?? 12} style={style}>
      {hasMark(props.driver) ? (
        <BareProviderGlyph {...mark} size={100} />
      ) : (
        <text x="50" y="74" textAnchor="middle" fontSize="70" fontWeight="600" fill="currentColor">
          {props.driver.slice(0, 2).toUpperCase()}
        </text>
      )}
    </AccountCutout>
  );
}

function BareProviderGlyph(props: Omit<ProviderGlyphProps, "accountIndex">) {
  const size = props.size ?? 12;
  const driver = normalizeProviderGlyphDriver(props.driver);
  switch (driver) {
    case "codex": {
      if (props.dark === undefined) {
        return (
          <OpenAI
            width={size}
            height={size}
            fill="#000"
            data-goat2-provider-icon=""
            style={
              {
                "--goat2-icon-light": "#000",
                "--goat2-icon-dark": "#fff",
                ...props.style,
              } as CSSProperties
            }
            aria-hidden="true"
          />
        );
      }
      const fill = props.dark ? "#fff" : "#000";
      return (
        <OpenAI
          width={size}
          height={size}
          fill={fill}
          style={{ fill, ...props.style }}
          aria-hidden="true"
        />
      );
    }
    case "claudeAgent":
    case "claude":
    case "claudeCloud":
      return <ClaudeAI width={size} height={size} fill="#d97757" style={props.style} aria-hidden="true" />;
    case "antigravity":
      return <AntigravityIcon width={size} height={size} style={props.style} aria-hidden="true" />;
    default: {
      const def = DEF_BY_DRIVER[driver];
      if (def) return <DefIcon def={def} size={size} dark={props.dark} style={props.style} />;
      // Unknown driver: initials, like goat's providerInstanceInitials fallback.
      return (
        <span
          style={{
            fontSize: size * 0.7,
            fontWeight: 600,
            lineHeight: 1,
            ...(props.dark === undefined ? {} : { color: props.dark ? "#fff" : "#000" }),
            ...props.style,
          }}
        >
          {props.driver.slice(0, 2).toUpperCase()}
        </span>
      );
    }
  }
}
