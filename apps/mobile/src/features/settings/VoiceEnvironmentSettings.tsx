import { useFormattingLocale, useGT } from "../../i18n/I18nProvider";
import { useAtomValue } from "@effect/atom-react";
import {
  AuthOrchestrationOperateScope,
  AuthFilesystemReadScope,
  AuthVoiceManageScope,
  DEFAULT_SPEECH_CONFIGURATION,
  type EnvironmentId,
  type SpeechConfiguration,
  type SpeechModelList,
  speechBenchmarkTiers,
} from "@goat/contracts";
import {
  configureEnvironmentSpeechEffect,
  downloadEnvironmentSpeechModelEffect,
  getEnvironmentSpeechConfigurationEffect,
  listEnvironmentSpeechModelsEffect,
  linkEnvironmentSpeechModelsEffect,
  removeEnvironmentSpeechModelEffect,
} from "@goat/client-runtime/voice-input";
import * as Option from "effect/Option";
import { recommendSpeechModel } from "@goat/shared/speechRecommendation";
import { useEffect, useRef, useState } from "react";
import { TextInput, View } from "react-native";
import { AppText as Text } from "../../components/ui/AppText";
import { useEnvironments, type EnvironmentPresentation } from "../../state/environments";
import {
  readEnvironmentProxiedByHub,
  readEnvironmentScope,
  useEnvironmentScope,
  usePreparedConnection,
} from "../../state/session";
import { serverEnvironment } from "../../state/server";
import { appAtomRegistry } from "../../state/atom-registry";
import { voiceRequestContextsAtom } from "../voice-input/voiceEnvironment";
import { chooseVoiceEnvironment, voiceGrantAtom } from "../voice-input/voiceGrant";
import { runMobileSpeechRequest } from "../voice-input/mobileSpeechRequest";
import { SettingsActionRow } from "./components/SettingsActionRow";
import { SettingsSection } from "./components/SettingsSection";

export function VoiceEnvironmentSettings() {
  const gt = useGT();
  const { environments } = useEnvironments();
  const grant = useAtomValue(voiceGrantAtom);
  const [saveFailed, setSaveFailed] = useState(false);
  const choose = (environmentId: EnvironmentId | null) => {
    try {
      chooseVoiceEnvironment(environmentId);
      setSaveFailed(false);
    } catch {
      setSaveFailed(true);
    }
  };
  return (
    <>
      <SettingsSection title={gt("Voice transcription")}>
        <SettingsActionRow
          icon="iphone"
          label={gt("Use existing voice input")}
          detail={grant === null ? gt("Selected") : undefined}
          onPress={() => choose(null)}
        />
        {environments.map((environment) => (
          <EnvironmentRow
            key={environment.environmentId}
            environment={environment}
            selected={grant?.environmentId === environment.environmentId}
            onChoose={() => choose(environment.environmentId)}
          />
        ))}
      </SettingsSection>
      <Text className="px-2 text-sm text-foreground-muted">
        {gt(
          "Choosing an environment sends this device's recordings there for transcription. This choice stays on this device.",
        )}
      </Text>
      {saveFailed ? (
        <Text accessibilityRole="alert" className="px-2 text-sm text-danger-foreground">
          {gt("Could not save the voice choice on this device.")}
        </Text>
      ) : null}
      {grant ? <VoiceModels key={grant.environmentId} environmentId={grant.environmentId} /> : null}
    </>
  );
}

function EnvironmentRow({
  environment,
  selected,
  onChoose,
}: {
  environment: EnvironmentPresentation;
  selected: boolean;
  onChoose: () => void;
}) {
  const gt = useGT();
  const hasScope = useEnvironmentScope(environment.environmentId, AuthOrchestrationOperateScope);
  const connection = usePreparedConnection(environment.environmentId);
  const allowed =
    hasScope &&
    Option.isSome(connection) &&
    connection.value.target._tag !== "HubProxyConnectionTarget";
  return (
    <SettingsActionRow
      icon="server.rack"
      label={gt("Transcribe on {environment}", { environment: environment.label })}
      detail={selected ? gt("Selected") : undefined}
      disabled={!allowed}
      onPress={() => {
        if (
          readEnvironmentScope(environment.environmentId, AuthOrchestrationOperateScope) &&
          !readEnvironmentProxiedByHub(environment.environmentId)
        )
          onChoose();
      }}
    />
  );
}

type Model = (typeof SpeechModelList.Type.models)[number];
export function VoiceModelManagementSettings() {
  const gt = useGT();
  const { environments } = useEnvironments();
  const [selected, setSelected] = useState<EnvironmentId | null>(null);
  return (
    <>
      <SettingsSection title={gt("Environment voice models")}>
        {environments.map((environment) => (
          <ManagementEnvironmentRow
            key={environment.environmentId}
            environment={environment}
            selected={selected === environment.environmentId}
            onChoose={() => setSelected(environment.environmentId)}
          />
        ))}
      </SettingsSection>
      {selected ? <VoiceModels key={selected} environmentId={selected} /> : null}
    </>
  );
}

function ManagementEnvironmentRow({
  environment,
  selected,
  onChoose,
}: {
  environment: EnvironmentPresentation;
  selected: boolean;
  onChoose: () => void;
}) {
  const gt = useGT();
  const canManage = useAtomValue(
    serverEnvironment.updateSettings.permissionAtom(environment.environmentId, {
      patch: { speech: DEFAULT_SPEECH_CONFIGURATION },
    }),
  );
  const connection = usePreparedConnection(environment.environmentId);
  const allowed =
    canManage &&
    Option.isSome(connection) &&
    connection.value.target._tag !== "HubProxyConnectionTarget";
  return (
    <SettingsActionRow
      icon="server.rack"
      label={gt("Manage models on {environment}", { environment: environment.label })}
      detail={selected ? gt("Selected") : undefined}
      disabled={!allowed}
      onPress={() => {
        if (
          readEnvironmentScope(environment.environmentId, AuthVoiceManageScope) &&
          !readEnvironmentProxiedByHub(environment.environmentId)
        )
          onChoose();
      }}
    />
  );
}

function VoiceModels({ environmentId }: { environmentId: EnvironmentId }) {
  const locale = useFormattingLocale();
  const gt = useGT();
  const canManage = useAtomValue(
    serverEnvironment.updateSettings.permissionAtom(environmentId, {
      patch: { speech: DEFAULT_SPEECH_CONFIGURATION },
    }),
  );
  const canReadFiles = useEnvironmentScope(environmentId, AuthFilesystemReadScope);
  const [linkPath, setLinkPath] = useState("");
  const contexts = useAtomValue(voiceRequestContextsAtom);
  const context = contexts.get(environmentId);
  const [models, setModels] = useState<readonly Model[]>([]);
  const [serverLinks, setServerLinks] = useState(false);
  const [config, setConfig] = useState<SpeechConfiguration | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<
    Error | "load" | "connection" | "configuration" | "update" | null
  >(null);
  const active = useRef<AbortController | null>(null);
  const tier =
    config?.acceleration === "cpu"
      ? "cpu"
      : config?.acceleration.startsWith("gpu:")
        ? "accelerated"
        : undefined;
  const recommendation = recommendSpeechModel(
    models,
    new Intl.DateTimeFormat().resolvedOptions().locale.split("-")[0] ?? "",
    tier,
  );
  const sortedModels = recommendation
    ? [...models].sort(
        (a, b) =>
          Number(b.selected) - Number(a.selected) ||
          Number(b.installed) - Number(a.installed) ||
          Number(b.id === recommendation) - Number(a.id === recommendation),
      )
    : models;
  // oxlint-disable-next-line goat/react-effect-budget -- Model requests belong to the selected environment and stop when it changes.
  useEffect(() => {
    if (!context || !canManage || context.prepared.target._tag === "HubProxyConnectionTarget")
      return;
    const controller = new AbortController();
    active.current = controller;
    void Promise.all([
      runMobileSpeechRequest(listEnvironmentSpeechModelsEffect(context), controller.signal),
      runMobileSpeechRequest(getEnvironmentSpeechConfigurationEffect(context), controller.signal),
    ]).then(
      ([list, current]) => {
        if (controller.signal.aborted) return;
        setModels(list.models);
        setServerLinks(list.supportsModelLinking === true);
        setConfig(current);
        setBusy(false);
        setError(null);
      },
      (cause: unknown) => {
        if (!controller.signal.aborted) {
          setBusy(false);
          setError(cause instanceof Error ? cause : "load");
        }
      },
    );
    return () => {
      controller.abort();
      if (active.current === controller) active.current = null;
    };
  }, [context, canManage]);
  async function change(action: "download" | "remove" | "select" | "link", modelId: string) {
    const signal = active.current?.signal;
    if (
      !signal ||
      signal.aborted ||
      busy ||
      !canManage ||
      !readEnvironmentScope(environmentId, AuthVoiceManageScope) ||
      (action === "link" && !readEnvironmentScope(environmentId, AuthFilesystemReadScope)) ||
      readEnvironmentProxiedByHub(environmentId)
    )
      return;
    const current = appAtomRegistry.get(voiceRequestContextsAtom).get(environmentId);
    if (!current) {
      setError("connection");
      return;
    }
    const operation =
      action === "link"
        ? linkEnvironmentSpeechModelsEffect(current, modelId)
        : action === "download"
          ? downloadEnvironmentSpeechModelEffect(current, modelId)
          : action === "remove"
            ? removeEnvironmentSpeechModelEffect(current, modelId)
            : config
              ? configureEnvironmentSpeechEffect(current, { ...config, modelId })
              : null;
    if (!operation) {
      setError("configuration");
      return;
    }
    setBusy(true);
    setError(null);
    // A promise chain instead of try/finally keeps this component compiled by React Compiler.
    const failure = await runMobileSpeechRequest(operation, signal)
      .then(() =>
        Promise.all([
          runMobileSpeechRequest(listEnvironmentSpeechModelsEffect(current), signal),
          runMobileSpeechRequest(getEnvironmentSpeechConfigurationEffect(current), signal),
        ]),
      )
      .then(([list, nextConfig]) => {
        signal.throwIfAborted();
        setModels(list.models);
        setServerLinks(list.supportsModelLinking === true);
        setConfig(nextConfig);
        return null;
      })
      .catch((cause: unknown) => (cause instanceof Error ? cause : ("update" as const)));
    if (signal.aborted) return;
    if (failure !== null) setError(failure);
    setBusy(false);
  }
  if (!canManage)
    return (
      <Text className="px-2 text-sm text-foreground-muted">
        {gt("Voice management permission is required to install a model.")}
      </Text>
    );
  return (
    <View className="gap-2">
      {canReadFiles && serverLinks ? (
        <SettingsSection title={gt("Use an existing model")}>
          <TextInput
            accessibilityLabel={gt("Model file or folder on the environment")}
            value={linkPath}
            onChangeText={setLinkPath}
            placeholder={gt("Model file or folder on the environment")}
            className="px-2 text-foreground"
          />
          <SettingsActionRow
            label={gt("Use existing models")}
            disabled={busy || !linkPath.trim()}
            onPress={() => void change("link", linkPath.trim())}
          />
        </SettingsSection>
      ) : null}
      <SettingsSection title={gt("Voice models")}>
        {sortedModels.map((model) => (
          <View key={model.id}>
            <SettingsActionRow
              label={model.name}
              description={`${model.description} · ${new Intl.NumberFormat(locale, { style: "unit", unit: "gigabyte", minimumFractionDigits: 1, maximumFractionDigits: 1 }).format(model.size / 1_000_000_000)}`}
              detail={
                model.selected ? gt("Selected") : model.installed ? gt("Installed") : undefined
              }
              disabled={busy || (model.selected && model.installed)}
              onPress={() => void change(model.installed ? "select" : "download", model.id)}
            />
            {model.linkedFrom ? (
              <Text className="px-2 text-sm text-foreground-muted">
                {gt("Using {path}", { path: model.linkedFrom })}
              </Text>
            ) : null}
            {model.benchmark ? (
              <Text className="px-2 text-sm text-foreground-muted">
                {gt("Reference time for 30 s:")}{" "}
                {speechBenchmarkTiers(config?.acceleration).map((tier, index) => (
                  <Text key={tier}>
                    {index ? " · " : ""}
                    {tier === "cpu" ? "CPU" : "GPU"}{" "}
                    {model.benchmark?.[tier] == null
                      ? gt("not benchmarked")
                      : new Intl.NumberFormat(locale, { style: "unit", unit: "second" }).format(
                          model.benchmark[tier],
                        )}
                  </Text>
                ))}
              </Text>
            ) : null}
            {model.installed ? (
              <SettingsActionRow
                label={gt("Remove {model}", { model: model.name })}
                disabled={busy}
                onPress={() => void change("remove", model.id)}
              />
            ) : null}
          </View>
        ))}
      </SettingsSection>
      {busy ? <Text>{gt("Updating voice model…")}</Text> : null}
      {error ? (
        <Text accessibilityRole="alert">
          {error instanceof Error
            ? error.message
            : {
                load: gt("Could not load voice models."),
                connection: gt("The environment is not connected."),
                configuration: gt("The voice configuration is unavailable."),
                update: gt("Could not update voice models."),
              }[error]}
        </Text>
      ) : null}
    </View>
  );
}
