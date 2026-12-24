// Live Voice BYOK API Keys & Modular Hearing/Speaking Settings card (Issue #6614).
// Follows DESIGN.md Recessed Precision (INV-01..10, PHIL-01..07):
// - Uncontrolled password refs scrubbed on unmount/submit/Escape (zero raw keys in React state)
// - Neutral monochrome controls, masked status pills only, semantic tokens only.
import { useRef, useState, type CSSProperties, type FormEvent, type KeyboardEvent, type ReactNode } from "react";
import type {
  LiveVoiceByokProvider,
  LiveVoiceHearingProvider,
  LiveVoiceProviderStatus,
  LiveVoiceSettings,
  LiveVoiceSpeakingProvider,
  LiveVoiceVoiceOption,
} from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import {
  fetchLiveVoiceProviderVoices,
  refreshLiveVoiceByokConfig,
  removeLiveVoiceProviderKey,
  saveLiveVoiceProviderKey,
  updateLiveVoiceHostSettings,
  useLiveVoiceByokConfig,
  type LiveVoiceByokStoreState,
} from "../voice/liveVoiceByokApi.ts";
import { speakModularLiveTts } from "../voice/liveVoiceTts.ts";
import { InlineConfirmBar, focusAfterConfirm } from "./CertTrustSettingsCard.tsx";
import {
  CARD_STYLE,
  CardHeader,
  disabledStyle,
  INPUT_STYLE,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SELECT_STYLE,
  SettingRow,
  StatusPill,
} from "./projects/styles.tsx";

const PROVIDER_TRAY_STYLE: CSSProperties = {
  display: "flex",
  flexDirection: "column",
};

const PROVIDER_ROW_STYLE: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 10,
  padding: "12px 0",
};

const PROVIDER_HEADER_ROW: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 12,
  flexWrap: "wrap",
};

const PROVIDER_ACTIONS_ROW: CSSProperties = {
  display: "flex",
  alignItems: "center",
  gap: 8,
  flexWrap: "wrap",
};

const KEY_FORM_ROW: CSSProperties = {
  display: "flex",
  alignItems: "center",
  gap: 8,
  flexWrap: "wrap",
};

const ERROR_TEXT: CSSProperties = {
  ...text(12, "var(--signal-danger, var(--goat2-danger))"),
};

function isHearingProvider(value: string): value is LiveVoiceHearingProvider {
  return (
    value === "local" ||
    value === "elevenlabs" ||
    value === "openai" ||
    value === "gemini" ||
    value === "xai"
  );
}

function isSpeakingProvider(value: string): value is LiveVoiceSpeakingProvider {
  return (
    value === "auto" ||
    value === "device" ||
    value === "elevenlabs" ||
    value === "openai" ||
    value === "gemini" ||
    value === "xai"
  );
}

/** Whether LiveVoiceByokCard renders anything: not offline, and it has a config or is reading the first one. */
export function isLiveVoiceByokCardVisible(state: LiveVoiceByokStoreState): boolean {
  if (state.phase === "loaded" || state.phase === "loading") return true;
  return state.phase === "error" && state.previous !== null;
}

function ProviderKeyRow({
  entry,
  first,
  selectedVoice,
  extraVoices,
  busy,
  confirmingRemove,
  onConfirmingRemoveChange,
  onVoiceChange,
  onRefreshVoices,
  onSaveKey,
  onRemoveKey,
}: {
  readonly entry: LiveVoiceProviderStatus;
  readonly first: boolean;
  readonly selectedVoice: string;
  readonly extraVoices: readonly LiveVoiceVoiceOption[] | undefined;
  readonly busy: boolean;
  readonly confirmingRemove: boolean;
  readonly onConfirmingRemoveChange: (open: boolean) => void;
  readonly onVoiceChange: (provider: LiveVoiceByokProvider, voiceId: string) => void;
  readonly onRefreshVoices: (provider: LiveVoiceByokProvider) => void;
  readonly onSaveKey: (provider: LiveVoiceByokProvider, apiKey: string) => Promise<void>;
  readonly onRemoveKey: (provider: LiveVoiceByokProvider) => Promise<void>;
}) {
  const webT = useWebT();
  const [editing, setEditing] = useState(false);
  const [rowError, setRowError] = useState<string | null>(null);
  const [removeError, setRemoveError] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const removeButtonRef = useRef<HTMLButtonElement | null>(null);
  const rowRef = useRef<HTMLDivElement | null>(null);
  const labelRef = useRef<HTMLSpanElement | null>(null);

  const scrubInput = () => {
    if (inputRef.current) {
      inputRef.current.value = "";
    }
  };

  const handleSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const raw = inputRef.current?.value.trim() ?? "";
    if (!raw) {
      setRowError(webT("settings.voice.byok.keyEmptyError"));
      return;
    }
    setRowError(null);
    try {
      await onSaveKey(entry.provider, raw);
      scrubInput();
      setEditing(false);
    } catch (err: unknown) {
      scrubInput();
      setRowError(err instanceof Error ? err.message : webT("settings.voice.byok.saveFailed"));
    }
  };

  const formProps = useImeSafeFormProps();

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      scrubInput();
      setRowError(null);
      setEditing(false);
    }
  };

  const voices = extraVoices && extraVoices.length > 0 ? extraVoices : entry.voices;
  const activeVoice =
    voices.some((v) => v.id === selectedVoice) ? selectedVoice : entry.defaultVoice;

  const statusTone = entry.ready ? "ready" : "muted";
  const statusLabel =
    entry.keySource === "vault"
      ? webT("settings.voice.byok.statusVault")
      : entry.keySource === "env"
        ? webT("settings.voice.byok.statusEnv")
        : webT("settings.voice.byok.statusNotSet");

  const capabilitiesLabel = entry.supportsRealtime
    ? webT("settings.voice.byok.capsRealtimeModular")
    : webT("settings.voice.byok.capsModular");

  return (
    <div
      ref={rowRef}
      data-voice-byok-provider={entry.provider}
      style={{
        ...PROVIDER_ROW_STYLE,
        ...(first ? {} : { borderTop: `1px solid ${LINE}` }),
      }}
    >
      <div style={PROVIDER_HEADER_ROW}>
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <span ref={labelRef} tabIndex={-1} style={{ ...text(13, INK, 600), outline: "none" }}>
              {entry.label}
            </span>
            <StatusPill label={statusLabel} tone={statusTone} dot={entry.ready} />
          </div>
          <span style={text(12, FAINT)}>{capabilitiesLabel}</span>
        </div>

        <div style={PROVIDER_ACTIONS_ROW}>
          <select
            aria-label={webT("settings.voice.byok.voiceAriaLabel", { provider: entry.label })}
            data-voice-byok-voice={entry.provider}
            disabled={busy}
            value={activeVoice}
            onChange={(event) => onVoiceChange(entry.provider, event.target.value)}
            style={{ ...SELECT_STYLE, minWidth: 136 }}
          >
            {voices.map((voice) => (
              <option key={voice.id} value={voice.id}>
                {voice.name}
              </option>
            ))}
          </select>

          {entry.ready ? (
            <button
              type="button"
              data-voice-byok-test={entry.provider}
              disabled={busy}
              onClick={() => {
                setRowError(null);
                void speakModularLiveTts(webT("settings.voice.byok.testPhrase"), {
                  provider: entry.provider,
                  voice: activeVoice,
                  ignoreCallMute: true,
                }).then((played) => {
                  if (!played) {
                    setRowError(webT("settings.voice.byok.testFailed"));
                  }
                });
              }}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
            >
              {webT("settings.voice.byok.testVoice")}
            </button>
          ) : null}

          {entry.provider === "elevenlabs" && entry.ready ? (
            <button
              type="button"
              data-voice-byok-refresh-voices={entry.provider}
              disabled={busy}
              onClick={() => onRefreshVoices(entry.provider)}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
            >
              {webT("settings.voice.byok.refreshVoices")}
            </button>
          ) : null}

          {!editing ? (
            <button
              type="button"
              data-voice-byok-edit={entry.provider}
              disabled={busy}
              onClick={() => {
                setRowError(null);
                onConfirmingRemoveChange(false);
                setEditing(true);
              }}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
            >
              {entry.hasStoredKey
                ? webT("settings.voice.byok.replaceKey")
                : webT("settings.voice.byok.addKey")}
            </button>
          ) : null}

          {entry.hasStoredKey && !editing ? (
            <button
              ref={removeButtonRef}
              type="button"
              data-voice-byok-remove={entry.provider}
              disabled={busy}
              onClick={() => {
                setRowError(null);
                setRemoveError(null);
                onConfirmingRemoveChange(!confirmingRemove);
              }}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
            >
              {webT("settings.voice.byok.removeKey")}
            </button>
          ) : null}
        </div>
      </div>

      {confirmingRemove && entry.hasStoredKey && !editing ? (
        <InlineConfirmBar
          prompt={webT("settings.voice.byok.removeConfirmPrompt", { provider: entry.label })}
          confirmLabel={webT("settings.voice.byok.removeConfirm")}
          cancelLabel={webT("settings.voice.byok.cancel")}
          busy={busy}
          error={removeError}
          onCancel={() => {
            onConfirmingRemoveChange(false);
            removeButtonRef.current?.focus();
          }}
          onConfirm={() => {
            setRemoveError(null);
            void onRemoveKey(entry.provider).then(
              () => {
                onConfirmingRemoveChange(false);
                focusAfterConfirm(labelRef.current, rowRef.current);
              },
              (err: unknown) => {
                setRemoveError(err instanceof Error ? err.message : webT("settings.voice.byok.removeFailed"));
              },
            );
          }}
        />
      ) : null}

      {editing ? (
        <form
          {...formProps}
          onSubmit={(event: FormEvent<HTMLFormElement>) => {
            void handleSubmit(event);
          }}
          style={KEY_FORM_ROW}
        >
          <input
            ref={inputRef}
            type="password"
            autoComplete="off"
            spellCheck={false}
            data-voice-byok-input={entry.provider}
            aria-label={webT("settings.voice.byok.keyInputAriaLabel", { provider: entry.label })}
            placeholder={webT("settings.voice.byok.keyPlaceholder", { provider: entry.label })}
            onKeyDown={handleKeyDown}
            style={{ ...INPUT_STYLE, flex: "1 1 220px", minWidth: 180 }}
          />
          <button
            type="submit"
            data-voice-byok-save={entry.provider}
            disabled={busy}
            style={{ ...PRIMARY_BUTTON, ...disabledStyle(busy) }}
          >
            {webT("settings.voice.byok.saveKey")}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              scrubInput();
              setRowError(null);
              setEditing(false);
            }}
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
          >
            {webT("settings.voice.byok.cancel")}
          </button>
        </form>
      ) : null}

      {rowError ? (
        <span role="alert" style={ERROR_TEXT}>
          <HostErrorText message={rowError} />
        </span>
      ) : null}
    </div>
  );
}

/** The provider rows' tray, which holds the one provider whose key removal is being confirmed. */
function SingleConfirm({
  children,
}: {
  readonly children: (
    confirming: LiveVoiceByokProvider | null,
    setConfirming: (provider: LiveVoiceByokProvider | null) => void,
  ) => ReactNode;
}) {
  const [confirming, setConfirming] = useState<LiveVoiceByokProvider | null>(null);
  return <div style={PROVIDER_TRAY_STYLE}>{children(confirming, setConfirming)}</div>;
}

export function LiveVoiceByokCard() {
  const webT = useWebT();
  const state = useLiveVoiceByokConfig();
  const [busy, setBusy] = useState(false);
  const [cardError, setCardError] = useState<string | null>(null);
  const [liveVoices, setLiveVoices] = useState<
    Partial<Record<LiveVoiceByokProvider, readonly LiveVoiceVoiceOption[]>>
  >({});

  const config =
    state.phase === "loaded"
      ? state.config
      : state.phase === "loading" || state.phase === "error"
        ? state.previous
        : null;

  if (!isLiveVoiceByokCardVisible(state)) return null;

  const settings: LiveVoiceSettings = config?.settings ?? {
    hearingProvider: "local",
    speakingProvider: "auto",
    voices: {},
    models: {},
  };
  const providers = config?.providers ?? [];

  const isProviderReady = (slug: LiveVoiceByokProvider) =>
    providers.some((p) => p.provider === slug && p.ready);

  const commitSettings = async (next: LiveVoiceSettings) => {
    setBusy(true);
    setCardError(null);
    try {
      await updateLiveVoiceHostSettings(next);
      setBusy(false);
    } catch (err: unknown) {
      setBusy(false);
      setCardError(err instanceof Error ? err.message : webT("settings.voice.byok.saveFailed"));
    }
  };

  const handleSaveKey = async (provider: LiveVoiceByokProvider, apiKey: string) => {
    setBusy(true);
    setCardError(null);
    try {
      await saveLiveVoiceProviderKey(provider, apiKey);
      setBusy(false);
    } catch (err: unknown) {
      setBusy(false);
      throw err;
    }
  };

  const handleRemoveKey = async (provider: LiveVoiceByokProvider) => {
    setBusy(true);
    setCardError(null);
    try {
      await removeLiveVoiceProviderKey(provider);
      setBusy(false);
    } catch (err: unknown) {
      setBusy(false);
      throw err;
    }
  };

  const handleRefreshVoices = async (provider: LiveVoiceByokProvider) => {
    setBusy(true);
    setCardError(null);
    try {
      const fetched = await fetchLiveVoiceProviderVoices(provider);
      if (fetched.length > 0) {
        setLiveVoices((prev) => ({ ...prev, [provider]: fetched }));
      }
      setBusy(false);
    } catch (err: unknown) {
      setBusy(false);
      setCardError(err instanceof Error ? err.message : webT("settings.voice.byok.saveFailed"));
    }
  };

  return (
    <section
      aria-label={webT("settings.voice.byok.title")}
      data-voice-live-byok-card=""
      tabIndex={-1}
      style={CARD_STYLE}
    >
      <CardHeader
        title={webT("settings.voice.byok.title")}
        description={webT("settings.voice.byok.subtitle")}
        action={
          <button
            type="button"
            data-voice-byok-refresh=""
            disabled={busy || state.phase === "loading"}
            onClick={() => void refreshLiveVoiceByokConfig()}
            style={{
              ...SECONDARY_BUTTON,
              ...disabledStyle(busy || state.phase === "loading"),
            }}
          >
            {state.phase === "loading"
              ? webT("settings.voice.refreshing")
              : webT("settings.voice.refresh")}
          </button>
        }
      />

      <SettingRow
        first
        label={webT("settings.voice.byok.hearingLabel")}
        description={webT("settings.voice.byok.hearingDescription")}
      >
        <select
          aria-label={webT("settings.voice.byok.hearingLabel")}
          data-voice-live-hearing-select=""
          disabled={busy || config === null}
          value={settings.hearingProvider}
          onChange={(event) => {
            if (isHearingProvider(event.target.value)) {
              void commitSettings({ ...settings, hearingProvider: event.target.value });
            }
          }}
          style={SELECT_STYLE}
        >
          <option value="local">{webT("settings.voice.byok.providerLocal")}</option>
          <option value="elevenlabs" disabled={!isProviderReady("elevenlabs")}>
            {webT("settings.voice.byok.providerElevenlabsStt")}
          </option>
          <option value="openai" disabled={!isProviderReady("openai")}>
            {webT("settings.voice.byok.providerOpenai")}
          </option>
          <option value="gemini" disabled={!isProviderReady("gemini")}>
            {webT("settings.voice.byok.providerGemini")}
          </option>
          <option value="xai" disabled={!isProviderReady("xai")}>
            {webT("settings.voice.byok.providerXai")}
          </option>
        </select>
      </SettingRow>

      <SettingRow
        label={webT("settings.voice.byok.speakingLabel")}
        description={webT("settings.voice.byok.speakingDescription")}
      >
        <select
          aria-label={webT("settings.voice.byok.speakingLabel")}
          data-voice-live-speaking-select=""
          disabled={busy || config === null}
          value={settings.speakingProvider}
          onChange={(event) => {
            if (isSpeakingProvider(event.target.value)) {
              void commitSettings({ ...settings, speakingProvider: event.target.value });
            }
          }}
          style={SELECT_STYLE}
        >
          <option value="auto">{webT("settings.voice.byok.speakingAuto")}</option>
          <option value="device">{webT("settings.voice.byok.speakingDevice")}</option>
          <option value="elevenlabs" disabled={!isProviderReady("elevenlabs")}>
            {webT("settings.voice.byok.providerElevenlabsTts")}
          </option>
          <option value="openai" disabled={!isProviderReady("openai")}>
            {webT("settings.voice.byok.providerOpenai")}
          </option>
          <option value="gemini" disabled={!isProviderReady("gemini")}>
            {webT("settings.voice.byok.providerGemini")}
          </option>
          <option value="xai" disabled={!isProviderReady("xai")}>
            {webT("settings.voice.byok.providerXai")}
          </option>
        </select>
      </SettingRow>

      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
        <span style={text(12, MUTED, 500)}>{webT("settings.voice.byok.keysHeading")}</span>
        {/* Mounted with the config: another host's config never inherits an open confirmation. */}
        {config ? (
          <SingleConfirm>
            {(confirmingRemove, setConfirmingRemove) => providers.map((entry, idx) => (
              <ProviderKeyRow
                key={entry.provider}
                entry={entry}
                first={idx === 0}
                selectedVoice={settings.voices[entry.provider] ?? entry.defaultVoice}
                extraVoices={liveVoices[entry.provider]}
                busy={busy}
                confirmingRemove={confirmingRemove === entry.provider}
                onConfirmingRemoveChange={(open) => setConfirmingRemove(open ? entry.provider : null)}
                onVoiceChange={(provider, voiceId) => {
                  void commitSettings({
                    ...settings,
                    voices: { ...settings.voices, [provider]: voiceId },
                  });
                }}
                onRefreshVoices={(provider) => {
                  void handleRefreshVoices(provider);
                }}
                onSaveKey={handleSaveKey}
                onRemoveKey={handleRemoveKey}
              />
            ))}
          </SingleConfirm>
        ) : null}
      </div>

      {cardError ? (
        <span role="alert" style={ERROR_TEXT}>
          <HostErrorText message={cardError} />
        </span>
      ) : null}
    </section>
  );
}
