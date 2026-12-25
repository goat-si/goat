// Settings > Appearance "Import theme JSON" row: VS Code color themes, GOAT 1 theme files and GOAT 2 role JSON,
// one file pasted or several chosen at once (a Light and a Dark file of one theme become one theme, as in GOAT 1's
// ThemeImportDialog.tsx). Parsing lives in appearanceThemeImport.ts; saving in appearanceHostSync.ts.
import { useRef, useState, type ChangeEvent } from "react";
import { useWebT } from "./i18n/index.ts";
import { SettingsRow } from "./components/settings/settingsLayout";
import type { ThemeAppearance } from "@goat2/client/theme-palettes";
import type { ThemeMode } from "./hooks/useTheme";
import {
  addImportedCustomTheme,
  addImportedCustomThemes,
  addImportedCustomThemeThroughHost,
  getAppearancePaletteState,
  useAppearancePaletteState,
} from "./appearanceHostSync.ts";
import type { ImportedThemePalette, ThemeImportErrorCode } from "./appearanceThemeImport.ts";
import {
  importThemeFiles,
  importThemeJson,
  modeToShowTheme,
  withFreeThemeName,
} from "./themeFileImport.ts";

export function ThemeImportRow({
  resolvedTheme,
  setAppearanceMode,
  onSaved,
}: {
  readonly resolvedTheme: ThemeAppearance;
  readonly setAppearanceMode: (mode: ThemeMode) => boolean;
  /** Whether the import and any mode switch it made were stored. */
  readonly onSaved: (saved: boolean) => void;
}) {
  const webT = useWebT();
  const { customThemes } = useAppearancePaletteState();
  const [importerOpen, setImporterOpen] = useState(false);
  const [importDraft, setImportDraft] = useState("");
  const [importError, setImportError] = useState<string | null>(null);
  const [importStatus, setImportStatus] = useState<string | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  // Files are read and their CSS checked asynchronously: each selection or paste takes a request id when it starts,
  // and only the latest one, while the row is mounted, may report or save (GOAT 1 ThemeImportDialog.tsx:241-244).
  const importRequestRef = useRef(0);
  const [endRequestsWithRow] = useState(() => (control: HTMLElement | null) => (control ? () => { importRequestRef.current += 1; } : undefined));

  const formatImportError = (code: ThemeImportErrorCode, detail: string): string => {
    switch (code) {
      case "too_large":
        return webT("settings.appearance.import.errorTooLarge");
      case "invalid_json":
        return webT("settings.appearance.import.errorInvalidJson", { detail });
      case "missing_colors":
        return webT("settings.appearance.import.errorMissingColors", { detail });
      case "invalid_color":
        return webT("settings.appearance.import.errorInvalidColor", { detail });
      case "low_contrast":
        return webT("settings.appearance.import.errorLowContrast", { detail });
      case "unreadable_theme":
        return webT("settings.appearance.import.errorUnreadable", { detail });
      case "css_invalid":
        return webT("settings.appearance.import.errorCssInvalid");
      case "css_resource":
        return webT("settings.appearance.import.errorCssResource");
    }
  };

  const formatHostRefusal = (refusal: "refused" | "offline"): string =>
    refusal === "offline"
      ? webT("settings.appearance.import.errorCssOffline")
      : webT("settings.appearance.import.errorCssHostRefused");

  // Each theme with CSS is kept only if the host accepts its CSS too (addImportedCustomThemeThroughHost), one at a time
  // so one refusal never takes the others along; then the kept themes are selected as before. What the person did
  // while the host answered wins: a theme removed meanwhile stays removed, and a palette chosen meanwhile stays chosen
  // (the imported themes are then added without selecting them). Null when a newer import took over.
  const storeImportedThemes = async (requestId: number, themes: ReadonlyArray<ImportedThemePalette>) => {
    const activeBefore = getAppearancePaletteState().activePaletteId;
    let waited = false;
    const refused: Array<{ readonly theme: ImportedThemePalette; readonly refusal: "refused" | "offline" }> = [];
    for (const theme of themes) {
      if (!theme.css) continue;
      const outcome = await addImportedCustomThemeThroughHost(theme);
      if (requestId !== importRequestRef.current) return null;
      waited = true;
      if (outcome !== "saved") refused.push({ theme, refusal: outcome });
    }
    const current = getAppearancePaletteState();
    const kept = themes.filter(
      (theme) => !refused.some((item) => item.theme === theme) && (!theme.css || current.customThemes.includes(theme)),
    );
    const select = !waited || current.activePaletteId === activeBefore;
    const [only] = kept;
    const saved =
      kept.length === 0 ||
      (select && kept.length === 1 && only ? addImportedCustomTheme(only) : addImportedCustomThemes(kept, select));
    return { kept, saved, refused, select };
  };

  const handleImportJsonText = async (requestId: number, rawText: string, fileName?: string) => {
    const result = await importThemeJson(rawText, fileName);
    if (requestId !== importRequestRef.current) return;
    if (!result.ok) {
      setImportStatus(null);
      setImportError(formatImportError(result.errorCode, result.detail));
      return;
    }
    const theme = result.unnamed
      ? withFreeThemeName(result.theme, new Set(customThemes.map((item) => item.id)))
      : result.theme;
    const stored = await storeImportedThemes(requestId, [theme]);
    if (!stored || requestId !== importRequestRef.current) return;
    const [refused] = stored.refused;
    if (refused) {
      setImportStatus(null);
      setImportError(formatHostRefusal(refused.refusal));
      return;
    }
    setImportError(null);
    setImportDraft("");
    // Removed or another palette chosen while the host answered: the import stays as the person left it, unannounced.
    if (stored.kept.length === 0 || !stored.select) {
      setImportStatus(null);
      onSaved(stored.saved);
      return;
    }
    const modeOk = followImportedThemeMode(theme);
    setImportStatus(webT("settings.appearance.import.statusImported", { name: theme.label }));
    onSaved(modeOk && stored.saved);
  };

  // A theme made for one mode only switches the window to that mode, as GOAT 1's picker does.
  const followImportedThemeMode = (theme: ImportedThemePalette): boolean => {
    const mode = modeToShowTheme(theme, resolvedTheme);
    return mode ? setAppearanceMode(mode) : true;
  };

  const handleImportFiles = async (requestId: number, files: ReadonlyArray<{ name: string; text: string }>) => {
    if (requestId !== importRequestRef.current) return;
    const { themes, failures } = await importThemeFiles(files);
    if (requestId !== importRequestRef.current) return;
    const stored = themes.length > 0 ? await storeImportedThemes(requestId, themes) : null;
    if (themes.length > 0 && (!stored || requestId !== importRequestRef.current)) return;
    const refused = (stored?.refused ?? []).map((item) => `${item.theme.label}: ${formatHostRefusal(item.refusal)}`);
    setImportError(
      failures.length + refused.length > 0
        ? [
            ...failures.map((failure) => `${failure.name}: ${formatImportError(failure.errorCode, failure.detail)}`),
            ...refused,
          ].join("; ")
        : null,
    );
    const kept = stored?.kept ?? [];
    const [first] = kept;
    if (!first || !stored || !stored.select) {
      setImportStatus(null);
      if (stored) onSaved(stored.saved);
      return;
    }
    const modeOk = followImportedThemeMode(first);
    setImportStatus(
      kept.length === 1
        ? webT("settings.appearance.import.statusImported", { name: first.label })
        : webT("settings.appearance.import.statusImportedMany", { count: String(kept.length) }),
    );
    onSaved(modeOk && stored.saved);
  };

  const handleFileChange = (event: ChangeEvent<HTMLInputElement>) => {
    const files = [...(event.target.files ?? [])];
    event.target.value = "";
    const requestId = ++importRequestRef.current;
    if (files.length > 1) {
      void Promise.all(
        files.map((item) =>
          item.text().then(
            (text) => ({ name: item.name, text }),
            () => ({ name: item.name, text: "" }),
          ),
        ),
      ).then((read) => handleImportFiles(requestId, read));
      return;
    }
    const file = files[0];
    if (!file) return;
    void file.text().then(
      (contents) => (requestId === importRequestRef.current ? handleImportJsonText(requestId, contents, file.name) : undefined),
      () => {
        if (requestId !== importRequestRef.current) return;
        setImportStatus(null);
        setImportError(
          webT("settings.appearance.import.errorInvalidJson", { detail: file.name }),
        );
      },
    );
  };

  return (
    <SettingsRow
      id="theme-import"
      title={webT("settings.appearance.import.title")}
      description={webT("settings.appearance.import.description")}
      status={importStatus}
      control={
        <button
          ref={endRequestsWithRow}
          type="button"
          data-theme-import-toggle=""
          aria-expanded={importerOpen}
          onClick={() => setImporterOpen((open) => !open)}
          className="rounded-md border border-border bg-card px-3 py-1.5 text-xs font-medium text-foreground transition-colors hover:bg-accent/50 focus-visible:ring-2 focus-visible:ring-ring"
        >
          {importerOpen
            ? webT("settings.appearance.import.toggleClose")
            : webT("settings.appearance.import.toggleOpen")}
        </button>
      }
    >
      {importerOpen ? (
        <div className="mt-3 flex flex-col gap-2.5 rounded-lg border border-border bg-muted/30 p-3">
          <div className="flex flex-wrap items-center gap-2">
            <input
              ref={fileInputRef}
              type="file"
              accept=".json,application/json"
              multiple
              data-theme-import-file=""
              onChange={handleFileChange}
              className="sr-only"
              aria-label={webT("settings.appearance.import.uploadButton")}
            />
            <button
              type="button"
              onClick={() => fileInputRef.current?.click()}
              className="rounded-md border border-border bg-card px-3 py-1.5 text-xs font-medium text-foreground transition-colors hover:bg-accent/50 focus-visible:ring-2 focus-visible:ring-ring"
            >
              {webT("settings.appearance.import.uploadButton")}
            </button>
          </div>

          <label className="flex flex-col gap-1.5">
            <span className="text-xs font-medium text-foreground">
              {webT("settings.appearance.import.pasteLabel")}
            </span>
            <textarea
              data-theme-import-textarea=""
              rows={5}
              value={importDraft}
              onChange={(event) => {
                setImportDraft(event.target.value);
                if (importError) setImportError(null);
              }}
              placeholder={webT("settings.appearance.import.pastePlaceholder")}
              className="w-full rounded-md border border-border bg-background p-2 font-mono text-xs text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring"
            />
          </label>

          {importError ? (
            <div
              role="alert"
              data-theme-import-error=""
              className="rounded-md border border-destructive/40 bg-destructive/10 px-2.5 py-2 text-xs text-destructive"
            >
              {importError}
            </div>
          ) : null}

          <div className="flex items-center gap-2">
            <button
              type="button"
              data-theme-import-apply=""
              disabled={importDraft.trim().length === 0}
              onClick={() => void handleImportJsonText(++importRequestRef.current, importDraft)}
              className="rounded-md border border-border bg-foreground px-3 py-1.5 text-xs font-medium text-background transition-opacity disabled:opacity-40 focus-visible:ring-2 focus-visible:ring-ring"
            >
              {webT("settings.appearance.import.apply")}
            </button>
            <button
              type="button"
              data-theme-import-clear=""
              onClick={() => {
                setImportDraft("");
                setImportError(null);
              }}
              className="rounded-md border border-border bg-card px-3 py-1.5 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
            >
              {webT("settings.appearance.import.clear")}
            </button>
          </div>
        </div>
      ) : null}
    </SettingsRow>
  );
}
