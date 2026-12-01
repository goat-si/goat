// Machine-scoped rows from StorageSettings.tsx:561-695 @ 916b5ccc1b2.
// The directory row and project-scope controls are omitted: GOAT 2 has no per-project cleanup UI yet.
import { useRef, useState } from "react";
import { useGT } from "gt-react";
import { StorageCleanupSettings, type StorageCleanupSettingsPatch } from "@goat/contracts";
import * as Schema from "effect/Schema";
import * as Option from "effect/Option";
import { WorktreeRetentionRows } from "../../components/settings/WorktreeRetentionRows";
import { RetentionControl } from "../../components/settings/RetentionControl";
import { SettingsRow, SettingsSection } from "../../components/settings/settingsLayout";
import { Switch } from "../../components/ui/switch";
import { V1Boundary } from "../V1Boundary";
import { useHostSettingsFeed } from "./hostSettingsFeed";

const decodeStorageCleanup = Schema.decodeUnknownOption(StorageCleanupSettings);

function WorktreeRows() {
  const gt = useGT();
  const [errors, setErrors] = useState<Partial<Record<keyof StorageCleanupSettings, string>>>({});
  const revision = useRef(0);
  const { client, liveSettings, setLiveSettings, status } = useHostSettingsFeed({
    onReset: () => { revision.current++; setErrors({}); },
    onLiveFrame: () => { revision.current++; setErrors({}); },
  });
  const currentClient = useRef(client);
  currentClient.current = client;
  if (status !== "live" || !liveSettings || !client) return null;
  // A storageCleanup this client cannot read (a newer host's field, a partial object) leaves this section out; it never
  // throws during render, which would take the whole settings screen down (lane F review P3 on ba16aa142).
  const decoded = decodeStorageCleanup(liveSettings.storageCleanup);
  if (Option.isNone(decoded)) return null;

  const update = (patch: typeof StorageCleanupSettingsPatch.Type, options?: { onFailed?: () => void }) => {
    const atStart = revision.current;
    const keys = Object.keys(patch) as Array<keyof StorageCleanupSettings>;
    void client.updateStorageCleanupSettings(patch).then((result) => {
      if (currentClient.current !== client) return;
      if (!result.ok) {
        const message = result.error?.message ?? "Worktree cleanup settings failed.";
        setErrors((previous) => ({ ...previous, ...Object.fromEntries(keys.map((key) => [key, message])) }));
        options?.onFailed?.();
        return;
      }
      if (revision.current === atStart) setLiveSettings((previous) => previous && ({ ...previous, storageCleanup: { ...previous.storageCleanup, ...patch } }));
    }).catch((error: unknown) => {
      if (currentClient.current !== client) return;
      const message = error instanceof Error ? error.message : String(error);
      setErrors((previous) => ({ ...previous, ...Object.fromEntries(keys.map((key) => [key, message])) }));
      options?.onFailed?.();
    });
  };
  return <SettingsSection id="storage-worktrees" title={gt("Worktrees")}>
    <WorktreeRetentionRows settings={decoded.value} isProjectScope={false} status={(key) => errors[key]} updateWorktree={update} update={update} />
    <SettingsRow title={gt("Delete worktrees with deleted threads")} status={errors.worktreeOnDelete} description={gt("Remove unused worktrees when active or archived threads are deleted.")} serverScoped control={<Switch aria-label={gt("Delete worktrees with deleted threads")} checked={liveSettings.storageCleanup.worktreeOnDelete} onCheckedChange={(worktreeOnDelete) => update({ worktreeOnDelete })} />} />
    <SettingsRow title={gt("Clean up worktrees unused for")} status={errors.worktreeAfterDays} description={gt("Remove worktrees after their threads have been inactive for this many days. Worktrees with commits that are not merged stay. Branches and thread history are kept.")} serverScoped control={<RetentionControl label={gt("Clean up worktrees unused for")} value={liveSettings.storageCleanup.worktreeAfterDays} onChange={(worktreeAfterDays, onFailed) => update({ worktreeAfterDays }, { onFailed })} />} />
    <SettingsRow title={gt("Delete settled worktrees")} status={errors.worktreeSettledAfterDays} description={gt("Remove worktrees this many days after their thread settles. Set 0 days to remove them at the next cleanup. Worktrees with commits that are not merged stay. Branches and thread history are kept.")} serverScoped control={<RetentionControl label={gt("Delete settled worktrees")} value={liveSettings.storageCleanup.worktreeSettledAfterDays} minimum={0} onChange={(worktreeSettledAfterDays, onFailed) => update({ worktreeSettledAfterDays }, { onFailed })} />} />
    <SettingsRow title={gt("Delete merged worktrees")} status={errors.worktreeOnMerge} description={gt("Remove worktrees whose pull request is merged and whose commits are included in the default branch.")} serverScoped control={<Switch aria-label={gt("Delete merged worktrees")} checked={liveSettings.storageCleanup.worktreeOnMerge} onCheckedChange={(worktreeOnMerge) => update({ worktreeOnMerge })} />} />
    <SettingsRow title={gt("Delete unchanged worktrees")} status={errors.worktreeUnchanged} description={gt("Remove worktrees with no commits beyond the default branch.")} serverScoped control={<Switch aria-label={gt("Delete unchanged worktrees")} checked={liveSettings.storageCleanup.worktreeUnchanged} onCheckedChange={(worktreeUnchanged) => update({ worktreeUnchanged })} />} />
  </SettingsSection>;
}

export function V1WorktreeSettingsSection() {
  return <V1Boundary><WorktreeRows /></V1Boundary>;
}
