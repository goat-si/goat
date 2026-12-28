// The host's `remote*` capability flags (host_status): which frames naming another machine the connected host
// forwards to that machine. Web (apps/web HostClient) and the phone read them through this one
// extraction, so a flag the host adds reaches both clients at once and REMOTE_THREAD_OPS (@goat2/contracts-rs
// remoteThreadOp) sees the same set on each.
import type { HostFrame } from "@goat2/contracts-rs";

export type HostStatusFrame = Extract<HostFrame, { type: "host_status" }>;

/** Every boolean `remote*` field of host_status. */
export type RemoteHostCapabilityFlag = {
  [K in keyof HostStatusFrame]-?: K extends `remote${string}` ? (NonNullable<HostStatusFrame[K]> extends boolean ? K : never) : never;
}[keyof HostStatusFrame];

/** The `remote*` flags of one host_status: true only when the host sent the field as `true`. */
export type RemoteHostCapabilities = { readonly [K in RemoteHostCapabilityFlag]: boolean };

// Typed over the mapped type: a `remote*` field added to host_status without an entry here, or an entry for a field
// the contract no longer has, fails the typecheck.
const FLAGS: { readonly [K in RemoteHostCapabilityFlag]: true } = {
  remotePanels: true,
  remoteMarkRead: true,
  remoteThreadCommands: true,
  remoteDeleteArchive: true,
  remoteSideChatFork: true,
  remoteMoreThreadCommands: true,
  remoteThreadWorkspace: true,
  remoteRemoveWorktree: true,
  remoteWorktreeScripts: true,
  remoteConversationBranching: true,
  remoteMergeAndReceipts: true,
  remoteSettings: true,
  remoteProviderSetup: true,
  remoteProviderFlows: true,
  remoteStorage: true,
  remoteSourceControl: true,
  remoteComputerUse: true,
  remoteDevices: true,
  remoteBoard: true,
  remoteMemory: true,
  remoteSecrets: true,
  remoteBots: true,
  remoteRoutines: true,
  remoteFleetRouting: true,
  remoteUsageLedger: true,
  remoteSkillsMcp: true,
  remoteMcpEdit: true,
  remoteSecretAnswers: true,
  remoteAssets: true,
  remoteSkills: true,
  remoteProjects: true,
  remotePreview: true,
  remoteArtifacts: true,
  remoteArtifactLibrary: true,
  remoteThreadContext: true,
  remoteVault: true,
};

/** Every `remote*` flag of host_status, in contract order. */
export const REMOTE_HOST_CAPABILITY_FLAGS: readonly RemoteHostCapabilityFlag[] = Object.freeze(
  Object.keys(FLAGS) as RemoteHostCapabilityFlag[],
);

/**
 * The `remote*` capabilities of a host_status frame. A field that is absent (an older host), not a boolean, or false
 * reads as false; a null or undefined status (none yet) reads as all false. Callers that tell "no status yet" apart
 * keep `null` themselves instead of calling this.
 */
export function extractRemoteHostCapabilities(
  status: { readonly [K in RemoteHostCapabilityFlag]?: unknown } | null | undefined,
): RemoteHostCapabilities {
  const caps = {} as Record<RemoteHostCapabilityFlag, boolean>;
  for (const flag of REMOTE_HOST_CAPABILITY_FLAGS) caps[flag] = status?.[flag] === true;
  return caps;
}
