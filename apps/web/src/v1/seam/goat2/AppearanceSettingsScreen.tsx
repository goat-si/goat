// GOAT 2 seam: Settings > Appearance screen.
// Wires EN/KO i18n, Color mode, Built-in & imported color theme palettes, Editor/GOAT theme JSON
// import, host-backed Agent theme changes toggle, High contrast, Diff colors, Reading width,
// Typography, and Reduce motion.
import "../hooks/localFontsFallback";
import { useEffect, useRef, useState, type ChangeEvent, type KeyboardEvent } from "react";
import {
  DEFAULT_APPEARANCE_CONTRAST,
  DEFAULT_CLIENT_SETTINGS,
  type ChatWidth,
  type ClientSettings,
} from "@goat/contracts";
import { useWebT } from "../../../i18n/index.ts";
import { discoverInstalledFonts } from "../../components/settings/FontFamilyPicker";
import { TypographySection } from "../../components/settings/TypographySettings";
import {
  SettingResetButton,
  SettingsPageContainer,
  SettingsRow,
  SettingsSection,
} from "../../components/settings/settingsLayout";
import {
  Select,
  SelectItem,
  SelectPopup,
  SelectTrigger,
  SelectValue,
} from "../../components/ui/select";
import { Switch } from "../../components/ui/switch";
import {
  BUILT_IN_THEMES,
  GOAT_DARK_THEME_COLORS,
  GOAT_LIGHT_THEME_COLORS,
} from "../../packages/shared/src/themePalettes";
import { AppAtomRegistryProvider } from "../../rpc/atomRegistry";
import { hasNativeLocalFontsApi, installLocalFontsFallback } from "../hooks/localFontsFallback";
import {
  HIGH_CONTRAST_VALUE,
  applyAppearanceDom,
  initializeAppearance,
  setReducedMotion,
  useReducedMotion,
} from "../hooks/useAppearancePrefs";
import { updateClientSettings, useClientSettings } from "../hooks/useSettings";
import { useTheme, type ThemeMode } from "../hooks/useTheme";
import {
  DEFAULT_THEME_PALETTE_ID,
  applyThemePaletteToDom,
  getThemeSwatchColors,
  parseImportedThemeJson,
  type ThemeImportErrorCode,
} from "./appearanceThemeImport.ts";
import {
  addImportedCustomTheme,
  connectAppearanceHost,
  getPaletteSupportedModes,
  removeImportedCustomTheme,
  setActiveThemePalette,
  useAppearancePaletteState,
} from "./appearanceHostSync.ts";
import { DEFAULT_HOST_SETTINGS } from "./generalSettingsHost.ts";
import { useHostSettingsFeed } from "./hostSettingsFeed.ts";
import { FallbackToastProviders } from "./V1AppRootOverlay";

function ThemePreviewArtwork({ mode }: { readonly mode: ThemeMode }) {
  if (mode === "system") {
    return (
      <div
        aria-hidden="true"
        className="relative flex h-16 w-full overflow-hidden rounded-lg border border-border/80"
      >
        <div className="flex w-1/2 flex-col bg-[#FFFFFF] p-2">
          <div className="flex items-center gap-1">
            <span className="size-1.5 rounded-full bg-[#0169CC]" />
            <span className="h-1.5 w-8 rounded-full bg-[#0D0D0D]/80" />
          </div>
          <div className="mt-2 h-1.5 w-10 rounded-full bg-[#5D5D5D]/35" />
          <div className="mt-1 h-1.5 w-7 rounded-full bg-[#5D5D5D]/25" />
        </div>
        <div className="flex w-1/2 flex-col border-l border-[#333333] bg-[#181818] p-2">
          <div className="flex items-center gap-1">
            <span className="size-1.5 rounded-full bg-[#339CFF]" />
            <span className="h-1.5 w-8 rounded-full bg-[#ECECEC]/80" />
          </div>
          <div className="mt-2 h-1.5 w-10 rounded-full bg-[#AFAFAF]/35" />
          <div className="mt-1 h-1.5 w-7 rounded-full bg-[#AFAFAF]/25" />
        </div>
      </div>
    );
  }
  const dark = mode === "dark";
  return (
    <div
      aria-hidden="true"
      className="flex h-16 w-full overflow-hidden rounded-lg border border-border/80"
      style={{ backgroundColor: dark ? "#181818" : "#FFFFFF" }}
    >
      <div
        className="flex w-1/3 flex-col gap-1.5 border-r p-2"
        style={{
          backgroundColor: dark ? "#141414" : "#F7F7F7",
          borderColor: dark ? "rgb(255 255 255 / 10%)" : "#ECECEC",
        }}
      >
        <div className="flex items-center gap-1">
          <span
            className="size-1.5 rounded-full"
            style={{ backgroundColor: dark ? "#339CFF" : "#0169CC" }}
          />
          <span
            className="h-1.5 flex-1 rounded-full"
            style={{ backgroundColor: dark ? "rgb(236 236 236 / 70%)" : "rgb(13 13 13 / 70%)" }}
          />
        </div>
        <span
          className="h-1.5 w-3/4 rounded-full"
          style={{ backgroundColor: dark ? "rgb(175 175 175 / 35%)" : "rgb(93 93 93 / 30%)" }}
        />
        <span
          className="h-1.5 w-2/3 rounded-full"
          style={{ backgroundColor: dark ? "rgb(175 175 175 / 25%)" : "rgb(93 93 93 / 22%)" }}
        />
      </div>
      <div className="flex flex-1 flex-col justify-between p-2">
        <div className="flex flex-col gap-1">
          <span
            className="h-1.5 w-3/4 rounded-full"
            style={{ backgroundColor: dark ? "rgb(236 236 236 / 75%)" : "rgb(13 13 13 / 75%)" }}
          />
          <span
            className="h-1.5 w-1/2 rounded-full"
            style={{ backgroundColor: dark ? "rgb(175 175 175 / 40%)" : "rgb(93 93 93 / 35%)" }}
          />
        </div>
        <div
          className="h-3 w-full rounded"
          style={{
            backgroundColor: dark ? "#242424" : "#F3F3F3",
            border: `1px solid ${dark ? "rgb(255 255 255 / 10%)" : "#ECECEC"}`,
          }}
        />
      </div>
    </div>
  );
}

function PaletteSwatchDots({
  canvas,
  sidebar,
  accent,
  text,
}: {
  readonly canvas: string;
  readonly sidebar: string;
  readonly accent: string;
  readonly text: string;
}) {
  return (
    <span className="inline-flex items-center gap-1" aria-hidden="true">
      <span
        className="size-3 rounded-full border border-border/80"
        style={{ backgroundColor: canvas }}
      />
      <span
        className="size-3 rounded-full border border-border/80"
        style={{ backgroundColor: sidebar }}
      />
      <span
        className="size-3 rounded-full border border-border/80"
        style={{ backgroundColor: accent }}
      />
      <span
        className="size-3 rounded-full border border-border/80"
        style={{ backgroundColor: text }}
      />
    </span>
  );
}

function handleRadioGroupKeyDown<T extends string>(
  event: KeyboardEvent<HTMLDivElement>,
  values: ReadonlyArray<T>,
  onSelect: (value: T) => void,
): void {
  const target = event.target;
  if (!(target instanceof HTMLElement) || target.getAttribute("role") !== "radio") {
    return;
  }
  const radios = Array.from(
    event.currentTarget.querySelectorAll<HTMLButtonElement>('button[role="radio"]:not(:disabled)'),
  );
  const currentIndex = radios.indexOf(target as HTMLButtonElement);
  if (currentIndex < 0 || radios.length === 0) return;

  if (event.key === " " || event.key === "Enter") {
    event.preventDefault();
    const currentValue = values[currentIndex];
    if (currentValue !== undefined) {
      onSelect(currentValue);
    }
    return;
  }

  let nextIndex = -1;
  if (event.key === "ArrowRight" || event.key === "ArrowDown") {
    nextIndex = (currentIndex + 1) % radios.length;
  } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
    nextIndex = (currentIndex - 1 + radios.length) % radios.length;
  } else if (event.key === "Home") {
    nextIndex = 0;
  } else if (event.key === "End") {
    nextIndex = radios.length - 1;
  } else {
    return;
  }

  event.preventDefault();
  const nextRadio = radios[nextIndex];
  const nextValue = values[nextIndex];
  if (nextRadio && nextValue !== undefined) {
    nextRadio.focus();
    onSelect(nextValue);
  }
}

export function AppearanceSettingsScreen() {
  const webT = useWebT();
  const { theme, resolvedTheme, systemDark, setAppearanceMode } = useTheme();
  const settings = useClientSettings();
  const reducedMotion = useReducedMotion();
  const { activePaletteId, customThemes, environmentTheme } = useAppearancePaletteState();

  const [storageWarning, setStorageWarning] = useState<string | null>(null);
  const [importerOpen, setImporterOpen] = useState(false);
  const [importDraft, setImportDraft] = useState("");
  const [importError, setImportError] = useState<string | null>(null);
  const [importStatus, setImportStatus] = useState<string | null>(null);
  const [agentThemeSaving, setAgentThemeSaving] = useState(false);
  const [agentThemeError, setAgentThemeError] = useState<string | null>(null);

  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const didInitFontsRef = useRef(false);
  const agentSaveSeqRef = useRef(0);

  const {
    client: hostClient,
    liveSettings,
    setLiveSettings,
    status: hostStatus,
  } = useHostSettingsFeed({
    onReset: () => {
      agentSaveSeqRef.current += 1;
      setAgentThemeSaving(false);
      setAgentThemeError(null);
    },
    onLiveFrame: () => {
      setAgentThemeError(null);
    },
  });

  // Sync appearance preferences with the connected host when mounted standalone under HostProvider.
  // oxlint-disable-next-line goat/react-effect-budget -- connects external HostClient appearance RPC feed
  useEffect(() => {
    if (!hostClient) return;
    return connectAppearanceHost(hostClient);
  }, [hostClient]);

  // Keep live DOM variables and selected palette tokens synchronized with appearance mode.
  useEffect(() => {
    if (!didInitFontsRef.current) {
      didInitFontsRef.current = true;
      installLocalFontsFallback();
      initializeAppearance();
      if (!hasNativeLocalFontsApi()) {
        discoverInstalledFonts();
      } else {
        const permissions = typeof navigator !== "undefined" ? navigator.permissions : undefined;
        if (typeof permissions?.query === "function") {
          void permissions.query({ name: "local-fonts" as PermissionName }).then(
            (status) => {
              if (status.state === "granted" || status.state === "denied") {
                discoverInstalledFonts();
              }
            },
            () => {},
          );
        }
      }
    }
    applyThemePaletteToDom(activePaletteId, resolvedTheme, customThemes, environmentTheme);
  }, [activePaletteId, resolvedTheme, customThemes, environmentTheme]);

  const highContrast = settings.appearanceContrast > DEFAULT_APPEARANCE_CONTRAST;
  const agentThemeEnabled = liveSettings?.enableAgentThemeWrites ?? false;

  const themeOptions: ReadonlyArray<{
    readonly value: ThemeMode;
    readonly label: string;
    readonly description: string;
  }> = [
    {
      value: "system",
      label: webT("settings.appearance.mode.system"),
      description: webT("settings.appearance.mode.systemDescription"),
    },
    {
      value: "light",
      label: webT("settings.appearance.mode.light"),
      description: webT("settings.appearance.mode.lightDescription"),
    },
    {
      value: "dark",
      label: webT("settings.appearance.mode.dark"),
      description: webT("settings.appearance.mode.darkDescription"),
    },
  ];

  const chatWidthLabels: Readonly<Record<ChatWidth, string>> = {
    comfortable: webT("settings.appearance.chatWidth.comfortable"),
    wide: webT("settings.appearance.chatWidth.wide"),
    full: webT("settings.appearance.chatWidth.full"),
  };

  const diffColorLabels: Readonly<Record<ClientSettings["diffColorScheme"], string>> = {
    "red-green": webT("settings.appearance.diffColors.redGreen"),
    "blue-orange": webT("settings.appearance.diffColors.blueOrange"),
  };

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
    }
  };

  const handleSelectTheme = (next: ThemeMode) => {
    const persisted = setAppearanceMode(next);
    setStorageWarning(persisted ? null : webT("settings.appearance.storageWarning"));
  };

  const handleSelectPalette = (nextId: string) => {
    const supportedModes = getPaletteSupportedModes(nextId);
    const modeOk =
      supportedModes &&
      supportedModes.length === 1 &&
      supportedModes[0] !== resolvedTheme
        ? setAppearanceMode(supportedModes[0]!)
        : true;
    const persisted = setActiveThemePalette(nextId);
    setStorageWarning(modeOk && persisted ? null : webT("settings.appearance.storageWarning"));
  };

  const handleImportJsonText = (rawText: string, fileName?: string) => {
    const result = parseImportedThemeJson(rawText, fileName);
    if (!result.ok) {
      setImportStatus(null);
      setImportError(formatImportError(result.errorCode, result.detail));
      return;
    }
    const hasCurrentModeVariant = Boolean(result.theme.variants?.[resolvedTheme]);
    const modeOk =
      !hasCurrentModeVariant && result.theme.appearance !== resolvedTheme
        ? setAppearanceMode(result.theme.appearance)
        : true;
    const saved = addImportedCustomTheme(result.theme);
    setImportError(null);
    setImportStatus(
      webT("settings.appearance.import.statusImported", { name: result.theme.label }),
    );
    setImportDraft("");
    setStorageWarning(modeOk && saved ? null : webT("settings.appearance.storageWarning"));
  };

  const handleFileChange = (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    void file.text().then(
      (contents) => handleImportJsonText(contents, file.name),
      () => {
        setImportStatus(null);
        setImportError(
          webT("settings.appearance.import.errorInvalidJson", { detail: file.name }),
        );
      },
    );
  };

  const handleRemoveCustomTheme = (id: string) => {
    removeImportedCustomTheme(id);
    setImportStatus(null);
  };

  const handleToggleAgentThemeWrites = async (checked: boolean) => {
    if (!hostClient || hostStatus !== "live") return;
    const seq = agentSaveSeqRef.current + 1;
    agentSaveSeqRef.current = seq;
    setAgentThemeSaving(true);
    setAgentThemeError(null);
    const result = await hostClient.command({
      type: "update_settings",
      enableAgentThemeWrites: checked,
    });
    if (agentSaveSeqRef.current !== seq) return;
    setAgentThemeSaving(false);
    if (!result.ok) {
      const reason = result.error?.message || "unknown error";
      setAgentThemeError(webT("settings.appearance.agentThemes.saveError", { reason }));
      return;
    }
    setLiveSettings((prev) => ({
      ...(prev ?? DEFAULT_HOST_SETTINGS),
      enableAgentThemeWrites: checked,
    }));
  };

  const resolvedModeLabel =
    resolvedTheme === "dark"
      ? webT("settings.appearance.mode.dark")
      : webT("settings.appearance.mode.light");
  const resolvedDescription =
    theme === "system"
      ? webT("settings.appearance.mode.statusSystem", { mode: resolvedModeLabel.toLowerCase() })
      : webT("settings.appearance.mode.statusFixed", { mode: resolvedModeLabel.toLowerCase() });

  const defaultSwatches =
    resolvedTheme === "dark" ? GOAT_DARK_THEME_COLORS : GOAT_LIGHT_THEME_COLORS;

  const activePaletteLabel =
    activePaletteId === DEFAULT_THEME_PALETTE_ID
      ? webT("settings.appearance.palette.default")
      : (BUILT_IN_THEMES.find((t) => t.id === activePaletteId)?.label ??
        customThemes.find((t) => t.id === activePaletteId)?.label ??
        (environmentTheme?.id === activePaletteId ? environmentTheme.label : undefined) ??
        webT("settings.appearance.palette.default"));

  const themeModeValues: ReadonlyArray<ThemeMode> = themeOptions.map((option) => option.value);
  const paletteOptionIds: ReadonlyArray<string> = [
    DEFAULT_THEME_PALETTE_ID,
    ...BUILT_IN_THEMES.map((palette) => palette.id),
    ...(environmentTheme ? [environmentTheme.id] : []),
    ...customThemes.map((custom) => custom.id),
  ];
  const paletteTabStopId = paletteOptionIds.includes(activePaletteId)
    ? activePaletteId
    : DEFAULT_THEME_PALETTE_ID;

  const agentThemeStatus = agentThemeError
    ? null
    : hostStatus === "loading"
      ? webT("settings.appearance.agentThemes.loading")
      : hostStatus === "unavailable"
        ? webT("settings.appearance.agentThemes.disconnected")
        : agentThemeSaving
          ? webT("settings.appearance.agentThemes.saving")
          : agentThemeEnabled
            ? webT("settings.appearance.agentThemes.enabledStatus")
            : webT("settings.appearance.agentThemes.disabledStatus");

  return (
    <AppAtomRegistryProvider>
      <FallbackToastProviders>
        <SettingsPageContainer>
          <SettingsSection id="theme" title={webT("settings.appearance.themeSection")}>
            <SettingsRow
              id="theme-mode"
              title={webT("settings.appearance.mode.title")}
              description={webT("settings.appearance.mode.description")}
              status={storageWarning ?? resolvedDescription}
              resetAction={
                theme !== "system" ? (
                  <SettingResetButton
                    label={webT("settings.appearance.mode.resetLabel")}
                    onClick={() => handleSelectTheme("system")}
                  />
                ) : null
              }
            >
              <div
                role="radiogroup"
                aria-label={webT("settings.appearance.mode.ariaLabel")}
                onKeyDown={(event) => handleRadioGroupKeyDown(event, themeModeValues, handleSelectTheme)}
                className="grid grid-cols-1 gap-3 pt-3 pb-2 sm:grid-cols-3"
              >
                {themeOptions.map((option) => {
                  const selected = theme === option.value;
                  const badge =
                    option.value === "system"
                      ? systemDark
                        ? webT("settings.appearance.mode.dark")
                        : webT("settings.appearance.mode.light")
                      : null;
                  return (
                    <button
                      key={option.value}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      tabIndex={selected ? 0 : -1}
                      data-theme-option={option.value}
                      onClick={() => handleSelectTheme(option.value)}
                      className={`flex flex-col gap-2 rounded-xl border p-2.5 text-left transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring ${
                        selected
                          ? "border-ring bg-accent/60 shadow-xs"
                          : "border-border bg-card hover:bg-accent/40"
                      }`}
                    >
                      <ThemePreviewArtwork mode={option.value} />
                      <div className="flex items-center justify-between gap-2 px-0.5">
                        <span className="text-sm font-medium text-foreground">{option.label}</span>
                        {badge ? (
                          <span className="rounded bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground">
                            {badge}
                          </span>
                        ) : selected ? (
                          <span className="size-2 rounded-full bg-ring" aria-hidden="true" />
                        ) : null}
                      </div>
                      <span className="px-0.5 text-xs text-muted-foreground">
                        {option.description}
                      </span>
                    </button>
                  );
                })}
              </div>
            </SettingsRow>

            <SettingsRow
              id="color-palette"
              title={webT("settings.appearance.palette.title")}
              description={webT("settings.appearance.palette.description")}
              status={webT("settings.appearance.palette.statusActive", {
                name: activePaletteLabel,
              })}
              resetAction={
                activePaletteId !== DEFAULT_THEME_PALETTE_ID ? (
                  <SettingResetButton
                    label={webT("settings.appearance.palette.resetLabel")}
                    onClick={() => handleSelectPalette(DEFAULT_THEME_PALETTE_ID)}
                  />
                ) : null
              }
            >
              <div
                role="radiogroup"
                aria-label={webT("settings.appearance.palette.ariaLabel")}
                onKeyDown={(event) =>
                  handleRadioGroupKeyDown(event, paletteOptionIds, handleSelectPalette)
                }
                className="grid grid-cols-1 gap-2.5 pt-3 pb-2 sm:grid-cols-3"
              >
                <button
                  type="button"
                  role="radio"
                  aria-checked={activePaletteId === DEFAULT_THEME_PALETTE_ID}
                  tabIndex={paletteTabStopId === DEFAULT_THEME_PALETTE_ID ? 0 : -1}
                  data-palette-option={DEFAULT_THEME_PALETTE_ID}
                  onClick={() => handleSelectPalette(DEFAULT_THEME_PALETTE_ID)}
                  className={`flex items-center justify-between gap-2 rounded-lg border px-3 py-2.5 text-left transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring ${
                    activePaletteId === DEFAULT_THEME_PALETTE_ID
                      ? "border-ring bg-accent/60 shadow-xs"
                      : "border-border bg-card hover:bg-accent/40"
                  }`}
                >
                  <div className="min-w-0">
                    <div className="truncate text-sm font-medium text-foreground">
                      {webT("settings.appearance.palette.default")}
                    </div>
                    <div className="truncate text-xs text-muted-foreground">
                      {webT("settings.appearance.palette.defaultDescription")}
                    </div>
                  </div>
                  <PaletteSwatchDots
                    canvas={defaultSwatches.canvas}
                    sidebar={defaultSwatches.sidebar}
                    accent={defaultSwatches.accent}
                    text={defaultSwatches.text}
                  />
                </button>

                {BUILT_IN_THEMES.map((palette) => {
                  const selected = activePaletteId === palette.id;
                  const swatch = getThemeSwatchColors(palette, resolvedTheme);
                  return (
                    <button
                      key={palette.id}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      tabIndex={paletteTabStopId === palette.id ? 0 : -1}
                      data-palette-option={palette.id}
                      onClick={() => handleSelectPalette(palette.id)}
                      className={`flex items-center justify-between gap-2 rounded-lg border px-3 py-2.5 text-left transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring ${
                        selected
                          ? "border-ring bg-accent/60 shadow-xs"
                          : "border-border bg-card hover:bg-accent/40"
                      }`}
                    >
                      <span className="truncate text-sm font-medium text-foreground">
                        {palette.label}
                      </span>
                      <PaletteSwatchDots
                        canvas={swatch.canvas}
                        sidebar={swatch.sidebar}
                        accent={swatch.accent}
                        text={swatch.text}
                      />
                    </button>
                  );
                })}

                {environmentTheme
                  ? (() => {
                      const selected = activePaletteId === environmentTheme.id;
                      const swatch = getThemeSwatchColors(environmentTheme, resolvedTheme);
                      return (
                        <button
                          key={environmentTheme.id}
                          type="button"
                          role="radio"
                          aria-checked={selected}
                          tabIndex={paletteTabStopId === environmentTheme.id ? 0 : -1}
                          data-palette-option={environmentTheme.id}
                          onClick={() => handleSelectPalette(environmentTheme.id)}
                          className={`flex items-center justify-between gap-2 rounded-lg border px-3 py-2.5 text-left transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring ${
                            selected
                              ? "border-ring bg-accent/60 shadow-xs"
                              : "border-border bg-card hover:bg-accent/40"
                          }`}
                        >
                          <span className="truncate text-sm font-medium text-foreground">
                            {environmentTheme.label}
                          </span>
                          <PaletteSwatchDots
                            canvas={swatch.canvas}
                            sidebar={swatch.sidebar}
                            accent={swatch.accent}
                            text={swatch.text}
                          />
                        </button>
                      );
                    })()
                  : null}

                {customThemes.map((custom) => {
                  const selected = activePaletteId === custom.id;
                  const swatch = getThemeSwatchColors(custom, resolvedTheme);
                  return (
                    <div
                      key={custom.id}
                      data-custom-palette-card={custom.id}
                      className={`flex items-center justify-between gap-2 rounded-lg border px-3 py-2 text-left transition-colors ${
                        selected ? "border-ring bg-accent/60 shadow-xs" : "border-border bg-card"
                      }`}
                    >
                      <button
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        tabIndex={paletteTabStopId === custom.id ? 0 : -1}
                        data-palette-option={custom.id}
                        onClick={() => handleSelectPalette(custom.id)}
                        className="flex min-w-0 flex-1 items-center justify-between gap-2 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <div className="min-w-0">
                          <div className="truncate text-sm font-medium text-foreground">
                            {custom.label}
                          </div>
                          <div className="text-[11px] text-muted-foreground">
                            {webT("settings.appearance.palette.customBadge")}
                          </div>
                        </div>
                        <PaletteSwatchDots
                          canvas={swatch.canvas}
                          sidebar={swatch.sidebar}
                          accent={swatch.accent}
                          text={swatch.text}
                        />
                      </button>
                      <button
                        type="button"
                        data-remove-custom-palette={custom.id}
                        aria-label={webT("settings.appearance.palette.removeCustomAria", {
                          name: custom.label,
                        })}
                        onClick={() => handleRemoveCustomTheme(custom.id)}
                        className="shrink-0 rounded px-1.5 py-0.5 text-xs text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        {webT("settings.appearance.palette.removeCustom")}
                      </button>
                    </div>
                  );
                })}
              </div>
            </SettingsRow>

            <SettingsRow
              id="theme-import"
              title={webT("settings.appearance.import.title")}
              description={webT("settings.appearance.import.description")}
              status={importStatus}
              control={
                <button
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
                      onClick={() => handleImportJsonText(importDraft)}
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

            <SettingsRow
              id="agent-theme-writes"
              title={webT("settings.appearance.agentThemes.title")}
              description={webT("settings.appearance.agentThemes.description")}
              status={agentThemeStatus}
              resetAction={
                hostStatus === "live" && agentThemeEnabled ? (
                  <SettingResetButton
                    label={webT("settings.appearance.agentThemes.resetLabel")}
                    onClick={() => {
                      void handleToggleAgentThemeWrites(false);
                    }}
                  />
                ) : null
              }
              control={
                <Switch
                  checked={agentThemeEnabled}
                  disabled={hostStatus !== "live" || agentThemeSaving}
                  onCheckedChange={(checked) => {
                    void handleToggleAgentThemeWrites(Boolean(checked));
                  }}
                  aria-label={webT("settings.appearance.agentThemes.ariaLabel")}
                />
              }
            >
              {agentThemeError ? (
                <div
                  role="alert"
                  data-agent-theme-error=""
                  className="mt-2 rounded-md border border-destructive/40 bg-destructive/10 px-2.5 py-2 text-xs text-destructive"
                >
                  {agentThemeError}
                </div>
              ) : null}
            </SettingsRow>

            <SettingsRow
              id="high-contrast"
              title={webT("settings.appearance.highContrast.title")}
              description={webT("settings.appearance.highContrast.description")}
              resetAction={
                highContrast ? (
                  <SettingResetButton
                    label={webT("settings.appearance.highContrast.resetLabel")}
                    onClick={() => {
                      void updateClientSettings({
                        appearanceContrast: DEFAULT_APPEARANCE_CONTRAST,
                      }).then(() => applyAppearanceDom());
                    }}
                  />
                ) : null
              }
              control={
                <Switch
                  checked={highContrast}
                  onCheckedChange={(checked) => {
                    void updateClientSettings({
                      appearanceContrast: checked
                        ? HIGH_CONTRAST_VALUE
                        : DEFAULT_APPEARANCE_CONTRAST,
                    }).then(() => applyAppearanceDom());
                  }}
                  aria-label={webT("settings.appearance.highContrast.title")}
                />
              }
            />

            <SettingsRow
              id="diff-color-scheme"
              title={webT("settings.appearance.diffColors.title")}
              description={webT("settings.appearance.diffColors.description")}
              resetAction={
                settings.diffColorScheme !== DEFAULT_CLIENT_SETTINGS.diffColorScheme ? (
                  <SettingResetButton
                    label={webT("settings.appearance.diffColors.resetLabel")}
                    onClick={() => {
                      void updateClientSettings({
                        diffColorScheme: DEFAULT_CLIENT_SETTINGS.diffColorScheme,
                      }).then(() => applyAppearanceDom());
                    }}
                  />
                ) : null
              }
              control={
                <Select
                  value={settings.diffColorScheme}
                  onValueChange={(value) => {
                    if (value === "red-green" || value === "blue-orange") {
                      void updateClientSettings({ diffColorScheme: value }).then(() =>
                        applyAppearanceDom(),
                      );
                    }
                  }}
                >
                  <SelectTrigger
                    size="sm"
                    className="w-full sm:w-44"
                    aria-label={webT("settings.appearance.diffColors.title")}
                  >
                    <SelectValue>{diffColorLabels[settings.diffColorScheme]}</SelectValue>
                  </SelectTrigger>
                  <SelectPopup align="end" alignItemWithTrigger={false}>
                    {(["red-green", "blue-orange"] as const).map((value) => (
                      <SelectItem key={value} hideIndicator value={value}>
                        {diffColorLabels[value]}
                      </SelectItem>
                    ))}
                  </SelectPopup>
                </Select>
              }
            />

            <p
              data-desktop-material-notice=""
              className="px-3 py-2 text-xs leading-relaxed text-muted-foreground sm:px-4"
            >
              {webT("settings.appearance.desktopMaterialNotice")}
            </p>
          </SettingsSection>

          <SettingsSection id="interface" title={webT("settings.appearance.interfaceSection")}>
            <SettingsRow
              id="chat-width"
              title={webT("settings.appearance.chatWidth.title")}
              description={webT("settings.appearance.chatWidth.description")}
              resetAction={
                settings.chatWidth !== DEFAULT_CLIENT_SETTINGS.chatWidth ? (
                  <SettingResetButton
                    label={webT("settings.appearance.chatWidth.resetLabel")}
                    onClick={() => {
                      void updateClientSettings({
                        chatWidth: DEFAULT_CLIENT_SETTINGS.chatWidth,
                      }).then(() => applyAppearanceDom());
                    }}
                  />
                ) : null
              }
              control={
                <Select
                  value={settings.chatWidth}
                  onValueChange={(value) => {
                    if (value === "comfortable" || value === "wide" || value === "full") {
                      void updateClientSettings({ chatWidth: value }).then(() =>
                        applyAppearanceDom(),
                      );
                    }
                  }}
                >
                  <SelectTrigger
                    size="sm"
                    className="w-full sm:w-44"
                    aria-label={webT("settings.appearance.chatWidth.title")}
                  >
                    <SelectValue>{chatWidthLabels[settings.chatWidth]}</SelectValue>
                  </SelectTrigger>
                  <SelectPopup align="end" alignItemWithTrigger={false}>
                    {(["comfortable", "wide", "full"] as const).map((value) => (
                      <SelectItem key={value} hideIndicator value={value}>
                        {chatWidthLabels[value]}
                      </SelectItem>
                    ))}
                  </SelectPopup>
                </Select>
              }
            />
          </SettingsSection>

          <TypographySection />

          <SettingsSection id="motion" title={webT("settings.appearance.motionSection")}>
            <SettingsRow
              id="reduced-motion"
              title={webT("settings.appearance.reducedMotion.title")}
              description={webT("settings.appearance.reducedMotion.description")}
              resetAction={
                reducedMotion ? (
                  <SettingResetButton
                    label={webT("settings.appearance.reducedMotion.resetLabel")}
                    onClick={() => setReducedMotion(false)}
                  />
                ) : null
              }
              control={
                <Switch
                  checked={reducedMotion}
                  onCheckedChange={(checked) => setReducedMotion(Boolean(checked))}
                  aria-label={webT("settings.appearance.reducedMotion.title")}
                />
              }
            />
          </SettingsSection>
        </SettingsPageContainer>
      </FallbackToastProviders>
    </AppAtomRegistryProvider>
  );
}
