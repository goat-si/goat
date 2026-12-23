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
} from "../../surfaces.settings.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { isImeComposingEvent } from "../../ui-state/ime.ts";

type WebTranslate = ReturnType<typeof useWebT>;

function browserLinkTargetOptions(webT: WebTranslate): ReadonlyArray<{
  readonly value: GeneralClientSettings["browserLinkTarget"];
  readonly label: string;
}> {
  return [
    { value: "system", label: webT("settings.general.browser.linkTargetSystem") },
    { value: "app", label: webT("settings.general.browser.linkTargetApp") },
  ];
}

// Search engine names are product names and stay as written.
function browserSearchEngineOptions(webT: WebTranslate): ReadonlyArray<{
  readonly value: GeneralClientSettings["browserSearchEngine"];
  readonly label: string;
}> {
  return [
    { value: "duckduckgo", label: "DuckDuckGo" },
    { value: "google", label: "Google" },
    { value: "bing", label: "Bing" },
    { value: "brave", label: "Brave" },
    { value: "kagi", label: "Kagi" },
    { value: "ecosia", label: "Ecosia" },
    { value: "custom", label: webT("settings.general.browser.searchEngineCustom") },
  ];
}

const BROWSER_ZOOM_LEVELS: ReadonlyArray<number> = [
  0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0,
];

function browserZoomOptions(locale: string): ReadonlyArray<{ readonly value: string; readonly label: string }> {
  const percent = new Intl.NumberFormat(locale, { style: "percent", maximumFractionDigits: 0 });
  return BROWSER_ZOOM_LEVELS.map((zoom) => ({
    value: String(zoom),
    label: percent.format(Math.round(zoom * 100) / 100),
  }));
}

function browserAppearanceOptions(webT: WebTranslate): ReadonlyArray<{
  readonly value: GeneralClientSettings["browserDefaultAppearance"];
  readonly label: string;
}> {
  return [
    { value: "system", label: webT("settings.general.browser.appearanceSystem") },
    { value: "light", label: webT("settings.general.browser.appearanceLight") },
    { value: "dark", label: webT("settings.general.browser.appearanceDark") },
  ];
}

function browserRecordingFpsOptions(webT: WebTranslate): ReadonlyArray<{
  readonly value: "30" | "60";
  readonly label: string;
}> {
  return [
    { value: "30", label: webT("settings.general.browser.fpsOption", { fps: 30 }) },
    { value: "60", label: webT("settings.general.browser.fpsOption", { fps: 60 }) },
  ];
}

export function GeneralBrowserSection() {
  const webT = useWebT();
  const locale = useWebLocale();
  const settings = useGeneralClientSettings();
  const savedCustomUrl = settings.browserCustomSearchUrl;

  const linkTargetOptions = browserLinkTargetOptions(webT);
  const searchEngineOptions = browserSearchEngineOptions(webT);
  const zoomOptions = browserZoomOptions(locale);
  const appearanceOptions = browserAppearanceOptions(webT);
  const recordingFpsOptions = browserRecordingFpsOptions(webT);

  const [customUrlDraft, setCustomUrlDraft] = useState(savedCustomUrl);
  const [customUrlSource, setCustomUrlSource] = useState(savedCustomUrl);
  const [customUrlInvalid, setCustomUrlInvalid] = useState(false);

  if (customUrlSource !== savedCustomUrl) {
    setCustomUrlSource(savedCustomUrl);
    setCustomUrlDraft(savedCustomUrl);
    setCustomUrlInvalid(false);
  }

  const commitCustomSearchUrl = (
    raw: string,
    options?: { readonly normalizeDraft?: boolean },
  ) => {
    const trimmed = raw.trim();
    if (trimmed.length === 0) {
      setCustomUrlInvalid(false);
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
      setCustomUrlInvalid(true);
      return;
    }

    setCustomUrlInvalid(false);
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
    <V1SettingsSection id="links-and-browser" title={webT("settings.general.browser.sectionTitle")}>
      <V1SettingsRow
        id="browser-link-target"
        title={webT("settings.general.browser.linkTargetTitle")}
        description={webT("settings.general.browser.linkTargetDescription")}
        resetAction={
          settings.browserLinkTarget !== DEFAULT_GENERAL_CLIENT_SETTINGS.browserLinkTarget ? (
            <V1SettingResetButton
              label={webT("settings.general.browser.linkTargetResetLabel")}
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
            options={linkTargetOptions}
            ariaLabel={webT("settings.general.browser.linkTargetTitle")}
            onValueChange={(next) => {
              const match = linkTargetOptions.find((option) => option.value === next);
              if (match) {
                void updateGeneralClientSettings({ browserLinkTarget: match.value });
              }
            }}
          />
        }
      />

      <V1SettingsRow
        id="browser-search-engine"
        title={webT("settings.general.browser.searchEngineTitle")}
        description={webT("settings.general.browser.searchEngineDescription")}
        resetAction={
          searchEngineModified ? (
            <span onMouseDown={(event) => event.preventDefault()}>
              <V1SettingResetButton
                label={webT("settings.general.browser.searchEngineResetLabel")}
                onClick={() => {
                  const defaultUrl = DEFAULT_GENERAL_CLIENT_SETTINGS.browserCustomSearchUrl;
                  setCustomUrlSource(defaultUrl);
                  setCustomUrlDraft(defaultUrl);
                  setCustomUrlInvalid(false);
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
            options={searchEngineOptions}
            ariaLabel={webT("settings.general.browser.searchEngineTitle")}
            onValueChange={(next) => {
              const match = searchEngineOptions.find((option) => option.value === next);
              if (match) {
                if (match.value !== "custom") {
                  setCustomUrlInvalid(false);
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
              ariaLabel={webT("settings.general.browser.customUrlAria")}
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
            {customUrlInvalid ? (
              <p role="alert" className="mt-1.5 text-xs text-destructive-foreground">
                {webT("settings.general.browser.customUrlInvalid")}
              </p>
            ) : (
              <p className="mt-1.5 text-xs text-muted-foreground">
                {webT("settings.general.browser.customUrlHint")}
              </p>
            )}
          </div>
        ) : null}
      </V1SettingsRow>

      <V1SettingsRow
        id="browser-default-zoom"
        title={webT("settings.general.browser.zoomTitle")}
        description={webT("settings.general.browser.zoomDescription")}
        resetAction={
          settings.browserDefaultZoomFactor !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.browserDefaultZoomFactor ? (
            <V1SettingResetButton
              label={webT("settings.general.browser.zoomResetLabel")}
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
            options={zoomOptions}
            ariaLabel={webT("settings.general.browser.zoomTitle")}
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
        title={webT("settings.general.browser.appearanceTitle")}
        description={webT("settings.general.browser.appearanceDescription")}
        resetAction={
          settings.browserDefaultAppearance !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.browserDefaultAppearance ? (
            <V1SettingResetButton
              label={webT("settings.general.browser.appearanceResetLabel")}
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
            options={appearanceOptions}
            ariaLabel={webT("settings.general.browser.appearanceTitle")}
            onValueChange={(next) => {
              const match = appearanceOptions.find((option) => option.value === next);
              if (match) {
                void updateGeneralClientSettings({ browserDefaultAppearance: match.value });
              }
            }}
          />
        }
      />

      <V1SettingsRow
        id="browser-recording-fps"
        title={webT("settings.general.browser.fpsTitle")}
        description={webT("settings.general.browser.fpsDescription")}
        resetAction={
          settings.browserRecordingFrameRate !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.browserRecordingFrameRate ? (
            <V1SettingResetButton
              label={webT("settings.general.browser.fpsResetLabel")}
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
            options={recordingFpsOptions}
            ariaLabel={webT("settings.general.browser.fpsTitle")}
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
        title={webT("settings.general.browser.keyPressesTitle")}
        description={webT("settings.general.browser.keyPressesDescription")}
        resetAction={
          settings.browserRecordingShowKeyPresses !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.browserRecordingShowKeyPresses ? (
            <V1SettingResetButton
              label={webT("settings.general.browser.keyPressesResetLabel")}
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
            ariaLabel={webT("settings.general.browser.keyPressesTitle")}
            onCheckedChange={(checked) => {
              void updateGeneralClientSettings({ browserRecordingShowKeyPresses: checked });
            }}
          />
        }
      />

      <V1SettingsRow
        id="browser-recording-mouse"
        title={webT("settings.general.browser.mouseClicksTitle")}
        description={webT("settings.general.browser.mouseClicksDescription")}
        resetAction={
          settings.browserRecordingShowMousePresses !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.browserRecordingShowMousePresses ? (
            <V1SettingResetButton
              label={webT("settings.general.browser.mouseClicksResetLabel")}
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
            ariaLabel={webT("settings.general.browser.mouseClicksTitle")}
            onCheckedChange={(checked) => {
              void updateGeneralClientSettings({ browserRecordingShowMousePresses: checked });
            }}
          />
        }
      />
    </V1SettingsSection>
  );
}
