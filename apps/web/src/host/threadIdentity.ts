// Thin re-export over `@goat2/client` threadIdentity: machine-scoped store keys and thread link resolution.
export {
  LOCAL_HOST_ENVIRONMENT_ID,
  THREAD_LINK_AMBIGUOUS,
  codexThreadLinkKey,
  findThreadCard,
  keyMachine,
  machineForNode,
  matchesThreadParent,
  resolveLauncherOwnerKey,
  resolveLauncherOwnerNode,
  resolveParentScope,
  resolveThreadLinkKey,
  resolveThreadOpenKey,
  threadKey,
  threadKeyNodeId,
  threadKeyParts,
} from "@goat2/client";
