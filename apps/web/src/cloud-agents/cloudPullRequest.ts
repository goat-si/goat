// The pull request a session names, as a link of its row. The provider says that there is one, and nothing about what became of it.
import type { CloudAgentSessionState } from "@goat2/contracts-rs";
import type { Goat2SidebarCard } from "../sidebar/cardShell.ts";
import { pageUrl } from "./cloudGate.ts";

export function pullRequestOf(session: Pick<CloudAgentSessionState, "pullRequestUrl">): NonNullable<Goat2SidebarCard["pullRequestLinks"]>[number] | null {
  const page = pageUrl(session.pullRequestUrl);
  const [, host, repository, number] = page?.match(/^https:\/\/([^/]+)\/([^/]+\/[^/]+)\/pull\/(\d+)\/?$/) ?? [];
  return page && host && repository && number ? { host, repository, number: Number(number), url: page } : null;
}
