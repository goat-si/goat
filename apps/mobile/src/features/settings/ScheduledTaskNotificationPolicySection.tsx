import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { SelectRow } from "./ScheduledTaskFormFields";
import { offersImportantUpdates, type ScheduledTaskDraft } from "./scheduledTaskDraft";

export function ScheduledTaskNotificationPolicySection({
  draft,
  threadModes,
  disabled,
  onChange,
}: {
  draft: ScheduledTaskDraft;
  threadModes: boolean;
  disabled: boolean;
  /** A chosen policy replaces the reset notice. */
  onChange: (draft: ScheduledTaskDraft) => void;
}) {
  const gt = useSafeGT();
  const choices = [
    { id: "all_runs", title: gt("All runs") },
    { id: "failed_runs_only", title: gt("Failed runs only") },
    { id: "important_updates", title: gt("Important updates") },
  ];
  const label = choices.find((c) => c.id === draft.notificationPolicy)?.title;
  return (
    <>
      <SelectRow
        label={gt("Notifications")}
        value={label ?? gt("Unsupported policy (kept)")}
        borderTop
        actions={
          disabled
            ? []
            : choices
                .filter(
                  (c) => c.id !== "important_updates" || offersImportantUpdates(draft, threadModes),
                )
                .map((c) => ({ ...c, state: c.id === draft.notificationPolicy ? "on" : undefined }))
        }
        onSelect={(id) =>
          onChange({ ...draft, notificationPolicy: id, notificationPolicyReset: false })
        }
      />
      {draft.notificationPolicyReset ? (
        <Text className="px-4 pb-3 text-sm text-foreground-muted">
          {gt(
            "Notifications changed to All runs because Important updates requires an existing thread.",
          )}
        </Text>
      ) : null}
      {label === undefined ? (
        <Text className="px-4 pb-3 text-sm text-foreground-muted">
          {gt(
            "This environment uses a newer policy. It stays saved unless you choose another option.",
          )}
        </Text>
      ) : null}
    </>
  );
}
