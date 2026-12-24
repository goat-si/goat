import { useGT, useLocale } from "gt-react";
import { WORKTREE_CLEANUP_OFF } from "@goat2/contracts";
import { useAtomValue } from "@effect/atom-react";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
  type AtomCommandResult,
} from "~/lib/atomCommands.ts";
import type { EnvironmentId, WorktreeCleanupPreview } from "@goat2/contracts";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import { Button } from "../ui/button";
import { toastManager } from "../ui/toast";
import { SettingsGroup } from "./SettingsGroup";
import { SettingsRow } from "./settingsLayout";
import { useWebT } from "~/settings/webI18n";
import { localizeHostError } from "../../i18n/hostErrors.ts";

export function WorktreeCleanupPreviewPanel({
  environmentId,
  preview,
}: {
  environmentId: EnvironmentId;
  preview: WorktreeCleanupPreview;
}) {
  const gt = useGT();
  const locale = useLocale();
  const canRespond = useAtomValue(
    serverEnvironment.respondWorktreeCleanupPreview.permissionAtom(environmentId),
  );
  const canUpdate = useAtomValue(serverEnvironment.updateSettings.permissionAtom(environmentId));
  const respond = useAtomCommand(serverEnvironment.respondWorktreeCleanupPreview);
  const update = useAtomCommand(serverEnvironment.updateSettings);
  // GOAT 2: the host answers a confirm when the whole run is done; until then the run shows here and cannot start twice.
  const webT = useWebT();
  const running = useAtomValue(
    serverEnvironment.worktreeCleanupConfirming({ environmentId, input: { previewId: preview.id } }),
  );
  // Lane WC: the host's progress for the run, when it reports one.
  const progress = useAtomValue(serverEnvironment.worktreeCleanupRun({ environmentId, input: {} }));
  return (
    <SettingsGroup>
      <SettingsRow
        title={gt("Worktree cleanup preview")}
        description={
          <span>
            {preview.plannedCount === 1
              ? gt("1 worktree matches the cleanup rules below.")
              : gt("{count} worktrees match the cleanup rules below.", {
                  count: preview.plannedCount,
                })}{" "}
            {gt(
              "A snapshot of any uncommitted changes is saved first, and you can restore a worktree from its thread.",
            )}{" "}
            {running
              ? progress && progress.total > 0
                ? webT("settings.storage.cleanupProgress", {
                    checked: Math.min(progress.checked, progress.total),
                    total: progress.total,
                  })
                : webT("settings.storage.cleanupRunningDetail")
              : preview.activatesAt
                ? gt("Cleanup starts {time}.", { time: relativeStart(preview.activatesAt, locale) })
                : gt("Cleanup starts when you confirm.")}
          </span>
        }
        control={
          <div className="flex gap-2">
            <Button
              size="sm"
              disabled={!canRespond || running}
              aria-busy={running || undefined}
              onClick={() =>
                void respond({
                  environmentId,
                  input: { previewId: preview.id, response: "confirm" },
                }).then(showFailure(gt("Could not start worktree cleanup")))
              }
            >
              {running ? webT("settings.storage.cleanupRunning") : gt("Clean up now")}
            </Button>
            <Button
              size="sm"
              variant="outline"
              disabled={!canUpdate}
              onClick={() =>
                void update({
                  environmentId,
                  input: {
                    patch: {
                      storageCleanup: WORKTREE_CLEANUP_OFF,
                    },
                  },
                }).then(showFailure(gt("Could not turn off worktree cleanup")))
              }
            >
              {gt("Turn off")}
            </Button>
          </div>
        }
      />
    </SettingsGroup>
  );
}

function relativeStart(isoDate: string, locale: string) {
  const hours = Math.ceil((Date.parse(isoDate) - Date.now()) / 3_600_000);
  const format = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  if (hours <= 0) return format.format(0, "second");
  return hours < 24 ? format.format(hours, "hour") : format.format(Math.ceil(hours / 24), "day");
}

const showFailure = (title: string) => (result: AtomCommandResult<unknown, unknown>) => {
  if (result._tag !== "Failure" || isAtomCommandInterrupted(result)) return;
  const error = squashAtomCommandFailure(result);
  toastManager.add({
    type: "error",
    title,
    description: localizeHostError(error instanceof Error ? error.message : String(error)),
  });
};
