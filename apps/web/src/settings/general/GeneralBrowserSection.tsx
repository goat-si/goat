// Settings › General: live client-local Links & browser preferences.
import { useState } from "react";
import {
  DEFAULT_GENERAL_CLIENT_SETTINGS,
  isValidBrowserSearchUrlTemplate,
  updateGeneralClientSettings,
  useGeneralClientSettings,
  V1SettingResetButton,
  V1SettingsInput,
  V1SettingsRow,
  V1SettingsSection,
  V1SettingsSelect,
  V1SettingsSwitch,
  type GeneralClientSettings,
} from "@v1/surfaces/settings";
import { isImeComposingEvent } from "../../ui-state/ime.ts";

const BROWSER_LINK_TARGET_OPTIONS: ReadonlyArray<{
  readonly value: GeneralClientSettings["browserLinkTarget"];
  readonly label: string;
}> = [
  { value: "system", label: "System browser" },
  { value: "app", label: "Built-in browser" },
];

const BROWSER_SEARCH_ENGINE_OPTIONS: ReadonlyArray<{
  readonly value: GeneralClientSettings["browserSearchEngine"];
  readonly label: string;
}> = [
  { value: "duckduckgo", label: "DuckDuckGo" },
  { value: "google", label: "Google" },
  { value: "bing", label: "Bing" },
  { value: "brave", label: "Brave" },
  { value: "kagi", label: "Kagi" },
  { value: "ecosia", label: "Ecosia" },
  { value: "custom", label: "Custom URL" },
];

const BROWSER_ZOOM_LEVELS: ReadonlyArray<number> = [
  0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0,
];

const BROWSER_ZOOM_OPTIONS: ReadonlyArray<{ readonly value: string; readonly label: string }> =
  BROWSER_ZOOM_LEVELS.map((zoom) => ({
    value: String(zoom),
    label: `${Math.round(zoom * 100)}%`,
  }));

const BROWSER_APPEARANCE_OPTIONS: ReadonlyArray<{
  readonly value: GeneralClientSettings["browserDefaultAppearance"];
  readonly label: string;
}> = [
  { value: "system", label: "System" },
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
];

const BROWSER_RECORDING_FPS_OPTIONS: ReadonlyArray<{
  readonly value: "30" | "60";
  readonly label: string;
}> = [
  { value: "30", label: "30 fps" },
  { value: "60", label: "60 fps" },
];

const INVALID_CUSTOM_SEARCH_URL_MESSAGE =
  "Use an http:// or https:// URL containing %s for the search query.";

export function GeneralBrowserSection() {
  const settings = useGeneralClientSettings();
  const savedCustomUrl = settings.browserCustomSearchUrl;

  const [customUrlDraft, setCustomUrlDraft] = useState(savedCustomUrl);
  const [customUrlSource, setCustomUrlSource] = useState(savedCustomUrl);
  const [customUrlError, setCustomUrlError] = useState<string | null>(null);

  if (customUrlSource !== savedCustomUrl) {
    setCustomUrlSource(savedCustomUrl);
    setCustomUrlDraft(savedCustomUrl);
    setCustomUrlError(null);
  }

  const commitCustomSearchUrl = (
    raw: string,
    options?: { readonly normalizeDraft?: boolean },
  ) => {
    const trimmed = raw.trim();
    if (trimmed.length === 0) {
      setCustomUrlError(null);
      if (options?.normalizeDraft && raw !== "") {
        setCustomUrlDraft("");
      }
      if (savedCustomUrl !== "") {
        setCustomUrlSource("");
        void updateGeneralClientSettings({ browserCustomSearchUrl: "" });
      }
      return;
    }

    if (!isValidBrowserSearchUrlTemplate(trimmed)) {
      setCustomUrlError(INVALID_CUSTOM_SEARCH_URL_MESSAGE);
      return;
    }

    setCustomUrlError(null);
    if (options?.normalizeDraft && raw !== trimmed) {
      setCustomUrlDraft(trimmed);
    }
    if (trimmed !== savedCustomUrl) {
      setCustomUrlSource(trimmed);
      void updateGeneralClientSettings({ browserCustomSearchUrl: trimmed });
    }
  };

  const searchEngineModified =
    settings.browserSearchEngine !== DEFAULT_GENERAL_CLIENT_SETTINGS.browserSearchEngine ||
    settings.browserCustomSearchUrl !== DEFAULT_GENERAL_CLIENT_SETTINGS.browserCustomSearchUrl;

  return (
    <V1SettingsSection id="links-and-browser" title="Links & browser">
      <V1SettingsRow
        id="browser-link-target"
        title="Open links in"
        description="Choose whether links in chat and terminal open in your system browser or GOAT's built-in browser."
        resetAction={
          settings.browserLinkTarget !== DEFAULT_GENERAL_CLIENT_SETTINGS.browserLinkTarget ? (
            <V1SettingResetButton
              label="open links in"
              onClick={() => {
                void updateGeneralClientSettings({
                  browserLinkTarget: DEFAULT_GENERAL_CLIENT_SETTINGS.browserLinkTarget,
                });
              }}
            />
          ) : null
        }
        control={
          <V1SettingsSelect
            value={settings.browserLinkTarget}
            options={BROWSER_LINK_TARGET_OPTIONS}
            ariaLabel="Open links in"
            onValueChange={(next) => {
              const match = BROWSER_LINK_TARGET_OPTIONS.find((option) => option.value === next);
              if (match) {
                void updateGeneralClientSettings({ browserLinkTarget: match.value });
              }
            }}
          />
        }
      />

      <V1SettingsRow
        id="browser-search-engine"
        title="Address bar search engine"
        description="Search provider used when typing a query instead of a URL in the built-in browser address bar."
        resetAction={
          searchEngineModified ? (
            <span onMouseDown={(event) => event.preventDefault()}>
              <V1SettingResetButton
                label="address bar search engine"
                onClick={() => {
                  const defaultUrl = DEFAULT_GENERAL_CLIENT_SETTINGS.browserCustomSearchUrl;
                  setCustomUrlSource(defaultUrl);
                  setCustomUrlDraft(defaultUrl);
                  setCustomUrlError(null);
                  void updateGeneralClientSettings({
                    browserSearchEngine: DEFAULT_GENERAL_CLIENT_SETTINGS.browserSearchEngine,
                    browserCustomSearchUrl: defaultUrl,
                  });
                }}
              />
            </span>
          ) : null
        }
        control={
          <V1SettingsSelect
            value={settings.browserSearchEngine}
            options={BROWSER_SEARCH_ENGINE_OPTIONS}
            ariaLabel="Address bar search engine"
            onValueChange={(next) => {
              const match = BROWSER_SEARCH_ENGINE_OPTIONS.find((option) => option.value === next);
              if (match) {
                if (match.value !== "custom") {
                  setCustomUrlError(null);
                }
                void updateGeneralClientSettings({ browserSearchEngine: match.value });
              }
            }}
          />
        }
      >
        {settings.browserSearchEngine === "custom" ? (
          <div className="mt-3 max-w-xl pb-3">
            <V1SettingsInput
              value={customUrlDraft}
              ariaLabel="Custom search URL template"
              placeholder="https://example.com/search?q=%s"
              onChange={(value) => {
                setCustomUrlDraft(value);
                const trimmed = value.trim();
                if (trimmed.length === 0 || isValidBrowserSearchUrlTemplate(trimmed)) {
                  commitCustomSearchUrl(value);
                }
              }}
              onBlur={(value) => {
                commitCustomSearchUrl(value, { normalizeDraft: true });
              }}
              onKeyDown={(event) => {
                if (event.key !== "Enter" || isImeComposingEvent(event)) return;
                event.preventDefault();
                commitCustomSearchUrl(event.currentTarget.value, { normalizeDraft: true });
              }}
            />
            {customUrlError ? (
              <p role="alert" className="mt-1.5 text-xs text-destructive-foreground">
                {customUrlError}
              </p>
            ) : (
              <p className="mt-1.5 text-xs text-muted-foreground">
                Include %s where the search query goes. Leave blank to fall back to DuckDuckGo.
              </p>
            )}
          </div>
        ) : null}
      </V1SettingsRow>

      <V1SettingsRow
        id="browser-default-zoom"
        title="Default browser zoom"
        description="Initial zoom level for newly opened built-in browser tabs."
        resetAction={
          settings.browserDefaultZoomFactor !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.browserDefaultZoomFactor ? (
            <V1SettingResetButton
              label="default browser zoom"
              onClick={() => {
                void updateGeneralClientSettings({
                  browserDefaultZoomFactor:
                    DEFAULT_GENERAL_CLIENT_SETTINGS.browserDefaultZoomFactor,
                });
              }}
            />
          ) : null
        }
        control={
          <V1SettingsSelect
            value={String(settings.browserDefaultZoomFactor)}
            options={BROWSER_ZOOM_OPTIONS}
            ariaLabel="Default browser zoom"
            onValueChange={(next) => {
              const parsed = Number(next);
              if (BROWSER_ZOOM_LEVELS.includes(parsed)) {
                void updateGeneralClientSettings({ browserDefaultZoomFactor: parsed });
              }
            }}
          />
        }
      />

      <V1SettingsRow
        id="browser-default-appearance"
        title="Default browser appearance"
        description="Preferred color scheme requested by new built-in browser tabs."
        resetAction={
          settings.browserDefaultAppearance !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.browserDefaultAppearance ? (
            <V1SettingResetButton
              label="default browser appearance"
              onClick={() => {
                void updateGeneralClientSettings({
                  browserDefaultAppearance:
                    DEFAULT_GENERAL_CLIENT_SETTINGS.browserDefaultAppearance,
                });
              }}
            />
          ) : null
        }
        control={
          <V1SettingsSelect
            value={settings.browserDefaultAppearance}
            options={BROWSER_APPEARANCE_OPTIONS}
            ariaLabel="Default browser appearance"
            onValueChange={(next) => {
              const match = BROWSER_APPEARANCE_OPTIONS.find((option) => option.value === next);
              if (match) {
                void updateGeneralClientSettings({ browserDefaultAppearance: match.value });
              }
            }}
          />
        }
      />

      <V1SettingsRow
        id="browser-recording-fps"
        title="Browser recording frame rate"
        description="Capture frame rate when recording the built-in browser."
        resetAction={
          settings.browserRecordingFrameRate !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.browserRecordingFrameRate ? (
            <V1SettingResetButton
              label="browser recording frame rate"
              onClick={() => {
                void updateGeneralClientSettings({
                  browserRecordingFrameRate:
                    DEFAULT_GENERAL_CLIENT_SETTINGS.browserRecordingFrameRate,
                });
              }}
            />
          ) : null
        }
        control={
          <V1SettingsSelect
            value={String(settings.browserRecordingFrameRate)}
            options={BROWSER_RECORDING_FPS_OPTIONS}
            ariaLabel="Browser recording frame rate"
            onValueChange={(next) => {
              void updateGeneralClientSettings({
                browserRecordingFrameRate: next === "60" ? 60 : 30,
              });
            }}
          />
        }
      />

      <V1SettingsRow
        id="browser-recording-keys"
        title="Show key presses in recordings"
        description="Display keyboard overlays while recording the built-in browser."
        resetAction={
          settings.browserRecordingShowKeyPresses !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.browserRecordingShowKeyPresses ? (
            <V1SettingResetButton
              label="show key presses in recordings"
              onClick={() => {
                void updateGeneralClientSettings({
                  browserRecordingShowKeyPresses:
                    DEFAULT_GENERAL_CLIENT_SETTINGS.browserRecordingShowKeyPresses,
                });
              }}
            />
          ) : null
        }
        control={
          <V1SettingsSwitch
            checked={settings.browserRecordingShowKeyPresses}
            ariaLabel="Show key presses in recordings"
            onCheckedChange={(checked) => {
              void updateGeneralClientSettings({ browserRecordingShowKeyPresses: checked });
            }}
          />
        }
      />

      <V1SettingsRow
        id="browser-recording-mouse"
        title="Show mouse clicks in recordings"
        description="Highlight pointer clicks while recording the built-in browser."
        resetAction={
          settings.browserRecordingShowMousePresses !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.browserRecordingShowMousePresses ? (
            <V1SettingResetButton
              label="show mouse clicks in recordings"
              onClick={() => {
                void updateGeneralClientSettings({
                  browserRecordingShowMousePresses:
                    DEFAULT_GENERAL_CLIENT_SETTINGS.browserRecordingShowMousePresses,
                });
              }}
            />
          ) : null
        }
        control={
          <V1SettingsSwitch
            checked={settings.browserRecordingShowMousePresses}
            ariaLabel="Show mouse clicks in recordings"
            onCheckedChange={(checked) => {
              void updateGeneralClientSettings({ browserRecordingShowMousePresses: checked });
            }}
          />
        }
      />
    </V1SettingsSection>
  );
}
