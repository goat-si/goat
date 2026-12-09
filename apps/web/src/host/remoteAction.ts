/** A remote thread action this machine's host does not forward (yet). `forwards` is the host status flag that gates it
 * (remoteThreadCommands, remoteSideChatFork): null while no host status has arrived, false or absent once an older
 * GOAT 2 here has said it does not forward it (current hosts always send true). */
export function remoteActionDetail(label: string, machine: { readonly name: string }, forwards: boolean | null | undefined): string {
  return forwards === null
    ? `${label} on ${machine.name} waits for GOAT 2 on this machine to report what it forwards`
    : `${label} on ${machine.name} needs a newer GOAT 2 on this machine`;
}

/** Project settings of a remote thread: no host forwards it, and Settings > Projects edits this machine's projects only
 * (settingsScope.tsx SETTINGS_DEVICE_ONLY_PATHS). */
export function remoteProjectSettingsDetail(label: string, machine: { readonly name: string }): string {
  return `${label} on ${machine.name} isn't available yet · Settings > Projects lists this machine's projects only`;
}
