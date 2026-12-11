// Makes a palette reach every surface (devlog 2026-12-11 prompt themes, owner feedback "show the whole app change"):
// the shell's semantic token layer (--surface-*, --fg-*, --border-*, DESIGN.md) mapped from the palette roles, and one
// stylesheet that applies the palette on every [data-v1] boundary. Those boundaries redeclare the lifted tokens
// (--background, --card, ...) from the scoped v1 stylesheet, so values set on <html> alone stop at the first boundary.
// The stylesheet exists only while a palette is active; the default look and safe mode never create it.

const SCOPE_STYLE_ID = "goat2-palette-scope";

/** The DESIGN.md surface, ink and border tokens for a palette's resolved colors. */
export function semanticShellTokens(colors: Readonly<Record<string, string>>): ReadonlyArray<readonly [string, string | undefined]> {
  const canvas = colors["canvas"];
  const surface = colors["surface"] ?? canvas;
  const raised = colors["surfaceRaised"] ?? colors["muted"] ?? surface;
  const sidebar = colors["sidebar"] ?? canvas;
  const text = colors["text"];
  const muted = colors["mutedForeground"] ?? colors["textMuted"];
  const border = colors["border"];
  const selected = colors["sidebarRowSelected"] ?? colors["accentSurface"] ?? colors["secondary"] ?? raised;
  return [
    ["--surface-shell", colors["chrome"] ?? sidebar],
    ["--surface-sidebar", sidebar],
    ["--surface-well", canvas],
    ["--surface-code-well", colors["codeBackground"] ?? raised],
    ["--surface-bevel-outer", raised],
    ["--surface-bevel-inner", surface],
    ["--surface-user-bubble", colors["messageSurface"] ?? raised],
    ["--surface-row-selected", selected],
    ["--surface-popover", colors["surfaceOverlay"] ?? surface],
    ["--border-subtle", border],
    ["--border-bevel-outer", border],
    ["--border-bevel-inner", border],
    ["--border-strong", colors["sidebarBorder"] ?? border],
    ["--fg-primary", text],
    ["--fg-on-primary", colors["accentForeground"]],
    ["--fg-secondary", colors["secondaryForeground"] ?? text],
    ["--fg-muted", muted],
    ["--fg-faint", muted],
    ["--goat-composer-fill", surface],
    ["--app-chrome-background", colors["chrome"] ?? sidebar],
  ];
}

/** Writes (or removes, for an empty list) the stylesheet that carries the palette into every [data-v1] boundary. */
export function syncPaletteScope(declarations: ReadonlyArray<readonly [string, string]>): void {
  if (typeof document === "undefined") return;
  const existing = document.getElementById(SCOPE_STYLE_ID);
  if (declarations.length === 0) {
    existing?.remove();
    return;
  }
  const body = declarations.map(([prop, value]) => `  ${prop}: ${value} !important;`).join("\n");
  const css = `[data-v1], [data-v1-body] {\n${body}\n}\n`;
  const style = existing ?? document.createElement("style");
  if (!existing) {
    style.id = SCOPE_STYLE_ID;
    document.head.append(style);
  }
  if (style.textContent !== css) style.textContent = css;
}
