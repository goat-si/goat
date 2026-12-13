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
} from "@goat2/client/bot-model-policy";
import type { EnvironmentId } from "@goat2/contracts";
import { useState } from "react";

import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { useSafeGT } from "../../i18n/safeGT";
import { useMobileBotBackups } from "../goat-bot/useMobileBotModelPolicy";
import { SettingsChoiceRow } from "./components/SettingsChoiceRow";
import { SettingsDisclosure } from "./components/SettingsMotion";
import { SettingsRow } from "./components/SettingsRow";
import { SettingsSection } from "./components/SettingsSection";
import { formatSettingsError } from "./components/settingsErrorCopy";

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
  const gt = useSafeGT();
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
  const choiceOf = (s: PolicyModelSelection) =>
    choices.find((c) => c.instanceId === s.instanceId && c.model === s.model);
  const providerOf = (id: string) => choices.find((c) => c.instanceId === id)?.providerLabel ?? id;
  const allowed = props.allowed && supported && !saving;
  const save = (next: ReadonlyArray<PolicyApprovedFallback>) => {
    const problem = approvedFallbacksProblem(botSelection, next);
    if (problem) {
      setError(
        problem === "too_many"
          ? gt("Up to {limit} backup models.", { limit: APPROVED_FALLBACKS_LIMIT })
          : gt("This backup can't be added."),
      );
      return;
    }
    setSaving(true);
    setError(null);
    void backups.save(next).then((r) => {
      setSaving(false);
      if (!r.ok) setError(formatSettingsError(r.message, gt("Could not save backup models.")));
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
    const from = providerOf(botSelection.instanceId);
    Dialog.alert(
      gt("Let {bot} use {model} on {provider}?", {
        bot: props.botName,
        model: choice.label,
        provider: to,
      }),
      gt(
        "When {bot}'s model can't run, this conversation would go to {toProvider} instead of {fromProvider}, and {toProvider}'s data terms would apply to it. This host doesn't run a reply on another provider yet, so until it does GOAT asks you instead of switching.",
        {
          bot: props.botName,
          toProvider: to,
          fromProvider: from,
        },
      ),
      [
        { text: gt("Cancel"), style: "cancel" },
        {
          text: gt("Allow {provider}", { provider: to }),
          onPress: () =>
            save([
              ...list,
              {
                selection,
                consent: providerConsent(botSelection.instanceId, selection, "bot_fallback", new Date()),
              },
            ]),
        },
      ],
    );
  };
  const open = choices.filter(
    (c) =>
      !sameSelection(
        { instanceId: c.instanceId, model: c.model },
        { instanceId: botSelection.instanceId, model: botSelection.model },
      ) && !list.some((e) => e.selection.instanceId === c.instanceId && e.selection.model === c.model),
  );
  const footer = !backups.loaded
    ? gt("If its model can't run, GOAT asks you before using another one.")
    : supported
      ? gt(
          "Models {bot} may use, in this order, when its own model can't run. Each reply says which model answered.",
          { bot: props.botName },
        )
      : gt(
          "This host can't keep backup models. Update GOAT on it to choose models {bot} may use instead.",
          { bot: props.botName },
        );
  return (
    <>
      <SettingsSection title={gt("Backup models")} footer={footer}>
        {list.length === 0 ? (
          <SettingsRow
            icon="cube"
            label={gt("Ask before switching")}
            value={gt("{bot} never changes its model on its own", { bot: props.botName })}
            valuePosition="below"
          />
        ) : (
          list.map((e, i) => {
            const provider = providerOf(e.selection.instanceId);
            const crossProvider = e.selection.instanceId !== botSelection.instanceId;
            return (
              <SettingsRow
                key={e.selection.instanceId + "::" + e.selection.model}
                icon="cube"
                label={`${i + 1}. ${choiceOf(e.selection)?.label ?? e.selection.model}`}
                value={
                  crossProvider
                    ? gt("{provider} · another provider · Remove", { provider })
                    : gt("{provider} · Remove", { provider })
                }
                valuePosition="below"
                disabled={!allowed}
                onPress={() => save(list.filter((_, j) => j !== i))}
              />
            );
          })
        )}
        {supported ? (
          <SettingsDisclosure
            icon="cube"
            label={gt("Add a backup model")}
            detail={
              full
                ? gt("Up to {limit}", { limit: APPROVED_FALLBACKS_LIMIT })
                : saving
                  ? gt("Saving…")
                  : undefined
            }
            expanded={picking && !full}
            disabled={!allowed || full || open.length === 0}
            separated
            onToggle={() => setPicking((p) => !p)}
          >
            {open.map((c, index) => (
              <SettingsChoiceRow
                key={c.key}
                label={c.label}
                description={
                  c.instanceId === botSelection.instanceId
                    ? c.providerLabel
                    : gt("{provider} (another provider)", { provider: c.providerLabel })
                }
                selected={false}
                separated={index > 0}
                disabled={!allowed}
                onPress={() => add(c)}
              />
            ))}
          </SettingsDisclosure>
        ) : null}
      </SettingsSection>
      {error ? (
        <Text accessibilityRole="alert" className="px-2 text-sm text-danger-foreground">
          {error}
        </Text>
      ) : null}
    </>
  );
}
