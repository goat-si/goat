import { WORKTREE_CLEANUP_OFF } from "@goat2/contracts";
import { useAtomValue } from "@effect/atom-react";
import {
  type AtomCommandResult,
  isAtomCommandInterrupted,
} from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId, StorageCleanupSettings } from "@goat2/contracts";
import { useEffect, useRef, useState } from "react";
import { TextInput, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import { SettingsActionRow } from "./components/SettingsActionRow";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";
import { commandFailureText } from "../../lib/commandFailureText";
import { useSafeGT } from "../../i18n/safeGT";

function NumberRow({
  label,
  value,
  maximum,
  disabled,
  emptyLabel,
  onSave,
}: {
  readonly label: string;
  readonly value: number | null;
  readonly maximum: number;
  readonly disabled: boolean;
  readonly emptyLabel?: string;
  readonly onSave: (value: number | null) => Promise<boolean>;
}) {
  const gt = useSafeGT();
  const resolvedEmptyLabel = emptyLabel ?? gt("Off");
  // Null shows the saved value. A newer saved value replaces the draft only outside the field.
  const [draft, setDraft] = useState<string | null>(null);
  const [focused, setFocused] = useState(false);
  const [savedValue, setSavedValue] = useState(value);
  if (!focused && savedValue !== value) {
    setSavedValue(value);
    setDraft(null);
  }
  const pending = useRef<{ readonly id: number; readonly value: number | null }[]>([]);
  const lastSubmission = useRef(0);
  const typedSinceSubmission = useRef(false);
  const shown = draft ?? (value === null ? "" : String(value));
  const endEditing = () => {
    setFocused(false);
    if (draft === null) return;
    const inFlight = pending.current.at(-1);
    const next = draft.trim() === "" ? null : Number(draft);
    if (next === (inFlight ? inFlight.value : value)) {
      // The same number as the newest save still in flight, or as the saved one: nothing to send.
      typedSinceSubmission.current = false;
      if (!inFlight) setDraft(null);
      return;
    }
    if (next !== null && !(Number.isInteger(next) && next >= 1 && next <= maximum)) {
      typedSinceSubmission.current = false;
      setDraft(inFlight ? String(inFlight.value ?? "") : null);
      return;
    }
    const id = ++lastSubmission.current;
    pending.current = [...pending.current, { id, value: next }];
    typedSinceSubmission.current = false;
    setSavedValue(value);
    void onSave(next).then((saved) => {
      pending.current = pending.current.filter((entry) => entry.id !== id);
      if (!saved && id === lastSubmission.current && !typedSinceSubmission.current) setDraft(null);
    });
  };
  return (
    <View className="gap-2 p-4">
      <Text>{label}</Text>
      <TextInput
        accessibilityLabel={label}
        keyboardType="number-pad"
        editable={!disabled}
        value={shown}
        placeholder={resolvedEmptyLabel}
        onFocus={() => setFocused(true)}
        onChangeText={(text) => {
          typedSinceSubmission.current = true;
          setDraft(text);
        }}
        onEndEditing={endEditing}
      />
    </View>
  );
}

export function WorktreeCleanupSection({
  environmentId,
  settings,
}: {
  readonly environmentId: EnvironmentId;
  readonly settings: StorageCleanupSettings;
}) {
  const gt = useSafeGT();
  const allowed = useAtomValue(serverEnvironment.updateSettings.permissionAtom(environmentId));
  const report = useAtomValue(serverEnvironment.storageCleanupReport({ environmentId, input: {} }));
  const update = useAtomCommand(serverEnvironment.updateSettings);
  const respond = useAtomCommand(serverEnvironment.respondWorktreeCleanupPreview);
  const preview = report._tag === "Success" ? report.value?.worktreePreview : undefined;
  const previewId = preview?.id;
  const seenAt = preview?.seenAt;
  // oxlint-disable-next-line goat/react-effect-budget -- Record that this server preview was displayed.
  useEffect(() => {
    if (previewId !== undefined && seenAt === null)
      void respond({ environmentId, input: { previewId, response: "seen" } });
  }, [environmentId, previewId, seenAt, respond]);
  const run = async (
    title: string,
    action: () => Promise<AtomCommandResult<unknown, unknown>>,
  ): Promise<boolean> => {
    const result = await action();
    if (result._tag !== "Failure") return true;
    if (!isAtomCommandInterrupted(result)) Dialog.alert(title, commandFailureText(result));
    return false;
  };
  const write = (patch: Partial<StorageCleanupSettings>) =>
    run(gt("Could not save settings"), () =>
      update({ environmentId, input: { patch: { storageCleanup: patch } } }),
    );
  return (
    <SettingsSection title={gt("Worktree cleanup")}>
      <NumberRow
        label={gt("Keep most recent worktrees")}
        value={settings.worktreeKeepRecent}
        maximum={1000}
        disabled={!allowed}
        onSave={(value) => write({ worktreeKeepRecent: value })}
      />
      <NumberRow
        label={gt("Clean up after unused days")}
        value={settings.worktreeAfterDays}
        maximum={3650}
        disabled={!allowed}
        onSave={(value) => write({ worktreeAfterDays: value })}
      />
      <SettingsSwitchRow
        label={gt("Clean up when archived")}
        value={settings.worktreeOnArchive}
        disabled={!allowed}
        onValueChange={(value) => void write({ worktreeOnArchive: value })}
      />
      <SettingsSwitchRow
        label={gt("Clean up worktrees with uncommitted changes")}
        subtitle={gt("A snapshot is saved first.")}
        value={settings.worktreeSnapshotChanges}
        disabled={!allowed}
        onValueChange={(value) => void write({ worktreeSnapshotChanges: value })}
      />
      <NumberRow
        label={gt("Keep snapshots for days")}
        value={settings.worktreeSnapshotDays}
        maximum={3650}
        disabled={!allowed}
        emptyLabel={gt("Until the thread is deleted")}
        onSave={(value) => write({ worktreeSnapshotDays: value })}
      />
      <SettingsSwitchRow
        label={gt("Preview before automatic cleanup")}
        subtitle={gt("Cleanup waits until you have seen what it would remove.")}
        value={settings.worktreeCleanupPreview}
        disabled={!allowed}
        onValueChange={(value) => void write({ worktreeCleanupPreview: value })}
      />
      {preview ? (
        <>
          <View className="p-4">
            <Text>
              {preview.plannedCount === 1
                ? gt("1 worktree is ready to clean up.")
                : gt("{count} worktrees are ready to clean up.", { count: preview.plannedCount })}
            </Text>
          </View>
          <SettingsActionRow
            label={gt("Clean up now")}
            disabled={!allowed}
            onPress={() =>
              void run(gt("Could not clean up worktrees"), () =>
                respond({ environmentId, input: { previewId: preview.id, response: "confirm" } }),
              )
            }
          />
          <SettingsActionRow
            label={gt("Turn off")}
            disabled={!allowed}
            onPress={() => void write(WORKTREE_CLEANUP_OFF)}
          />
        </>
      ) : null}
    </SettingsSection>
  );
}
