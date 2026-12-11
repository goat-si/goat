import type { EnvironmentId, RemoteLaunch, ThreadId } from "@goat2/contracts";
import type {
  PresentedRemoteLaunch as ClientPresentedRemoteLaunch,
  RemoteLaunchHostGroup as ClientRemoteLaunchHostGroup,
  RemoteLaunchShell as ClientRemoteLaunchShell,
} from "@goat2/client/remote-launches";

// Moved to @goat2/client (Cut 3C). Its types are generic over the ids and the launch record; v1
// callers keep this path and these branded forms.
export { findRemoteShell, presentRemoteLaunches } from "@goat2/client/remote-launches";

export type RemoteLaunchShell = ClientRemoteLaunchShell<EnvironmentId, ThreadId>;
export type PresentedRemoteLaunch = ClientPresentedRemoteLaunch<
  EnvironmentId,
  ThreadId,
  RemoteLaunch
>;
export type RemoteLaunchHostGroup = ClientRemoteLaunchHostGroup<
  EnvironmentId,
  ThreadId,
  RemoteLaunch
>;
