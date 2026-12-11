// Settings > Appearance row that names the local fonts an agent's theme asks for (appearance.theme_set
// layout.typography uiFontFamily / monoFontFamily) and says when one is not installed on this device. GOAT never
// downloads a font: a missing family falls back to the default stack until the person installs it and reloads.
import { useEffect, useState } from "react";

import { SettingsRow } from "../components/settings/settingsLayout";
import { useWebT } from "../i18n/index.ts";
import { DEFAULT_SANS_FONT_STACK, isFontFamilyAvailable } from "../appearanceFonts.ts";
import { useAppearancePaletteState } from "../appearanceHostSync.ts";
import { isSafeAppearance } from "../appearanceSafeMode.ts";
import { resolveTypography } from "../appearanceLayout.ts";

/** The names this device does not have. Canvas metrics, because document.fonts.check() accepts uninstalled fonts. */
export function missingLocalFonts(
  names: ReadonlyArray<string>,
  isAvailable: (family: string) => boolean = (family) => isFontFamilyAvailable(`"${family}"`),
): string[] {
  return names.filter((name) => !isAvailable(name));
}

export function AppearanceAgentFontsRow() {
  const webT = useWebT();
  const { layout } = useAppearancePaletteState();
  const names = isSafeAppearance() ? [] : resolveTypography(layout?.typography).localNames;
  const namesKey = names.join("\n");
  const [missing, setMissing] = useState<ReadonlyArray<string>>([]);

  // oxlint-disable-next-line goat/react-effect-budget -- reads an external system: which fonts this device has installed (after document.fonts.ready)
  useEffect(() => {
    const wanted = namesKey.length > 0 ? namesKey.split("\n") : [];
    let cancelled = false;
    // Best effort and never blocking: check after the document's own fonts settle.
    const check = () => {
      if (!cancelled) setMissing(missingLocalFonts(wanted));
    };
    const ready = typeof document !== "undefined" ? document.fonts?.ready : undefined;
    if (ready) void ready.then(check, check);
    else check();
    return () => {
      cancelled = true;
    };
  }, [namesKey]);

  if (names.length === 0) return null;
  return (
    <SettingsRow
      id="appearance-agent-fonts"
      data-appearance-agent-fonts=""
      title={webT("settings.appearance.agentFonts.title")}
      description={webT("settings.appearance.agentFonts.description")}
      status={missing.length > 0 ? webT("settings.appearance.agentFonts.missing", { names: missing.join(", ") }) : null}
    >
      <ul className="mt-2 flex flex-wrap gap-1.5">
        {names.map((name) => (
          <li
            key={name}
            data-agent-font={name}
            data-agent-font-missing={missing.includes(name) ? "" : undefined}
            className="rounded-md border border-border px-2 py-0.5 text-sm"
            style={{ fontFamily: `"${name}", ${DEFAULT_SANS_FONT_STACK}` }}
          >
            {name}
          </li>
        ))}
      </ul>
    </SettingsRow>
  );
}
