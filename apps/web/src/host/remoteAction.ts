/** A remote thread action this machine's host does not forward (yet). `forwards` is the host status flag that gates it
 * (remoteThreadCommands, remoteSideChatFork): null while no host status has arrived, false or absent once an older
 * GOAT 2 here has said it does not forward it (current hosts always send true). */
import { webT } from "../i18n/index.ts";
export function remoteActionDetail(label: string, machine: { readonly name: string }, forwards: boolean | null | undefined): string {
  return forwards === null
    ? webT("thread.remote.waits", { action: label, machine: machine.name })
    : webT("thread.remote.needsUpdate", { action: label, machine: machine.name });
}

/** Project settings of a remote thread: no host forwards it, and Settings > Projects edits this machine's projects only
 * (settingsScope.tsx SETTINGS_DEVICE_ONLY_PATHS). */
export function remoteProjectSettingsDetail(label: string, machine: { readonly name: string }): string {
  return webT("thread.remote.projectSettings", { action: label, machine: machine.name });
}
