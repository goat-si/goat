// Saves and removes shortcuts on every connected environment, and reports what failed.
import { useState } from "react";
import { useGT } from "gt-react";
import {
  AuthSettingsWriteScope,
  type EnvironmentId,
  type KeybindingCommand,
  type ServerUpsertKeybindingInput,
} from "@goat2/contracts";
import { type KeybindingRow, rowKeybindingTarget } from "../../components/settings/KeybindingsSettings.logic";
import type { useSettingsScope } from "../../components/settings/SettingsScopeContext";
import { toastManager } from "../../components/ui/toast";
import { type AtomCommandResult, isAtomCommandInterrupted, squashAtomCommandFailure } from "../../lib/atomCommands.ts";
import { serverEnvironment } from "../../state/server";
import { readEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { localizeFixedMessage } from "../fixedMessages.ts";

type SettingsScope = ReturnType<typeof useSettingsScope>;

export function useKeybindingMutations({
  primaryEnvironment,
  connectedEnvironments,
  onSaved,
}: {
  primaryEnvironment: SettingsScope["environment"];
  connectedEnvironments: SettingsScope["connectedEnvironments"];
  onSaved: () => void;
}) {
  const gt = useGT();
  const upsertKeybinding = useAtomCommand(serverEnvironment.upsertKeybinding, {
    reportFailure: false,
  });
  const removeKeybindingMutation = useAtomCommand(serverEnvironment.removeKeybinding, {
    reportFailure: false,
  });
  const [savingCommand, setSavingCommand] = useState<KeybindingCommand | null>(null);

  const writeEverywhere = (
    command: KeybindingCommand,
    write: (environmentId: EnvironmentId) => Promise<AtomCommandResult<unknown, unknown>>,
    failure: { title: string; description: string },
    onSuccess?: () => void,
  ) => {
    if (
      !primaryEnvironment ||
      !connectedEnvironments.every((target) =>
        readEnvironmentScope(target.environmentId, AuthSettingsWriteScope),
      )
    )
      return;
    setSavingCommand(command);
    void (async () => {
      const results = await Promise.all(connectedEnvironments.map((target) => write(target.environmentId)));
      setSavingCommand(null);
      const failed = results.find((result) => result._tag === "Failure");
      if (!failed) {
        onSuccess?.();
        return;
      }
      if (isAtomCommandInterrupted(failed)) return;
      const error = squashAtomCommandFailure(failed);
      toastManager.add({
        title: failure.title,
        description: error instanceof Error ? localizeFixedMessage(error.message) : failure.description,
        type: "error",
      });
    })();
  };

  const saveKeybinding = (input: ServerUpsertKeybindingInput) => {
    const payload: ServerUpsertKeybindingInput = {
      command: input.command,
      key: input.key.trim(),
      ...(input.when?.trim() ? { when: input.when.trim() } : {}),
      ...(input.replace ? { replace: input.replace } : {}),
    };
    writeEverywhere(
      input.command,
      (environmentId) => upsertKeybinding({ environmentId, input: payload }),
      { title: gt("Unable to save keybinding"), description: gt("The keybinding was not saved.") },
      onSaved,
    );
  };

  const removeKeybinding = (row: KeybindingRow) =>
    writeEverywhere(
      row.command,
      (environmentId) => removeKeybindingMutation({ environmentId, input: rowKeybindingTarget(row) }),
      { title: gt("Unable to remove keybinding"), description: gt("The keybinding was not removed.") },
    );

  const unassignKeybinding = (row: KeybindingRow) => {
    if (row.source !== "Default") return;
    saveKeybinding({
      command: row.command,
      key: row.key,
      when: "false",
      replace: rowKeybindingTarget(row),
    });
  };

  const resetKeybinding = (row: KeybindingRow) => {
    if (!row.defaultKey) return;
    saveKeybinding({
      command: row.command,
      key: row.defaultKey,
      when: row.defaultWhen.trim().length > 0 ? row.defaultWhen : undefined,
      replace: rowKeybindingTarget(row),
    });
  };

  return { savingCommand, saveKeybinding, removeKeybinding, unassignKeybinding, resetKeybinding };
}
