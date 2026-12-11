import { useState, type ReactNode } from "react";
import type { KnownProjectIcon, Project, ProjectIcon, ProjectIconColor } from "@goat2/contracts-rs";
import { useWebT } from "../../i18n/index.ts";
import { INK, MUTED, text } from "../../providers/ui.tsx";
import {
  CURATED_LUCIDE_ICONS,
  deriveProjectMonogram,
  normalizeProjectIcon,
  PROJECT_ICON_COLORS,
  projectIconColorSpec,
  validateProjectIcon,
} from "./projectHelpers.ts";
import {
  disabledStyle,
  INPUT_STYLE,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SEGMENT_TRACK,
  segmentButtonStyle,
  SettingRow,
  SUBTLE_BOX_STYLE,
} from "./styles.tsx";

function isKnownIcon(icon: ProjectIcon | null | undefined): icon is KnownProjectIcon {
  if (!icon || typeof icon !== "object") return false;
  if (icon.kind === "monogram") return typeof icon.text === "string" && typeof icon.color === "string";
  if (icon.kind === "emoji") return typeof icon.emoji === "string";
  if (icon.kind === "lucide") return typeof icon.name === "string" && typeof icon.color === "string";
  return false;
}

/** One of the curated project symbols (CURATED_LUCIDE_ICONS); the sidebar's ProjectFavicon draws a chosen one too. */
export function LucideSymbolGlyph({ name, color, size = 16 }: { readonly name: string; readonly color: string; readonly size?: number }) {
  const common = {
    width: size,
    height: size,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: color,
    strokeWidth: 1.9,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true,
  };
  switch (name) {
    case "code":
      return <svg {...common}><polyline points="16 18 22 12 16 6" /><polyline points="8 6 2 12 8 18" /></svg>;
    case "terminal":
      return <svg {...common}><polyline points="4 17 10 11 4 5" /><line x1="12" y1="19" x2="20" y2="19" /></svg>;
    case "rocket":
      return <svg {...common}><path d="M4.5 16.5c-1.5 1.26-2 5-2 5s3.74-.5 5-2c.71-.84.7-2.13-.09-2.91a2.18 2.18 0 0 0-2.91-.09Z" /><path d="m12 15-3-3a22 22 0 0 1 2-3.95A12.88 12.88 0 0 1 22 2c0 2.72-.78 7.5-6 11a22.35 22.35 0 0 1-4 2Z" /></svg>;
    case "globe":
      return <svg {...common}><circle cx="12" cy="12" r="9" /><path d="M3 12h18" /><path d="M12 3a14 14 0 0 1 0 18 14 14 0 0 1 0-18Z" /></svg>;
    case "database":
      return <svg {...common}><ellipse cx="12" cy="5" rx="8" ry="3" /><path d="M4 5v14c0 1.66 3.58 3 8 3s8-1.34 8-3V5" /><path d="M4 12c0 1.66 3.58 3 8 3s8-1.34 8-3" /></svg>;
    case "cpu":
      return <svg {...common}><rect x="6" y="6" width="12" height="12" rx="2" /><path d="M9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4" /></svg>;
    case "box":
      return <svg {...common}><path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z" /><path d="m3.3 7 8.7 5 8.7-5M12 22V12" /></svg>;
    case "layers":
      return <svg {...common}><polygon points="12 2 2 7 12 12 22 7 12 2" /><polyline points="2 12 12 17 22 12" /><polyline points="2 17 12 22 22 17" /></svg>;
    case "wrench":
      return <svg {...common}><path d="M14.7 6.3a4 4 0 0 0-5.4 5.4l-5.6 5.6a1.5 1.5 0 0 0 2.1 2.1l5.6-5.6a4 4 0 0 0 5.4-5.4l-2.2 2.2-2.1-2.1 2.2-2.2Z" /></svg>;
    case "book":
      return <svg {...common}><path d="M4 19.5A2.5 2.5 0 0 1 6.5 17H20" /><path d="M6.5 2H20v20H6.5A2.5 2.5 0 0 1 4 19.5v-15A2.5 2.5 0 0 1 6.5 2Z" /></svg>;
    case "sparkles":
      return <svg {...common}><path d="m12 3 1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9L12 3Z" /></svg>;
    case "folder":
    default:
      return <svg {...common}><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z" /></svg>;
  }
}

export function ProjectIconBadge({
  icon,
  size = 32,
}: {
  /** The project's name; the badge no longer draws letters from it (owner 2026-12-11), callers keep passing it. */
  readonly title: string;
  readonly icon?: ProjectIcon | null | undefined;
  readonly size?: number;
}) {
  let content: ReactNode;
  let bg = "var(--goat2-surface-muted, #F3F3F3)";
  let fg = INK;

  if (isKnownIcon(icon)) {
    if (icon.kind === "emoji") {
      content = icon.emoji.trim()
        ? <span style={{ fontSize: Math.round(size * 0.56), lineHeight: 1 }}>{icon.emoji}</span>
        : <LucideSymbolGlyph name="folder" color={MUTED} size={Math.round(size * 0.54)} />;
    } else if (icon.kind === "monogram") {
      const palette = projectIconColorSpec(icon.color);
      bg = palette.tint;
      fg = palette.fg;
      content = (
        <span style={{ ...text(size >= 32 ? 13 : 11, fg, 600), letterSpacing: "0.01em" }}>
          {icon.text}
        </span>
      );
    } else {
      const palette = projectIconColorSpec(icon.color);
      bg = palette.tint;
      fg = palette.fg;
      content = <LucideSymbolGlyph name={icon.name} color={fg} size={Math.round(size * 0.54)} />;
    }
  } else {
    // No icon chosen: the neutral folder, never a monogram of the title (owner 2026-12-11).
    content = <LucideSymbolGlyph name="folder" color={MUTED} size={Math.round(size * 0.54)} />;
  }

  return (
    <span
      data-project-icon-badge=""
      aria-hidden="true"
      style={{
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        width: size,
        height: size,
        borderRadius: Math.round(size * 0.25),
        backgroundColor: bg,
        border: "1px solid var(--goat2-border, #ECECEC)",
        flexShrink: 0,
      }}
    >
      {content}
    </span>
  );
}

type IconKind = KnownProjectIcon["kind"];

function initialDraftIcon(project: Project): {
  readonly kind: IconKind;
  readonly monogram: string;
  readonly emoji: string;
  readonly lucideName: string;
  readonly color: ProjectIconColor;
} {
  const existing = isKnownIcon(project.projectIcon) ? project.projectIcon : null;
  return {
    kind: existing?.kind ?? "monogram",
    monogram: existing?.kind === "monogram" ? existing.text : deriveProjectMonogram(project.title),
    emoji: existing?.kind === "emoji" ? existing.emoji : "",
    lucideName: existing?.kind === "lucide" ? existing.name : "folder",
    color: existing && "color" in existing ? existing.color : "blue",
  };
}

export function ProjectIconEditorRow({
  project,
  busy,
  onSave,
}: {
  readonly project: Project;
  readonly busy: boolean;
  readonly onSave: (icon: KnownProjectIcon | null) => Promise<boolean>;
}) {
  const webT = useWebT();
  const [editing, setEditing] = useState(false);
  const initial = initialDraftIcon(project);
  const [kind, setKind] = useState<IconKind>(initial.kind);
  const [monogram, setMonogram] = useState(initial.monogram);
  const [emoji, setEmoji] = useState(initial.emoji);
  const [lucideName, setLucideName] = useState(initial.lucideName);
  const [color, setColor] = useState<ProjectIconColor>(initial.color);
  const [error, setError] = useState<string | null>(null);

  const openEditor = () => {
    const next = initialDraftIcon(project);
    setKind(next.kind);
    setMonogram(next.monogram);
    setEmoji(next.emoji);
    setLucideName(next.lucideName);
    setColor(next.color);
    setError(null);
    setEditing(true);
  };

  const previewIcon: KnownProjectIcon =
    kind === "monogram"
      ? { kind: "monogram", text: monogram || deriveProjectMonogram(project.title), color }
      : kind === "emoji"
        ? { kind: "emoji", emoji: emoji.trim() }
        : { kind: "lucide", name: lucideName || "folder", color };

  const handleApply = async () => {
    const candidate: KnownProjectIcon =
      kind === "monogram"
        ? { kind: "monogram", text: monogram, color }
        : kind === "emoji"
          ? { kind: "emoji", emoji }
          : { kind: "lucide", name: lucideName, color };
    const validation = validateProjectIcon(candidate);
    if (validation) {
      setError(validation);
      return;
    }
    setError(null);
    const saved = await onSave(normalizeProjectIcon(candidate));
    if (saved) setEditing(false);
  };

  const handleReset = async () => {
    setError(null);
    const saved = await onSave(null);
    if (saved) setEditing(false);
  };

  const hasCustomIcon = Boolean(project.projectIcon);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <SettingRow
        label={webT("settings.projects.icon.label")}
        description={
          hasCustomIcon
            ? webT("settings.projects.icon.customDescription")
            : webT("settings.projects.icon.autoDescription")
        }
      >
        <ProjectIconBadge title={project.title} icon={project.projectIcon} size={28} />
        <button
          type="button"
          disabled={busy}
          onClick={() => (editing ? setEditing(false) : openEditor())}
          style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
        >
          {editing ? webT("settings.projects.close") : webT("settings.projects.icon.customize")}
        </button>
        {hasCustomIcon && (
          <button
            type="button"
            disabled={busy}
            onClick={() => void handleReset()}
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
          >
            {webT("settings.projects.reset")}
          </button>
        )}
      </SettingRow>

      {editing && (
        <div data-project-icon-editor="" style={SUBTLE_BOX_STYLE}>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
            <div style={SEGMENT_TRACK} role="group" aria-label={webT("settings.projects.icon.styleAria")}>
              {(["monogram", "emoji", "lucide"] as const).map((option) => (
                <button
                  key={option}
                  type="button"
                  aria-pressed={kind === option}
                  disabled={busy}
                  onClick={() => {
                    setKind(option);
                    setError(null);
                  }}
                  style={segmentButtonStyle(kind === option)}
                >
                  {option === "monogram" ? webT("settings.projects.icon.monogram") : option === "emoji" ? webT("settings.projects.icon.emoji") : webT("settings.projects.icon.symbol")}
                </button>
              ))}
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span style={text(11, MUTED)}>{webT("settings.projects.icon.preview")}</span>
              <ProjectIconBadge title={project.title} icon={previewIcon} size={32} />
            </div>
          </div>

          {kind === "monogram" && (
            <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span style={text(12, INK, 500)}>{webT("settings.projects.icon.monogramLabel")}</span>
              <input
                aria-label={webT("settings.projects.icon.monogramAria")}
                value={monogram}
                disabled={busy}
                maxLength={8}
                placeholder={deriveProjectMonogram(project.title)}
                onChange={(e) => {
                  setMonogram(e.target.value);
                  setError(null);
                }}
                style={{ ...INPUT_STYLE, width: 120 }}
              />
            </label>
          )}

          {kind === "emoji" && (
            <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span style={text(12, INK, 500)}>{webT("settings.projects.icon.emoji")}</span>
              <input
                aria-label={webT("settings.projects.icon.emojiAria")}
                value={emoji}
                disabled={busy}
                maxLength={32}
                placeholder="🚀"
                onChange={(e) => {
                  setEmoji(e.target.value);
                  setError(null);
                }}
                style={{ ...INPUT_STYLE, width: 120 }}
              />
            </label>
          )}

          {kind === "lucide" && (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                {CURATED_LUCIDE_ICONS.map((preset) => {
                  const active = lucideName.trim() === preset.name;
                  return (
                    <button
                      key={preset.name}
                      type="button"
                      aria-label={webT("settings.projects.icon.symbolAria", { name: preset.label })}
                      aria-pressed={active}
                      disabled={busy}
                      onClick={() => {
                        setLucideName(preset.name);
                        setError(null);
                      }}
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 5,
                        padding: "4px 8px",
                        borderRadius: 6,
                        cursor: busy ? "default" : "pointer",
                        backgroundColor: active ? "var(--goat2-row-selected, #EFEFEF)" : "var(--goat2-surface, #FFFFFF)",
                        border: active
                          ? "1px solid var(--goat2-border-strong, #DADADA)"
                          : "1px solid var(--goat2-border, #ECECEC)",
                        ...text(12, INK, active ? 500 : undefined),
                      }}
                    >
                      <LucideSymbolGlyph name={preset.name} color={INK} size={13} />
                      {preset.label}
                    </button>
                  );
                })}
              </div>
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span style={text(12, MUTED)}>{webT("settings.projects.icon.customSymbolLabel")}</span>
                <input
                  aria-label={webT("settings.projects.icon.symbolNameAria")}
                  value={lucideName}
                  disabled={busy}
                  placeholder="folder"
                  onChange={(e) => {
                    setLucideName(e.target.value);
                    setError(null);
                  }}
                  style={{ ...INPUT_STYLE, width: 220 }}
                />
              </label>
            </div>
          )}

          {kind !== "emoji" && (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <span style={text(12, INK, 500)}>{webT("settings.projects.icon.color")}</span>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }} role="group" aria-label={webT("settings.projects.icon.colorGroupAria")}>
                {PROJECT_ICON_COLORS.map((swatch) => {
                  const active = color === swatch.value;
                  return (
                    <button
                      key={swatch.value}
                      type="button"
                      aria-label={webT("settings.projects.icon.colorAria", { name: swatch.label })}
                      aria-pressed={active}
                      disabled={busy}
                      onClick={() => setColor(swatch.value)}
                      style={{
                        width: 22,
                        height: 22,
                        borderRadius: 999,
                        padding: 0,
                        cursor: busy ? "default" : "pointer",
                        backgroundColor: swatch.swatch,
                        border: active ? `2px solid ${INK}` : "2px solid transparent",
                        boxShadow: active ? "0 0 0 1px var(--goat2-surface, #FFFFFF) inset" : undefined,
                      }}
                    />
                  );
                })}
              </div>
            </div>
          )}

          {error && (
            <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
              {error}
            </p>
          )}

          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
            <button
              type="button"
              disabled={busy}
              onClick={() => setEditing(false)}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
            >
              {webT("settings.projects.add.cancel")}
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => void handleApply()}
              style={{ ...PRIMARY_BUTTON, ...disabledStyle(busy) }}
            >
              {webT("settings.projects.icon.save")}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
