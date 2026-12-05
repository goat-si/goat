// Lane goat2_pr_presentation_parity S2: a phone thread row shows the thread's linked pull requests as GOAT 1 does
// (v1 apps/mobile thread-list-v2-items.tsx:1014-1051 + thread-pr-presentation.ts @916b5ccc1b2), fed from the host's
// ThreadCard.pullRequests through the GOAT 2 shell projection.
import { presentThreadShell } from "@goat/client-runtime/state/shell";
import { EnvironmentId } from "@goat/contracts";
import { describe, expect, it } from "vite-plus/test";
import { projectShellSnapshot } from "../../../../packages/v1/client-runtime/src/goat2/shellProjection.ts";
import { resolveThreadPrBadgeAction, resolveThreadPrSource } from "./thread-pr-presentation";

type ThreadCard = Parameters<typeof projectShellSnapshot>[0][number];
const at = "2026-12-05T01:00:00Z";
type CardPr = NonNullable<ThreadCard["pullRequests"]>[number];
const pr = (number: number, state: string, o: Partial<CardPr> = {}): CardPr => ({ host: "github.com", repository: "goat-si/goat", number, url: "https://github.com/goat-si/goat/pull/" + number, state: state as CardPr["state"], title: "pr " + number, headBranch: "h" + number, baseBranch: "goat2", isDraft: false, linkedAt: at, ...o });
const card = (id: string, pullRequests?: CardPr[]): ThreadCard => ({
  id, kind: "human", title: id, projectId: null, botId: null, parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "model" }, runtimeMode: "full-access", cwd: "/work/repo" },
  engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "answer", children: { total: 0, running: 0, needsYou: 0 }, followUpMode: "steer", archivedAt: null, updatedAt: at, epoch: "epoch", appliedSeq: 7, cardSeq: 1,
  ...(pullRequests ? { pullRequests } : {}),
} as ThreadCard);
const CAPS = { threadPullRequests: true, threadPullRequestLinking: true };

function rowBadge(c: ThreadCard) {
  const shell = presentThreadShell(EnvironmentId.make("host"), projectShellSnapshot([c], [], "host").threads[0]!);
  return resolveThreadPrSource(shell, CAPS).linkedPresentation;
}

describe("phone thread row pull request badge from the GOAT 2 card", () => {
  it("shows nothing for a thread with no pull request", () => {
    expect(rowBadge(card("none"))).toBeNull();
  });

  it("shows each state's number, tone and spoken label", () => {
    expect(rowBadge(card("open", [pr(41, "open")]))).toMatchObject({ label: "41", accessibilityLabel: "#41 pull request open", textClassName: "text-pr-open" });
    expect(rowBadge(card("draft", [pr(42, "open", { isDraft: true })]))).toMatchObject({ label: "42", accessibilityLabel: "#42 pull request draft", textClassName: "text-foreground-muted" });
    expect(rowBadge(card("merged", [pr(43, "merged")]))).toMatchObject({ label: "43", accessibilityLabel: "#43 pull request merged", textClassName: "text-pr-merged" });
    expect(rowBadge(card("closed", [pr(44, "closed")]))).toMatchObject({ label: "44", accessibilityLabel: "#44 pull request closed", textClassName: "text-pr-closed" });
  });

  it("shows +N for several and a pending status for a state it does not know", () => {
    const many = rowBadge(card("many", [pr(45, "open"), pr(46, "merged")]))!;
    expect(many).toMatchObject({ label: "+2", accessibilityLabel: "2 linked pull requests, overall open" });
    expect(resolveThreadPrBadgeAction(many).kind).toBe("list");
    expect(rowBadge(card("unknown", [pr(47, "reopening")]))).toMatchObject({ label: "47", state: null, accessibilityLabel: "#47 pull request status pending" });
  });

  it("keeps the thread when one linked entry cannot be read", () => {
    const snapshot = projectShellSnapshot([card("bad", [pr(48, "open"), pr(0, "open")])], [], "host");
    expect(snapshot.threads).toHaveLength(1);
    expect(snapshot.threads[0]!.pullRequests?.map((link) => link.number)).toEqual([48]);
  });
});
