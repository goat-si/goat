// S5c-C2 (PRD v3 §2.4 B1, bot-settings-spec §3.2 #2) on the phone: Settings > GOAT Bot > Backup models. The default is
// "Ask before switching" (no approvedFallbacks: the bot never changes model by itself). On a host with the bot model
// policy (host_status.botModelPolicy) up to four backups can be added, tried in order; one on another provider asks for
// an explicit agreement first and records it as consent {fromProvider, selection, consentedAt, scope: "bot_fallback"}.
// Each change is saved with update_bot at once, as the model picker above it does. A host without the policy gets no
// approvedFallbacks and the section says why.
import {
  APPROVED_FALLBACKS_LIMIT,
  approvedFallbacksProblem,
  providerConsent,
  sameSelection,
  type PolicyApprovedFallback,
  type PolicyModelSelection,
} from "@goat/client-runtime/goat2/bot-model-policy";
import type { EnvironmentId } from "@goat/contracts";
import { useState } from "react";
import { Alert, Text } from "react-native";

import { useMobileBotBackups } from "../goat-bot/useMobileBotModelPolicy";
import { SettingsChoiceRow } from "./components/SettingsChoiceRow";
import { SettingsRow } from "./components/SettingsRow";
import { SettingsSection } from "./components/SettingsSection";

export interface BackupModelChoice {
  readonly key: string;
  readonly label: string;
  readonly providerLabel: string;
  readonly instanceId: string;
  readonly model: string;
}

export function MobileBackupModelsSection(props: {
  readonly environmentId: EnvironmentId;
  readonly botId: string;
  readonly botName: string;
  readonly botSelection: PolicyModelSelection;
  readonly choices: ReadonlyArray<BackupModelChoice>;
  readonly allowed: boolean;
}) {
  const { choices } = props;
  const backups = useMobileBotBackups(props.environmentId, props.botId);
  // The host's own record of the bot's model wins: it is what the host checks the list against.
  const botSelection = backups.backups?.botSelection ?? props.botSelection;
  const [picking, setPicking] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const supported = backups.backups?.supported === true;
  const list = backups.backups?.approvedFallbacks ?? [];
  const full = list.length >= APPROVED_FALLBACKS_LIMIT;
  const choiceOf = (s: PolicyModelSelection) => choices.find((c) => c.instanceId === s.instanceId && c.model === s.model);
  const providerOf = (id: string) => choices.find((c) => c.instanceId === id)?.providerLabel ?? id;
  const allowed = props.allowed && supported && !saving;
  const save = (next: ReadonlyArray<PolicyApprovedFallback>) => {
    const problem = approvedFallbacksProblem(botSelection, next);
    if (problem) {
      setError(problem === "too_many" ? "Up to " + APPROVED_FALLBACKS_LIMIT + " backup models." : "This backup can't be added.");
      return;
    }
    setSaving(true);
    setError(null);
    void backups.save(next).then((r) => {
      setSaving(false);
      if (!r.ok) setError(r.message);
    });
  };
  const add = (choice: BackupModelChoice) => {
    setPicking(false);
    const selection = { instanceId: choice.instanceId, model: choice.model };
    if (choice.instanceId === botSelection.instanceId) {
      save([...list, { selection }]);
      return;
    }
    const to = choice.providerLabel;
    Alert.alert(
      "Let " + props.botName + " use " + choice.label + " on " + to + "?",
      "When " + props.botName + "'s model can't run, this conversation would go to " + to + " instead of " +
        providerOf(botSelection.instanceId) + ", and " + to + "'s data terms would apply to it. " +
        "This host doesn't run a reply on another provider yet, so until it does GOAT asks you instead of switching.",
      [
        { text: "Cancel", style: "cancel" },
        { text: "Allow " + to, onPress: () => save([...list, { selection, consent: providerConsent(botSelection.instanceId, selection, "bot_fallback", new Date()) }]) },
      ],
    );
  };
  const open = choices.filter(
    (c) => !sameSelection({ instanceId: c.instanceId, model: c.model }, { instanceId: botSelection.instanceId, model: botSelection.model }) &&
      !list.some((e) => e.selection.instanceId === c.instanceId && e.selection.model === c.model),
  );
  return (
    <>
      <SettingsSection title="Backup models">
        {list.length === 0 ? (
          <SettingsRow icon="cube" label="Ask before switching" value={props.botName + " never changes its model on its own"} valuePosition="below" />
        ) : (
          list.map((e, i) => (
            <SettingsRow
              key={e.selection.instanceId + "::" + e.selection.model}
              icon="cube"
              label={i + 1 + ". " + (choiceOf(e.selection)?.label ?? e.selection.model)}
              value={providerOf(e.selection.instanceId) + (e.selection.instanceId !== botSelection.instanceId ? " · another provider" : "") + " · Remove"}
              valuePosition="below"
              disabled={!allowed}
              onPress={() => save(list.filter((_, j) => j !== i))}
            />
          ))
        )}
        {supported ? (
          <SettingsRow
            icon="cube"
            label="Add a backup model"
            value={full ? "Up to " + APPROVED_FALLBACKS_LIMIT : saving ? "Saving…" : undefined}
            disabled={!allowed || full || open.length === 0}
            onPress={() => setPicking((p) => !p)}
          />
        ) : null}
        {picking && supported && !full
          ? open.map((c) => (
              <SettingsChoiceRow
                key={c.key}
                label={c.label}
                description={c.providerLabel + (c.instanceId === botSelection.instanceId ? "" : " (another provider)")}
                selected={false}
                separated
                disabled={!allowed}
                onPress={() => add(c)}
              />
            ))
          : null}
      </SettingsSection>
      <Text className="text-foreground-muted">
        {!backups.loaded
          ? "If its model can't run, GOAT asks you before using another one."
          : supported
            ? "Models " + props.botName + " may use, in this order, when its own model can't run. Each reply says which model answered."
            : "This host can't keep backup models. Update GOAT on it to choose models " + props.botName + " may use instead."}
      </Text>
      {error ? (
        <Text accessibilityRole="alert" className="text-danger-foreground">
          {error}
        </Text>
      ) : null}
    </>
  );
}
