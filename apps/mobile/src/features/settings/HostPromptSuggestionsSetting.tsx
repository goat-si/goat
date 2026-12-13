import {
  GOAT2_NOTIFICATIONS_METHODS,
  type Goat2NotificationSettingsPatch,
  type Goat2NotificationSettingsReadResult,
  type Goat2NotificationSettingsUpdateResult,
} from "@goat2/client/notifications";
import { useAtomValue } from "@effect/atom-react";
import { AsyncResult } from "effect/reactivity";
import { useEffect, useState } from "react";
import { AppText as Text } from "../../components/ui/AppText";

import { useSafeGT } from "../../i18n/safeGT";
import { callGoat2NotificationsCommand } from "../agent-awareness/hostNotificationSettingsReader";
import { useEnvironments } from "../../state/environments";
import { mobileGoatBotHomeEnvironmentIdAtom } from "../../state/goatBotHomeEnvironment";
import { useAtomCommand } from "../../state/use-atom-command";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";

const readResult = (value: unknown): Goat2NotificationSettingsReadResult | null =>
  typeof value === "object" && value !== null && "ok" in value
    ? (value as Goat2NotificationSettingsReadResult)
    : null;

const updateResult = (value: unknown): Goat2NotificationSettingsUpdateResult | null =>
  typeof value === "object" && value !== null && "ok" in value
    ? (value as Goat2NotificationSettingsUpdateResult)
    : null;

/**
 * The computer's composer prompt suggestions switch (HostSettings.promptSuggestions), read and written over the
 * phone's narrow settings path, like its notification settings. Hidden until the home computer answers.
 */
export function HostPromptSuggestionsSetting() {
  const gt = useSafeGT();
  const call = useAtomCommand(callGoat2NotificationsCommand, { reportFailure: false });
  const homeEnvironmentId = useAtomValue(mobileGoatBotHomeEnvironmentIdAtom);
  const { environments, presentationById } = useEnvironments();
  const target =
    (homeEnvironmentId !== null
      ? environments.find((item) => item.environmentId === homeEnvironmentId)
      : undefined) ??
    environments.find((item) => item.connection.phase === "connected") ??
    environments[0];
  const environmentId = target?.environmentId ?? null;
  const connected =
    environmentId !== null && presentationById.get(environmentId)?.connection.phase === "connected";
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [canWrite, setCanWrite] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- reads the computer's host-owned switch over WS when it connects.
  useEffect(() => {
    if (environmentId === null || !connected) return;
    let active = true;
    void call({ environmentId, input: { method: GOAT2_NOTIFICATIONS_METHODS.get } }).then((res) => {
      if (!active) return;
      const parsed = AsyncResult.isSuccess(res) ? readResult(res.value) : null;
      if (parsed?.ok) {
        setEnabled(parsed.promptSuggestions);
        setCanWrite(parsed.canWrite);
      }
    });
    return () => {
      active = false;
    };
  }, [call, connected, environmentId]);

  if (environmentId === null || !connected || enabled === null) return null;

  const save = async (next: boolean) => {
    if (!canWrite || saving) return;
    setEnabled(next);
    setSaving(true);
    setError(null);
    const patch: Goat2NotificationSettingsPatch = { promptSuggestions: next };
    const res = await call({
      environmentId,
      input: { method: GOAT2_NOTIFICATIONS_METHODS.update, payload: patch },
    });
    setSaving(false);
    const parsed = AsyncResult.isSuccess(res) ? updateResult(res.value) : null;
    if (!parsed?.ok) {
      setEnabled(!next);
      setError(parsed?.message ?? gt("The computer did not save the setting."));
    }
  };

  return (
    <SettingsSection title={gt("Composer")}>
      <SettingsSwitchRow
        label={gt("Prompt suggestions")}
        subtitle={gt(
          "After a reply, show a likely next prompt above the empty composer. Tap it to fill the composer; it is never sent for you.",
        )}
        value={enabled}
        disabled={!canWrite || saving}
        onValueChange={(value) => void save(value)}
      />
      {error !== null ? (
        <Text accessibilityRole="alert" className="px-4 pb-3 text-sm text-danger-foreground">
          {error}
        </Text>
      ) : null}
    </SettingsSection>
  );
}
