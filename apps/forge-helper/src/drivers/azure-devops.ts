import { driver } from "../../v1/packages/source-control-azure-devops/src/server/driver.ts";
import { ForgeError } from "../protocol.ts";
import type { ProviderAdapterFactory } from "./types.ts";

/**
 * The pinned provider reads via az and its ambient login; neither the exact admitted snapshot nor
 * its redirect behavior is bound to those processes. Construct the real driver, but fail closed
 * until a snapshot-bound same-origin transport has an activation proof.
 */
export const createAzureDevOpsAdapter: ProviderAdapterFactory = async (runtime) => {
  await runtime.build(driver.make);
  const unavailable = async (signal: AbortSignal): Promise<never> => {
    throw new ForgeError(signal.aborted ? "cancelled" : "unavailable");
  };
  return {
    kind: "azure-devops",
    async status(_request, signal) {
      if (signal.aborted) throw new ForgeError("cancelled");
      return { kind: "azure-devops", label: "Azure DevOps", status: "missing", version: null,
        installHint: "Azure DevOps reads require a credential-bound transport.",
        detail: "Azure DevOps reads are unavailable until credential-bound transport is verified.",
        auth: { status: "unknown", account: null, host: null, detail: null } };
    },
    getPullRequest: (_key, _credential, signal) => unavailable(signal),
    getPullRequestDetail: (_key, _credential, signal) => unavailable(signal),
  };
};
