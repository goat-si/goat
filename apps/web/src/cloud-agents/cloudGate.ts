// What a preflight answer means for Send. An answer this version does not know never counts as reachable.
import type { CloudAgentRepoPreflight, CloudAgentRepoResult } from "@goat2/contracts-rs";
import type { WebTranslationKey } from "../i18n/index.ts";
import { safeHttpUrl } from "../lib/safeHttpUrl.ts";
import "../i18n/groups/cloudAgents.ts";

/** start: goes out. confirm: a person has to say so once more. handoff: the branch has to be pushed first. blocked: nothing starts. */
export type GateVerdict = "start" | "confirm" | "handoff" | "blocked";
export type GateAction = "open_page" | "check_again" | "without_repository" | "start_anyway";

export interface GateView {
  readonly verdict: GateVerdict;
  readonly title: WebTranslationKey;
  readonly help: WebTranslationKey | null;
  readonly actions: ReadonlyArray<GateAction>;
  readonly pageUrl: string | null;
  readonly repository: string | null;
}

interface Rule { readonly verdict: GateVerdict; readonly title: WebTranslationKey; readonly help: WebTranslationKey | null; readonly actions: ReadonlyArray<GateAction> }

const UNVERIFIED: Rule = { verdict: "confirm", title: "cloudAgents.gate.unverified", help: "cloudAgents.gate.unverifiedHelp", actions: ["check_again", "start_anyway"] };
const RULES: Readonly<Record<string, Rule>> = {
  accessible: { verdict: "start", title: "cloudAgents.gate.accessible", help: null, actions: [] },
  reauth_or_install_needed: { verdict: "blocked", title: "cloudAgents.gate.install", help: "cloudAgents.gate.installHelp", actions: ["open_page", "check_again"] },
  sso_authorization_required: { verdict: "blocked", title: "cloudAgents.gate.sso", help: "cloudAgents.gate.ssoHelp", actions: ["open_page", "check_again"] },
  org_mismatch_or_restricted: { verdict: "blocked", title: "cloudAgents.gate.org", help: "cloudAgents.gate.orgHelp", actions: ["open_page", "check_again"] },
  no_github_remote: { verdict: "blocked", title: "cloudAgents.gate.noGithub", help: "cloudAgents.gate.noGithubHelp", actions: ["without_repository"] },
  branch_not_on_remote: { verdict: "handoff", title: "cloudAgents.gate.branch", help: "cloudAgents.gate.branchHelp", actions: ["check_again"] },
  scratch_only: { verdict: "blocked", title: "cloudAgents.gate.scratch", help: "cloudAgents.gate.scratchHelp", actions: ["without_repository"] },
};
/** The most limiting repository decides. */
const ORDER: ReadonlyArray<GateVerdict> = ["blocked", "handoff", "confirm", "start"];

/** An address a person can open: https and without user info. */
export function pageUrl(url: string | null | undefined): string | null {
  const safe = url ? safeHttpUrl(url) : null;
  if (!safe) return null;
  const parsed = new URL(safe);
  return parsed.protocol === "https:" && !parsed.username && !parsed.password ? parsed.href : null;
}

function viewOf(result: CloudAgentRepoResult): GateView {
  const rule = Object.hasOwn(RULES, result.access) ? RULES[result.access] ?? UNVERIFIED : UNVERIFIED;
  const url = pageUrl(result.actionUrl);
  return { ...rule, actions: rule.actions.filter((action) => action !== "open_page" || url !== null), pageUrl: url, repository: result.repository ?? null };
}

export function gateView(preflight: Pick<CloudAgentRepoPreflight, "repoResults">): GateView {
  const views = preflight.repoResults.map(viewOf);
  for (const verdict of ORDER) {
    const view = views.find((candidate) => candidate.verdict === verdict);
    if (view) return view;
  }
  return { ...UNVERIFIED, pageUrl: null, repository: null };
}
