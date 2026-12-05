// Settings > Appearance "Community themes" row: GOAT 1's Open VSX search (ThemeSearchSection, adapted lift), which GOAT 1
// showed inside its theme import dialog. Its requests and any install stop when the row closes or Settings unmounts.
import { useEffect, useState } from "react";
import { useWebT } from "../../../i18n/index.ts";
import { ThemeSearchSection } from "../../components/settings/ThemeSearchSection";
import { SettingsRow } from "../../components/settings/settingsLayout";
import type { ThemeAppearance } from "../../packages/shared/src/themePalettes";
import type { ThemeMode } from "../hooks/useTheme";
import { modeToShowTheme } from "./themeFileImport.ts";

export function ThemeSearchRow({
  resolvedTheme,
  setAppearanceMode,
  onSaved,
}: {
  readonly resolvedTheme: ThemeAppearance;
  readonly setAppearanceMode: (mode: ThemeMode) => boolean;
  /** Whether the install and any mode switch it made were stored. */
  readonly onSaved: (saved: boolean) => void;
}) {
  const webT = useWebT();
  const [session, setSession] = useState<AbortController | null>(null);
  const [status, setStatus] = useState<string | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- aborts the open search session's Open VSX requests on unmount
  useEffect(() => () => session?.abort(), [session]);

  const toggle = () => {
    if (session) {
      session.abort();
      setSession(null);
      return;
    }
    setStatus(null);
    setSession(new AbortController());
  };

  return (
    <SettingsRow
      id="theme-search"
      title={webT("settings.appearance.openVsx.title")}
      description={webT("settings.appearance.openVsx.description")}
      status={status}
      control={
        <button
          type="button"
          data-theme-search-toggle=""
          aria-expanded={session !== null}
          onClick={toggle}
          className="rounded-md border border-border bg-card px-3 py-1.5 text-xs font-medium text-foreground transition-colors hover:bg-accent/50 focus-visible:ring-2 focus-visible:ring-ring"
        >
          {session ? webT("settings.appearance.openVsx.toggleClose") : webT("settings.appearance.openVsx.toggleOpen")}
        </button>
      }
    >
      {session ? (
        <div className="mt-3 rounded-lg border border-border bg-muted/30 p-3">
          <ThemeSearchSection
            signal={session.signal}
            onInstalled={(themes) => {
              const [first] = themes;
              setStatus(
                themes.length === 1 && first
                  ? webT("settings.appearance.import.statusImported", { name: first.label })
                  : webT("settings.appearance.import.statusImportedMany", { count: String(themes.length) }),
              );
              // The first theme is selected; one made for the other mode only takes the window there.
              const mode = first ? modeToShowTheme(first, resolvedTheme) : null;
              onSaved(mode ? setAppearanceMode(mode) : true);
            }}
          />
        </div>
      ) : null}
    </SettingsRow>
  );
}
