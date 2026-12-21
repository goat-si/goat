// Mobile Live Voice BYOK Settings section (Issue #6614):
// Configure ElevenLabs, OpenAI, Gemini, and Grok (xAI) API keys (stored strictly in the paired
// host's encrypted secrets vault), Modular Hearing (STT) & Speaking (TTS), and voice pickers.
import type {
  LiveVoiceByokConfigSnapshot,
  LiveVoiceByokProvider,
  LiveVoiceHearingProvider,
  LiveVoiceProviderStatus,
  LiveVoiceSettings,
  LiveVoiceSpeakingProvider,
  LiveVoiceVoiceOption,
} from "@goat2/contracts-rs";
import * as Option from "effect/Option";
import { useCallback, useEffect, useState } from "react";
import { Pressable, TextInput, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { isPenTarget } from "../../connection/penHttpTunnel";
import {
  fetchMobileLiveVoiceProviders,
  fetchMobileLiveVoiceProviderVoices,
  removeMobileLiveVoiceProviderKey,
  saveMobileLiveVoiceProviderKey,
  updateMobileLiveVoiceSettings,
} from "../../connection/liveVoiceByokApi";
import { useSafeGT } from "../../i18n/safeGT";
import { useEnvironments } from "../../state/environments";
import { usePreparedConnection } from "../../state/session";
import { SettingsSection } from "./components/SettingsSection";

const HEARING_OPTION_IDS: readonly LiveVoiceHearingProvider[] = [
  "local",
  "elevenlabs",
  "openai",
  "gemini",
  "xai",
];

const SPEAKING_OPTION_IDS: readonly LiveVoiceSpeakingProvider[] = [
  "auto",
  "device",
  "elevenlabs",
  "openai",
  "gemini",
  "xai",
];

type AsyncResult<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: unknown };

async function runRequest<T>(promise: Promise<T>): Promise<AsyncResult<T>> {
  try {
    return { ok: true, value: await promise };
  } catch (error) {
    return { ok: false, error };
  }
}

function ChoiceChip(props: {
  readonly label: string;
  readonly selected: boolean;
  readonly disabled?: boolean;
  readonly onPress: () => void;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityState={{ selected: props.selected, disabled: Boolean(props.disabled) }}
      disabled={props.disabled}
      onPress={props.onPress}
      className={
        "min-h-11 items-center justify-center rounded-full px-3.5 py-2 " +
        (props.selected
          ? "bg-primary"
          : props.disabled
            ? "bg-subtle opacity-45"
            : "bg-subtle-strong active:opacity-75")
      }
    >
      <Text
        className={
          "text-sm font-goat-medium " +
          (props.selected ? "text-primary-foreground" : "text-foreground")
        }
      >
        {props.label}
      </Text>
    </Pressable>
  );
}

function MobileProviderRow(props: {
  readonly entry: LiveVoiceProviderStatus;
  readonly selectedVoice: string;
  readonly extraVoices: readonly LiveVoiceVoiceOption[] | undefined;
  readonly busy: boolean;
  readonly onVoiceChange: (provider: LiveVoiceByokProvider, voiceId: string) => void;
  readonly onRefreshVoices: (provider: LiveVoiceByokProvider) => void;
  readonly onSaveKey: (provider: LiveVoiceByokProvider, apiKey: string) => Promise<void>;
  readonly onRemoveKey: (provider: LiveVoiceByokProvider) => Promise<void>;
}) {
  const gt = useSafeGT();
  const [editing, setEditing] = useState(false);
  const [draftKey, setDraftKey] = useState("");
  const [rowError, setRowError] = useState<string | null>(null);

  useEffect(() => {
    return () => {
      setDraftKey("");
    };
  }, []);

  const voices =
    props.extraVoices && props.extraVoices.length > 0 ? props.extraVoices : props.entry.voices;
  const activeVoice = voices.some((v) => v.id === props.selectedVoice)
    ? props.selectedVoice
    : props.entry.defaultVoice;

  const statusText =
    props.entry.keySource === "vault"
      ? gt("Stored in vault")
      : props.entry.keySource === "env"
        ? gt("From environment")
        : gt("Not configured");

  const handleSave = async () => {
    const trimmed = draftKey.trim();
    if (!trimmed) {
      setRowError(gt("Enter an API key before saving."));
      return;
    }
    setRowError(null);
    const result = await runRequest(props.onSaveKey(props.entry.provider, trimmed));
    setDraftKey("");
    if (result.ok) {
      setEditing(false);
    } else {
      setRowError(
        result.error instanceof Error ? result.error.message : gt("Could not save API key."),
      );
    }
  };

  return (
    <View className="gap-3 px-4 py-3.5">
      <View className="flex-row items-center justify-between gap-2">
        <View className="flex-1 gap-0.5">
          <Text className="text-base font-goat-semibold text-foreground">{props.entry.label}</Text>
          <Text className="text-xs text-foreground-muted">{statusText}</Text>
        </View>
        <View className="flex-row items-center gap-2">
          {!editing ? (
            <Button
              label={props.entry.hasStoredKey ? gt("Replace key") : gt("Add key")}
              tone="secondary"
              disabled={props.busy}
              onPress={() => {
                setRowError(null);
                setEditing(true);
              }}
            />
          ) : null}
          {props.entry.hasStoredKey && !editing ? (
            <Button
              label={gt("Remove")}
              tone="text"
              disabled={props.busy}
              onPress={() => {
                setRowError(null);
                void props.onRemoveKey(props.entry.provider).catch((error) => {
                  setRowError(
                    error instanceof Error ? error.message : gt("Could not remove API key."),
                  );
                });
              }}
            />
          ) : null}
        </View>
      </View>

      {editing ? (
        <View className="gap-2">
          <TextInput
            value={draftKey}
            onChangeText={setDraftKey}
            secureTextEntry
            autoCapitalize="none"
            autoCorrect={false}
            placeholder={gt("Enter API key")}
            accessibilityLabel={`${props.entry.label} API key`}
            className="min-h-11 rounded-xl border border-border bg-background px-3 py-2 text-base text-foreground"
          />
          <View className="flex-row gap-2">
            <Button
              label={gt("Save key")}
              disabled={props.busy}
              onPress={() => void handleSave()}
            />
            <Button
              label={gt("Cancel")}
              tone="secondary"
              disabled={props.busy}
              onPress={() => {
                setDraftKey("");
                setRowError(null);
                setEditing(false);
              }}
            />
          </View>
        </View>
      ) : null}

      {voices.length > 0 ? (
        <View className="gap-1.5">
          <View className="flex-row items-center justify-between">
            <Text className="text-xs font-goat-medium text-foreground-muted">{gt("Voice")}</Text>
            {props.entry.provider === "elevenlabs" && props.entry.ready ? (
              <Button
                label={gt("Load voices")}
                tone="text"
                disabled={props.busy}
                onPress={() => props.onRefreshVoices(props.entry.provider)}
              />
            ) : null}
          </View>
          <View className="flex-row flex-wrap gap-2">
            {voices.map((voice) => (
              <ChoiceChip
                key={voice.id}
                label={voice.name}
                selected={voice.id === activeVoice}
                disabled={props.busy}
                onPress={() => props.onVoiceChange(props.entry.provider, voice.id)}
              />
            ))}
          </View>
        </View>
      ) : null}

      {rowError ? (
        <Text accessibilityRole="alert" className="text-xs text-danger-foreground">
          {rowError}
        </Text>
      ) : null}
    </View>
  );
}

export function LiveVoiceSettingsSection() {
  const { environments } = useEnvironments();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  if (environments.length === 0) return null;
  const activeEnv =
    environments.find((env) => env.environmentId === selectedId) ?? environments[0];
  if (!activeEnv) return null;
  return (
    <LiveVoiceSettingsForEnvironment
      key={activeEnv.environmentId}
      environmentId={activeEnv.environmentId}
      environments={environments}
      onSelectEnvironment={(id) => setSelectedId(id)}
    />
  );
}

function LiveVoiceSettingsForEnvironment(props: {
  readonly environmentId: import("@goat2/contracts").EnvironmentId;
  readonly environments: readonly {
    readonly environmentId: import("@goat2/contracts").EnvironmentId;
    readonly label: string;
  }[];
  readonly onSelectEnvironment: (id: string) => void;
}) {
  const gt = useSafeGT();
  const connection = usePreparedConnection(props.environmentId);
  const pairedTarget: Goat2PenConnectionTarget | null =
    Option.isSome(connection) && isPenTarget(connection.value.target)
      ? connection.value.target
      : null;

  const [config, setConfig] = useState<LiveVoiceByokConfigSnapshot | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [extraVoices, setExtraVoices] = useState<
    Partial<Record<LiveVoiceByokProvider, readonly LiveVoiceVoiceOption[]>>
  >({});

  const refresh = useCallback(
    async (signal?: AbortSignal) => {
      if (!pairedTarget) {
        setConfig(null);
        return;
      }
      setLoading(true);
      setError(null);
      const result = await runRequest(fetchMobileLiveVoiceProviders(pairedTarget, signal));
      if (signal?.aborted) return;
      if (result.ok) {
        setConfig(result.value);
      } else {
        setError(
          result.error instanceof Error
            ? result.error.message
            : gt("Could not load Live Voice providers."),
        );
      }
      setLoading(false);
    },
    [pairedTarget, gt],
  );

  useEffect(() => {
    const controller = new AbortController();
    void refresh(controller.signal);
    return () => controller.abort();
  }, [refresh]);

  if (!pairedTarget && props.environments.length <= 1) return null;

  const optionLabel = (id: LiveVoiceHearingProvider | LiveVoiceSpeakingProvider): string => {
    switch (id) {
      case "local":
        return gt("Local");
      case "auto":
        return gt("Auto");
      case "device":
        return gt("Device");
      case "elevenlabs":
        return "ElevenLabs";
      case "openai":
        return "OpenAI";
      case "gemini":
        return "Gemini";
      case "xai":
        return "Grok";
    }
  };

  const settings: LiveVoiceSettings = config?.settings ?? {
    hearingProvider: "local",
    speakingProvider: "auto",
    voices: {},
    models: {},
  };
  const providers = config?.providers ?? [];
  const isReady = (slug: LiveVoiceByokProvider) =>
    providers.some((p) => p.provider === slug && p.ready);

  const commitSettings = async (next: LiveVoiceSettings) => {
    if (!pairedTarget) return;
    setBusy(true);
    setError(null);
    const result = await runRequest(updateMobileLiveVoiceSettings(pairedTarget, next));
    setBusy(false);
    if (result.ok) {
      setConfig(result.value);
    } else {
      setError(
        result.error instanceof Error
          ? result.error.message
          : gt("Could not save Live Voice settings."),
      );
    }
  };

  const handleSaveKey = async (provider: LiveVoiceByokProvider, apiKey: string) => {
    if (!pairedTarget) return;
    setBusy(true);
    setError(null);
    const result = await runRequest(saveMobileLiveVoiceProviderKey(pairedTarget, provider, apiKey));
    setBusy(false);
    if (result.ok) {
      setConfig(result.value);
      return;
    }
    throw result.error;
  };

  const handleRemoveKey = async (provider: LiveVoiceByokProvider) => {
    if (!pairedTarget) return;
    setBusy(true);
    setError(null);
    const result = await runRequest(removeMobileLiveVoiceProviderKey(pairedTarget, provider));
    setBusy(false);
    if (result.ok) {
      setConfig(result.value);
      return;
    }
    throw result.error;
  };

  const handleRefreshVoices = async (provider: LiveVoiceByokProvider) => {
    if (!pairedTarget) return;
    setBusy(true);
    setError(null);
    const result = await runRequest(fetchMobileLiveVoiceProviderVoices(pairedTarget, provider));
    setBusy(false);
    if (result.ok) {
      if (result.value.length > 0) {
        setExtraVoices((prev) => ({ ...prev, [provider]: result.value }));
      }
    } else {
      setError(result.error instanceof Error ? result.error.message : gt("Could not load voices."));
    }
  };

  return (
    <>
      <SettingsSection
        title={gt("Live Voice (BYOK)")}
        trailing={
          pairedTarget ? (
            <Button
              label={loading ? gt("Checking…") : gt("Refresh")}
              tone="text"
              disabled={loading || busy}
              onPress={() => void refresh()}
            />
          ) : undefined
        }
      >
        {props.environments.length > 1 ? (
          <View className="gap-1.5 px-4 pt-3.5">
            <Text className="text-xs font-goat-medium text-foreground-muted">
              {gt("Connected computer")}
            </Text>
            <View className="flex-row flex-wrap gap-2">
              {props.environments.map((env) => (
                <ChoiceChip
                  key={env.environmentId}
                  label={env.label}
                  selected={env.environmentId === props.environmentId}
                  disabled={busy}
                  onPress={() => props.onSelectEnvironment(env.environmentId)}
                />
              ))}
            </View>
          </View>
        ) : null}

        {pairedTarget ? (
          <>
            <View className="gap-3 px-4 py-3.5">
              <View className="gap-1.5">
                <Text className="text-xs font-goat-medium text-foreground-muted">
                  {gt("Hearing (speech-to-text)")}
                </Text>
                <View className="flex-row flex-wrap gap-2">
                  {HEARING_OPTION_IDS.map((optId) => (
                    <ChoiceChip
                      key={optId}
                      label={optionLabel(optId)}
                      selected={settings.hearingProvider === optId}
                      disabled={busy || (optId !== "local" && !isReady(optId))}
                      onPress={() => void commitSettings({ ...settings, hearingProvider: optId })}
                    />
                  ))}
                </View>
              </View>

              <View className="gap-1.5">
                <Text className="text-xs font-goat-medium text-foreground-muted">
                  {gt("Speaking (text-to-speech)")}
                </Text>
                <View className="flex-row flex-wrap gap-2">
                  {SPEAKING_OPTION_IDS.map((optId) => (
                    <ChoiceChip
                      key={optId}
                      label={optionLabel(optId)}
                      selected={settings.speakingProvider === optId}
                      disabled={
                        busy || (optId !== "auto" && optId !== "device" && !isReady(optId))
                      }
                      onPress={() => void commitSettings({ ...settings, speakingProvider: optId })}
                    />
                  ))}
                </View>
              </View>
            </View>

            {providers.map((entry) => (
              <MobileProviderRow
                key={entry.provider}
                entry={entry}
                selectedVoice={settings.voices[entry.provider] ?? entry.defaultVoice}
                extraVoices={extraVoices[entry.provider]}
                busy={busy}
                onVoiceChange={(provider, voiceId) =>
                  void commitSettings({
                    ...settings,
                    voices: { ...settings.voices, [provider]: voiceId },
                  })
                }
                onRefreshVoices={(provider) => void handleRefreshVoices(provider)}
                onSaveKey={handleSaveKey}
                onRemoveKey={handleRemoveKey}
              />
            ))}
          </>
        ) : (
          <View className="px-4 py-3.5">
            <Text className="text-sm text-foreground-muted">
              {gt("Connect directly to this computer to manage Live Voice API keys.")}
            </Text>
          </View>
        )}
      </SettingsSection>

      <Text className="px-2 text-sm text-foreground-muted">
        {gt(
          "API keys are encrypted in your host's secrets vault and never stored on this phone. Configure ElevenLabs, OpenAI, Gemini, or Grok to use Live Voice without ChatGPT sign-in or a local speech model.",
        )}
      </Text>

      {error ? (
        <Text accessibilityRole="alert" className="px-2 text-sm text-danger-foreground">
          {error}
        </Text>
      ) : null}
    </>
  );
}
