import { beginNewThreadDraft } from "../newThreadDraft.ts";
// Settings > Appearance rows for prompt-driven design and recovery: "Customize with a prompt" (starts a chat with
// the request in the composer), "Recent themes" (host theme history, Restore) and "Reset to default".
import { useState } from "react";

import type { AppearanceThemeSnapshot } from "@goat2/contracts-rs";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { SettingsRow } from "../components/settings/settingsLayout";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { composerDraftKeyForThread, setComposerDraftText } from "../composer/composerDraftStore.ts";
import { currentPalettePort } from "../palette/palettePort.ts";
import { sendAppearanceThemeAction, useAppearancePaletteState } from "../appearanceHostSync.ts";
import { resetAppearanceToDefault } from "./appearanceRecovery.ts";
import { STARTER_MOODS, MAX_APPEARANCE_REQUEST_CHARS, buildAppearancePrompt, type StarterMoodId } from "./appearancePrompt.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { getClientSettings } from "../hooks/useSettings";
import { formatFullTimestamp } from "../timestampFormat.ts";

const MOOD_LABEL_KEYS = {
  warmPaper: "settings.appearance.prompt.chip.warmPaper",
  compactConsole: "settings.appearance.prompt.chip.compactConsole",
  softMinimal: "settings.appearance.prompt.chip.softMinimal",
  nightContrast: "settings.appearance.prompt.chip.nightContrast",
} as const satisfies Record<StarterMoodId, string>;

/**
 * Opens a new chat whose composer holds the customization request. The person still presses Send, so the model,
 * project and runtime mode are theirs to pick. Returns false when no workspace is there to open it.
 */
export function startAppearanceCustomization(request: string): boolean {
  const port = currentPalettePort();
  if (!port || request.trim().length === 0) return false;
  setComposerDraftText(composerDraftKeyForThread(null), buildAppearancePrompt(request));
  beginNewThreadDraft({ intent: "default" });
  port.openNewThread({ intent: "default" });
  return true;
}

export function AppearancePromptRow(props: {
  readonly hostLive: boolean;
  readonly agentThemesEnabled: boolean;
  /** Turns on Agent theme changes; resolves to an error message, or null when it is on. */
  readonly enableAgentThemes: () => Promise<string | null>;
}) {
  const imeForm = useImeSafeFormProps();
  const webT = useWebT();
  const [request, setRequest] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const start = async (text: string) => {
    if (busy || text.trim().length === 0) return;
    setBusy(true);
    setError(null);
    if (!props.agentThemesEnabled) {
      const failed = await props.enableAgentThemes();
      if (failed) {
        setBusy(false);
        setError(webT("settings.appearance.prompt.error", { reason: failed }));
        return;
      }
    }
    const opened = startAppearanceCustomization(text);
    setBusy(false);
    if (!opened) setError(webT("settings.appearance.prompt.error", { reason: webT("settings.appearance.agentThemes.disconnected") }));
  };

  return (
    <SettingsRow
      id="appearance-prompt"
      data-appearance-prompt=""
      title={webT("settings.appearance.prompt.title")}
      description={webT("settings.appearance.prompt.description")}
      status={props.agentThemesEnabled ? null : webT("settings.appearance.prompt.consentNote")}
    >
      <form {...imeForm}
        className="mt-2 flex flex-col gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          void start(request);
        }}
      >
        <div className="flex items-center gap-2">
          <Input
            value={request}
            maxLength={MAX_APPEARANCE_REQUEST_CHARS}
            disabled={!props.hostLive || busy}
            placeholder={webT("settings.appearance.prompt.placeholder")}
            aria-label={webT("settings.appearance.prompt.title")}
            data-appearance-prompt-input=""
            onChange={(event) => setRequest(event.target.value)}
          />
          <Button type="submit" size="default" disabled={!props.hostLive || busy || request.trim().length === 0} data-appearance-prompt-submit="">
            {webT("settings.appearance.prompt.submit")}
          </Button>
        </div>
        <div className="flex flex-wrap gap-1.5" role="group" aria-label={webT("settings.appearance.prompt.title")}>
          {STARTER_MOODS.map((mood) => (
            <Button
              key={mood.id}
              type="button"
              variant="outline"
              size="compact"
              disabled={!props.hostLive || busy}
              data-appearance-mood={mood.id}
              onClick={() => void start(mood.brief)}
            >
              {webT(MOOD_LABEL_KEYS[mood.id])}
            </Button>
          ))}
        </div>
        {error ? (
          <div role="alert" data-appearance-prompt-error="" className="text-xs text-destructive">
            {error}
          </div>
        ) : null}
      </form>
    </SettingsRow>
  );
}

function snapshotName(
  snapshot: AppearanceThemeSnapshot,
  labelFor: (id: string) => string | undefined,
  webT: ReturnType<typeof useWebT>,
): string {
  const base = snapshot.environmentTheme?.id === snapshot.themeId && snapshot.environmentTheme
    ? snapshot.environmentTheme.label
    : snapshot.themeId
      ? (labelFor(snapshot.themeId) ?? snapshot.themeId)
      : webT("settings.appearance.history.defaultLook");
  return snapshot.layout ? webT("settings.appearance.history.withLayout", { name: base }) : base;
}

export function AppearanceHistoryRows(props: { readonly labelFor: (paletteId: string) => string | undefined }) {
  const webT = useWebT();
  const locale = useWebLocale();
  const { themeHistory, reviewSupported } = useAppearancePaletteState();
  const [busy, setBusy] = useState(false);
  const run = (work: () => Promise<unknown>) => {
    setBusy(true);
    void work().finally(() => setBusy(false));
  };
  return (
    <>
      <SettingsRow
        id="appearance-history"
        data-appearance-history=""
        title={webT("settings.appearance.history.title")}
        description={webT("settings.appearance.history.description")}
        status={!reviewSupported ? webT("settings.appearance.history.unsupported") : themeHistory.length === 0 ? webT("settings.appearance.history.empty") : null}
      >
        {reviewSupported && themeHistory.length > 0 ? (
          <ul className="mt-2 flex flex-col divide-y divide-border rounded-md border border-border">
            {themeHistory.map((snapshot) => (
              <li key={snapshot.id} data-appearance-snapshot={snapshot.id} className="flex items-center justify-between gap-2 px-2.5 py-1.5 text-sm">
                <span className="min-w-0 truncate">{snapshotName(snapshot, props.labelFor, webT)}</span>
                <span className="flex shrink-0 items-center gap-2">
                  <time className="text-xs text-muted-foreground" dateTime={snapshot.savedAt}>
                    {formatFullTimestamp(snapshot.savedAt, getClientSettings().timestampFormat, locale)}
                  </time>
                  <Button
                    type="button"
                    variant="ghost"
                    size="compact"
                    disabled={busy}
                    onClick={() => run(() => sendAppearanceThemeAction({ kind: "restore", snapshotId: snapshot.id }))}
                  >
                    {webT("settings.appearance.history.restore")}
                  </Button>
                </span>
              </li>
            ))}
          </ul>
        ) : null}
      </SettingsRow>
      <SettingsRow
        id="appearance-reset"
        data-appearance-reset=""
        title={webT("settings.appearance.reset.title")}
        description={webT("settings.appearance.reset.description")}
        control={
          <Button type="button" variant="outline" size="compact" disabled={busy} data-appearance-reset-button="" onClick={() => run(resetAppearanceToDefault)}>
            {webT("settings.appearance.reset.button")}
          </Button>
        }
      />
    </>
  );
}
