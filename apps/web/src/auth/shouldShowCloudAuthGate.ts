// Pure predicate for whether the Cloud Sign-In Gate must block the workspace.
// Kept decoupled from CloudAuthGate.tsx so Workspace.tsx can defer the gate UI chunk off every signed-in first frame.
import { isBlockingMeshJoinState, type CloudAccountStoreSnapshot } from "./cloudAccountClient.ts";

export function shouldShowCloudAuthGate(
  snap: CloudAccountStoreSnapshot,
  forceVisible: boolean,
): boolean {
  if (forceVisible) return true;
  if (snap.skippedLocal === true) return false;
  if (snap.data?.authenticated === true && snap.meshJoinCompleted === true) return true;
  if (snap.data === null) return snap.phase === "error";
  if (isBlockingMeshJoinState(snap.data.meshJoin?.state)) return true;
  if (!snap.data.authGateRequired) return false;
  if (!snap.data.authenticated) return true;
  return snap.data.earlyAccess?.tier === "waitlist" && snap.data.earlyAccess.relayAllowed === false;
}
