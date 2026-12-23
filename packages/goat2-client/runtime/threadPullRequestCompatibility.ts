import type { ExecutionEnvironmentCapabilities } from "@goat2/contracts";

type LinkingCapabilities = Pick<
  ExecutionEnvironmentCapabilities,
  "threadPullRequests" | "threadPullRequestLinking"
>;

export function threadPullRequestLinkMode(capabilities: LinkingCapabilities | null | undefined) {
  return capabilities?.threadPullRequests === true
    ? "multiple"
    : capabilities?.threadPullRequestLinking === true
      ? "single"
      : "unsupported";
}
