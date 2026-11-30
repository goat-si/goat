// GOAT 2 seam (Wave 6-W3, Part 6 Appearance): Settings › Appearance screen.
// Adapted from GOAT 1 apps/web/src/components/settings/AppearanceSettingsPanel.tsx @916b5ccc1b2 (see docs/PROVENANCE.md).
// Every control rendered here is live-backed by reactive stores and CSS custom properties / attributes on
// document.documentElement; desktop-only window material (vibrancy / translucent sidebar) is disclosed honestly.
import { useEffect, useState } from "react";
import {
  DEFAULT_APPEARANCE_CONTRAST,
  DEFAULT_CLIENT_SETTINGS,
  DEFAULT_CODE_FONT_SIZE,
  DEFAULT_INTERFACE_FONT_SIZE,
  MAX_CODE_FONT_SIZE,
  MAX_INTERFACE_FONT_SIZE,
  MIN_CODE_FONT_SIZE,
  MIN_INTERFACE_FONT_SIZE,
  type ChatWidth,
  type ClientSettings,
} from "@goat/contracts";
import {
  SettingResetButton,
  SettingsPageContainer,
  SettingsRow,
  SettingsSection,
} from "../../components/settings/settingsLayout";
import { Button } from "../../components/ui/button";
import {
  Select,
  SelectItem,
  SelectPopup,
  SelectTrigger,
  SelectValue,
} from "../../components/ui/select";
import { Switch } from "../../components/ui/switch";
import { updateClientSettings, useClientSettings } from "../hooks/useSettings";
import {
  HIGH_CONTRAST_VALUE,
  applyAppearanceDom,
  initializeAppearance,
  setReducedMotion,
  useReducedMotion,
} from "../hooks/useAppearancePrefs";
import { useTheme, type ThemeMode } from "../hooks/useTheme";
import { FallbackToastProviders } from "./V1AppRootOverlay";

const THEME_OPTIONS: ReadonlyArray<{
  readonly value: ThemeMode;
  readonly label: string;
  readonly description: string;
}> = [
  { value: "system", label: "System", description: "Matches your OS appearance" },
  { value: "light", label: "Light", description: "Bright paper canvas" },
  { value: "dark", label: "Dark", description: "Low-glare dark canvas" },
];

const CHAT_WIDTH_LABELS: Readonly<Record<ChatWidth, string>> = {
  comfortable: "Comfortable",
  wide: "Wide",
  full: "Full",
};

const DIFF_COLOR_LABELS: Readonly<Record<ClientSettings["diffColorScheme"], string>> = {
  "red-green": "Red / Green",
  "blue-orange": "Blue / Orange",
};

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

export function AppearanceSettingsScreen() {
  const { theme, resolvedTheme, systemDark, setTheme } = useTheme();
  const settings = useClientSettings();
  const reducedMotion = useReducedMotion();
  const [storageWarning, setStorageWarning] = useState<string | null>(null);

  // Ensure live DOM variables stay synchronized even when rendered in isolation (e.g. tests).
  useEffect(() => {
    initializeAppearance();
  }, []);

  const highContrast = settings.appearanceContrast > DEFAULT_APPEARANCE_CONTRAST;

  const handleSelectTheme = (next: ThemeMode) => {
    const persisted = setTheme(next);
    setStorageWarning(
      persisted
        ? null
        : "Theme applied for this session, but browser storage is unavailable on this device.",
    );
  };

  const handleInterfaceFontStep = (delta: number) => {
    const next = Math.min(
      MAX_INTERFACE_FONT_SIZE,
      Math.max(MIN_INTERFACE_FONT_SIZE, settings.fontSizeInterface + delta),
    );
    if (next === settings.fontSizeInterface) return;
    void updateClientSettings({ fontSizeInterface: next }).then(() => applyAppearanceDom());
  };

  const handleCodeFontStep = (delta: number) => {
    const next = Math.min(
      MAX_CODE_FONT_SIZE,
      Math.max(MIN_CODE_FONT_SIZE, settings.fontSizeCode + delta),
    );
    if (next === settings.fontSizeCode) return;
    void updateClientSettings({ fontSizeCode: next }).then(() => applyAppearanceDom());
  };

  const resolvedDescription =
    theme === "system"
      ? `Following system preference (currently ${resolvedTheme}).`
      : `Using ${resolvedTheme} appearance on this device.`;

  return (
    <FallbackToastProviders>
      <SettingsPageContainer>
        <SettingsSection id="theme" title="Theme">
          <SettingsRow
            id="theme-mode"
            title="Color mode"
            description="Choose whether GOAT follows your operating system or stays in light or dark mode."
            status={storageWarning ?? resolvedDescription}
            resetAction={
              theme !== "system" ? (
                <SettingResetButton
                  label="color mode"
                  onClick={() => handleSelectTheme("system")}
                />
              ) : null
            }
          >
            <div
              role="radiogroup"
              aria-label="Theme mode"
              className="grid grid-cols-1 gap-3 pt-3 pb-2 sm:grid-cols-3"
            >
              {THEME_OPTIONS.map((option) => {
                const selected = theme === option.value;
                const badge =
                  option.value === "system" ? (systemDark ? "Dark" : "Light") : null;
                return (
                  <button
                    key={option.value}
                    type="button"
                    role="radio"
                    aria-checked={selected}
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
            id="high-contrast"
            title="High contrast"
            description="Increase border and muted-text contrast across light and dark surfaces."
            resetAction={
              highContrast ? (
                <SettingResetButton
                  label="high contrast"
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
                aria-label="High contrast"
              />
            }
          />

          <SettingsRow
            id="diff-color-scheme"
            title="Diff colors"
            description="Color palette used for added and removed lines in inline diffs and the Diff panel."
            resetAction={
              settings.diffColorScheme !== DEFAULT_CLIENT_SETTINGS.diffColorScheme ? (
                <SettingResetButton
                  label="diff colors"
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
                <SelectTrigger size="sm" className="w-full sm:w-44" aria-label="Diff colors">
                  <SelectValue>{DIFF_COLOR_LABELS[settings.diffColorScheme]}</SelectValue>
                </SelectTrigger>
                <SelectPopup align="end" alignItemWithTrigger={false}>
                  {(["red-green", "blue-orange"] as const).map((value) => (
                    <SelectItem key={value} hideIndicator value={value}>
                      {DIFF_COLOR_LABELS[value]}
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
            Native desktop window materials (vibrancy and translucent sidebars) are not active in
            this web slice and await desktop shell wiring.
          </p>
        </SettingsSection>

        <SettingsSection id="interface" title="Interface & Typography">
          <SettingsRow
            id="chat-width"
            title="Reading width"
            description="Maximum column width for thread transcripts and messages."
            resetAction={
              settings.chatWidth !== DEFAULT_CLIENT_SETTINGS.chatWidth ? (
                <SettingResetButton
                  label="reading width"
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
                <SelectTrigger size="sm" className="w-full sm:w-44" aria-label="Reading width">
                  <SelectValue>{CHAT_WIDTH_LABELS[settings.chatWidth]}</SelectValue>
                </SelectTrigger>
                <SelectPopup align="end" alignItemWithTrigger={false}>
                  {(["comfortable", "wide", "full"] as const).map((value) => (
                    <SelectItem key={value} hideIndicator value={value}>
                      {CHAT_WIDTH_LABELS[value]}
                    </SelectItem>
                  ))}
                </SelectPopup>
              </Select>
            }
          />

          <SettingsRow
            id="interface-font-size"
            title="Interface font size"
            description="Scales UI text across timelines, settings, dialogs, and panels."
            resetAction={
              settings.fontSizeInterface !== DEFAULT_INTERFACE_FONT_SIZE ? (
                <SettingResetButton
                  label="interface font size"
                  onClick={() => {
                    void updateClientSettings({
                      fontSizeInterface: DEFAULT_INTERFACE_FONT_SIZE,
                    }).then(() => applyAppearanceDom());
                  }}
                />
              ) : null
            }
            control={
              <div className="flex items-center gap-2">
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  aria-label="Decrease interface font size"
                  disabled={settings.fontSizeInterface <= MIN_INTERFACE_FONT_SIZE}
                  onClick={() => handleInterfaceFontStep(-1)}
                >
                  −
                </Button>
                <output
                  data-testid="interface-font-size-value"
                  className="min-w-12 text-center font-mono text-xs font-medium tabular-nums text-foreground"
                >
                  {settings.fontSizeInterface}px
                </output>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  aria-label="Increase interface font size"
                  disabled={settings.fontSizeInterface >= MAX_INTERFACE_FONT_SIZE}
                  onClick={() => handleInterfaceFontStep(1)}
                >
                  +
                </Button>
              </div>
            }
          />

          <SettingsRow
            id="code-font-size"
            title="Code font size"
            description="Sets the font size for code blocks, diffs, and source previews."
            resetAction={
              settings.fontSizeCode !== DEFAULT_CODE_FONT_SIZE ? (
                <SettingResetButton
                  label="code font size"
                  onClick={() => {
                    void updateClientSettings({
                      fontSizeCode: DEFAULT_CODE_FONT_SIZE,
                    }).then(() => applyAppearanceDom());
                  }}
                />
              ) : null
            }
            control={
              <div className="flex items-center gap-2">
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  aria-label="Decrease code font size"
                  disabled={settings.fontSizeCode <= MIN_CODE_FONT_SIZE}
                  onClick={() => handleCodeFontStep(-1)}
                >
                  −
                </Button>
                <output
                  data-testid="code-font-size-value"
                  className="min-w-12 text-center font-mono text-xs font-medium tabular-nums text-foreground"
                >
                  {settings.fontSizeCode}px
                </output>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  aria-label="Increase code font size"
                  disabled={settings.fontSizeCode >= MAX_CODE_FONT_SIZE}
                  onClick={() => handleCodeFontStep(1)}
                >
                  +
                </Button>
              </div>
            }
          />
        </SettingsSection>

        <SettingsSection id="motion" title="Motion">
          <SettingsRow
            id="reduced-motion"
            title="Reduce motion"
            description="Minimizes animations and transitions across spinners, bot faces, and panels."
            resetAction={
              reducedMotion ? (
                <SettingResetButton
                  label="reduce motion"
                  onClick={() => setReducedMotion(false)}
                />
              ) : null
            }
            control={
              <Switch
                checked={reducedMotion}
                onCheckedChange={(checked) => setReducedMotion(Boolean(checked))}
                aria-label="Reduce motion"
              />
            }
          />
        </SettingsSection>
      </SettingsPageContainer>
    </FallbackToastProviders>
  );
}
