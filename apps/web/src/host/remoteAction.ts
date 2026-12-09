/** A remote thread action this machine's host does not forward: current hosts forward them all (host_status
 * remoteThreadCommands, remoteSideChatFork), so only an older GOAT 2 here refuses. */
export function remoteActionDetail(label: string, machine: { readonly name: string }): string {
  return `${label} on ${machine.name} needs a newer GOAT 2 on this machine`;
}

/** Project settings of a remote thread: no host forwards it, and Settings > Projects edits this machine's projects only
 * (settingsScope.tsx SETTINGS_DEVICE_ONLY_PATHS). */
export function remoteProjectSettingsDetail(label: string, machine: { readonly name: string }): string {
  return `${label} on ${machine.name} isn't available yet · Settings > Projects lists this machine's projects only`;
}
