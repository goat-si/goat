import "./i18n/groups/settings.ts";
import { useLatestRef } from "./lib/useLatest";
// Machine-scoped rows from StorageSettings.tsx:561-750 @ 916b5ccc1b2 (keep-when row :707-750, labels :182-186).
// Project-scope controls are omitted: GOAT 2 has no per-project cleanup UI yet.
import { useRef, useState, type ReactNode } from "react";
import { msg, useGT, useMessages } from "gt-react";
import { useWebT } from "./i18n/index.ts";
import { StorageCleanupSettings, type StorageCleanupSettingsPatch } from "@goat2/contracts";
import * as Schema from "effect/Schema";
import * as Option from "effect/Option";
import { WorktreeRetentionRows } from "./components/settings/WorktreeRetentionRows";
import { RetentionControl } from "./components/settings/RetentionControl";
import { SettingsRow, SettingsSection } from "./components/settings/settingsLayout";
import { Switch } from "./components/ui/switch";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "./components/ui/select";
import { V1Boundary } from "./V1Boundary";
import { useHostSettingsFeed } from "./hostSettingsFeed";

// v1 StorageSettings.tsx:182-186.
const KEEP_WHEN_LABELS = {
  "any-local-files": msg("Any local files"),
  "uncommitted-changes": msg("Uncommitted changes"),
  "tracked-changes": msg("Edited tracked files"),
} as const;
type KeepWhen = keyof typeof KEEP_WHEN_LABELS;
const isKeepWhen = (value: string): value is KeepWhen => value === "any-local-files" || value === "uncommitted-changes" || value === "tracked-changes";

const decodeStorageCleanup = Schema.decodeUnknownOption(StorageCleanupSettings);

function WorktreeRows({ leadingRow }: { readonly leadingRow?: ReactNode }) {
  const gt = useGT();
  const m = useMessages();
  const webT = useWebT();
  const [errors, setErrors] = useState<Partial<Record<keyof StorageCleanupSettings, string>>>({});
  const revision = useRef(0);
  const { client, liveSettings, setLiveSettings, status, scopeGeneration, savePatch } = useHostSettingsFeed({
    onReset: () => { revision.current++; setErrors({}); },
    onLiveFrame: () => { revision.current++; setErrors({}); },
  });
  const currentClient = useLatestRef(client);
  const currentScopeGen = useLatestRef(scopeGeneration);
  if (status !== "live" || !liveSettings || !client) return null;
  // A storageCleanup this client cannot read (a newer host's field, a partial object) leaves this section out; it never
  // throws during render, which would take the whole settings screen down (lane F review P3 on ba16aa142).
  const decoded = decodeStorageCleanup(liveSettings.storageCleanup);
  if (Option.isNone(decoded)) return null;
  const storedKeepWhen = liveSettings.storageCleanup.worktreeKeepWhen;
  const keepWhen: KeepWhen | null = isKeepWhen(storedKeepWhen) ? storedKeepWhen : null;

  const update = (patch: typeof StorageCleanupSettingsPatch.Type, options?: { onFailed?: () => void }) => {
    const atStart = revision.current;
    const startGen = currentScopeGen.current;
    const keys = Object.keys(patch) as Array<keyof StorageCleanupSettings>;
    void savePatch({ storageCleanup: patch }).then((result) => {
      if (currentClient.current !== client || currentScopeGen.current !== startGen) return;
      if (!result.ok) {
        const message = result.error || webT("settings.storage.worktreeCleanupFailed");
        setErrors((previous) => ({ ...previous, ...Object.fromEntries(keys.map((key) => [key, message])) }));
        options?.onFailed?.();
        return;
      }
      if (revision.current === atStart) setLiveSettings((previous) => previous && ({ ...previous, storageCleanup: { ...previous.storageCleanup, ...patch } }));
    }).catch((error: unknown) => {
      if (currentClient.current !== client || currentScopeGen.current !== startGen) return;
      const message = error instanceof Error ? error.message : String(error);
      setErrors((previous) => ({ ...previous, ...Object.fromEntries(keys.map((key) => [key, message])) }));
      options?.onFailed?.();
    });
  };
  return <SettingsSection id="storage-worktrees" title={gt("Worktrees")}>
    {leadingRow}
    <WorktreeRetentionRows settings={decoded.value} isProjectScope={false} status={(key) => errors[key]} updateWorktree={update} update={update} />
    <SettingsRow title={gt("Delete worktrees with deleted threads")} status={errors.worktreeOnDelete} description={gt("Remove unused worktrees when active or archived threads are deleted.")} serverScoped control={<Switch aria-label={gt("Delete worktrees with deleted threads")} checked={liveSettings.storageCleanup.worktreeOnDelete} onCheckedChange={(worktreeOnDelete) => update({ worktreeOnDelete })} />} />
    <SettingsRow title={gt("Clean up worktrees unused for")} status={errors.worktreeAfterDays} description={gt("Remove worktrees after their threads have been inactive for this many days. Worktrees with commits that are not merged stay. Branches and thread history are kept.")} serverScoped control={<RetentionControl label={gt("Clean up worktrees unused for")} value={liveSettings.storageCleanup.worktreeAfterDays} onChange={(worktreeAfterDays, onFailed) => update({ worktreeAfterDays }, { onFailed })} />} />
    <SettingsRow title={gt("Delete settled worktrees")} status={errors.worktreeSettledAfterDays} description={gt("Remove worktrees this many days after their thread settles. Set 0 days to remove them at the next cleanup. Worktrees with commits that are not merged stay. Branches and thread history are kept.")} serverScoped control={<RetentionControl label={gt("Delete settled worktrees")} value={liveSettings.storageCleanup.worktreeSettledAfterDays} minimum={0} onChange={(worktreeSettledAfterDays, onFailed) => update({ worktreeSettledAfterDays }, { onFailed })} />} />
    <SettingsRow title={gt("Delete merged worktrees")} status={errors.worktreeOnMerge} description={gt("Remove worktrees whose pull request is merged and whose commits are included in the default branch.")} serverScoped control={<Switch aria-label={gt("Delete merged worktrees")} checked={liveSettings.storageCleanup.worktreeOnMerge} onCheckedChange={(worktreeOnMerge) => update({ worktreeOnMerge })} />} />
    <SettingsRow title={gt("Delete unchanged worktrees")} status={errors.worktreeUnchanged} description={gt("Remove worktrees with no commits beyond the default branch.")} serverScoped control={<Switch aria-label={gt("Delete unchanged worktrees")} checked={liveSettings.storageCleanup.worktreeUnchanged} onCheckedChange={(worktreeUnchanged) => update({ worktreeUnchanged })} />} />
    {/* v1 StorageSettings.tsx:707-750; v1 shows it when the server runs cleanup (storageCleanupRun): goat2-host applies
        worktreeKeepWhen, so it is always live here. A value this client does not know shows no selection. */}
    <SettingsRow
      title={gt("Keep worktrees with local changes")}
      status={errors.worktreeKeepWhen}
      description={
        keepWhen === "any-local-files"
          ? gt("Includes ignored files, except node_modules.")
          : keepWhen === "tracked-changes"
            ? gt("Deletes untracked and ignored files, including .env.")
            : gt("Keeps edits and untracked files unless snapshots are enabled. Deletes ignored files, including .env.")
      }
      serverScoped
      control={
        <Select
          value={keepWhen}
          onValueChange={(next) => {
            if (next === "any-local-files" || next === "uncommitted-changes" || next === "tracked-changes") update({ worktreeKeepWhen: next });
          }}
        >
          <SelectTrigger size="sm" aria-label={gt("Keep worktrees with local changes")}>
            <SelectValue>{keepWhen === null ? null : m(KEEP_WHEN_LABELS[keepWhen])}</SelectValue>
          </SelectTrigger>
          <SelectPopup align="end" alignItemWithTrigger={false}>
            <SelectItem value="any-local-files">{gt("Any local files")}</SelectItem>
            <SelectItem value="uncommitted-changes">{gt("Uncommitted changes")}</SelectItem>
            <SelectItem value="tracked-changes">{gt("Edited tracked files")}</SelectItem>
          </SelectPopup>
        </Select>
      }
    />
  </SettingsSection>;
}

export function V1WorktreeSettingsSection({ leadingRow }: { readonly leadingRow?: ReactNode } = {}) {
  return <V1Boundary><WorktreeRows leadingRow={leadingRow} /></V1Boundary>;
}
