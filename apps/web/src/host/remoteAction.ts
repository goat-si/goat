import { t, type WebTranslationKey } from "../i18n";

const actionKeys: Readonly<Record<string, WebTranslationKey>> = {
  pin: "remote.action.pin", unpin: "remote.action.unpin",
  settle: "remote.action.settle", unsettle: "remote.action.unsettle",
  snooze: "remote.action.snooze", unsnooze: "remote.action.unsnooze",
  "auto-settle": "remote.action.autoSettle", rename: "remote.action.rename",
  "regenerate-title": "remote.action.regenerateTitle", archive: "remote.action.archive",
  delete: "remote.action.delete", fork: "remote.action.fork",
  "fork:current": "remote.action.fork", "fork:worktree": "remote.action.forkWorktree",
  "new-thread-on-branch": "remote.action.newThreadOnBranch",
  // Existing shortcut and palette callers use English labels; menu callers should use stable IDs.
  "Pin thread": "remote.action.pin", "Unpin thread": "remote.action.unpin",
  "Mark done": "remote.action.settle", Reopen: "remote.action.unsettle",
  "Rename thread": "remote.action.rename", "Fork thread": "remote.action.fork",
  "Fork thread in same worktree": "remote.action.fork",
  "Fork thread in new worktree": "remote.action.forkWorktree",
  Snooze: "remote.action.snooze", "Wake thread": "remote.action.unsnooze",
  "Auto-settle behavior": "remote.action.autoSettle", "Regenerate title": "remote.action.regenerateTitle",
  "Archive thread": "remote.action.archive", Delete: "remote.action.delete",
};

type RemoteMachine = { readonly name: string; readonly nodeId?: string };
const machineName = (machine: RemoteMachine) => machine.name.trim() || machine.nodeId || machine.name;

export function remoteActionCaption(machine: RemoteMachine): string {
  return t("remote.action.caption", { machine: machineName(machine) });
}

export function remoteActionDetail(action: string, machine: RemoteMachine): string {
  const id = action.startsWith("snooze:") ? "snooze"
    : action.startsWith("auto-settle:") ? "auto-settle"
    : action.startsWith("New thread on ") ? "new-thread-on-branch" : action;
  const key = actionKeys[id];
  return key ? t(key, { machine: machineName(machine) }) : remoteActionCaption(machine);
}
