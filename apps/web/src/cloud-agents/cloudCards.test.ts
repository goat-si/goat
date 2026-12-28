// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { resolveThreadPriorityRank } from "@goat2/client/runtime/state/threadListPriority";
import type { CloudAgentSessionState, ThreadCard } from "@goat2/contracts-rs";
import { cardShell, type Goat2SidebarCard } from "../sidebar/cardShell.ts";
import { cloudCard, createCloudCards } from "./cloudCards.ts";
import { markCloudSession, readCloudMarks, visitCloudSession, type CloudMarks } from "./cloudMarks.ts";

const text = { untitled: (provider: string) => provider + " session" };
const at = (minute: number) => "2026-12-28T10:0" + minute + ":00.000Z";
const session = (lifecycle: string, more: Partial<CloudAgentSessionState> = {}) =>
  ({ id: "s", providerId: "devinCloud", providerInstanceId: "a", sessionId: "p", lifecycle, title: "Fix it", createdAt: at(0), updatedAt: at(9), ...more }) as CloudAgentSessionState;
const mac = { nodeId: "n1", name: "Mac" };
afterEach(() => window.localStorage.clear());

function shellOf(state: CloudAgentSessionState, marks?: CloudMarks) {
  const card = cloudCard(state, null, marks, text) as unknown as Goat2SidebarCard;
  return cardShell(card, { [card.id]: card }, null);
}
/** The rank the list itself gives the row. */
function rankOf(state: CloudAgentSessionState, marks?: CloudMarks) {
  const shell = shellOf(state, marks);
  return shell ? resolveThreadPriorityRank({ thread: shell, wokeAt: null, hasChildAttention: false }) : "no row";
}

describe("a cloud session as a row among the threads", () => {
  it("ranks in Priority as a thread in the same state", () => {
    expect(["waiting_input", "budget_paused", "unknown"].map((state) => rankOf(session(state)))).toEqual([0, 0, 0]);
    expect(["submitting", "booting", "running"].map((state) => rankOf(session(state)))).toEqual([1, 1, 1]);
    const done = { completedAt: at(5), lastPromptAt: at(1) };
    expect(["sleeping", "pr_ready"].map((state) => rankOf(session(state, done)))).toEqual([2, 2]);
    expect(rankOf(session("sleeping", done), { visitedAt: at(6) })).toBeNull();
    // An older session, whose end nobody noted, and one whose provider tells nothing ask for no attention.
    expect(["sleeping", "expired", "not_reported"].map((state) => rankOf(session(state)))).toEqual([null, null, null]);
  });

  it("keeps its place while its provider is only looked at", () => {
    const [before, after] = [at(3), at(8)].map((updatedAt) => cloudCard(session("running", { updatedAt, lastPromptAt: at(1) }), null, undefined, text));
    expect(before).toEqual(after);
  });

  it("shows again when it works or asks, also after a person put it away", () => {
    const away = { archivedAt: at(5), settledOverride: "settled" as const, settledAt: at(5) };
    expect(cloudCard(session("sleeping"), null, away, text)).toMatchObject({ archivedAt: at(5), settledOverride: "settled" });
    expect(cloudCard(session("running"), null, away, text)).toMatchObject({ archivedAt: null, settledOverride: null });
    expect(cloudCard(session("waiting_input"), null, away, text)).toMatchObject({ archivedAt: null });
  });

  it("lets a person put away a session whose outcome never became known", () => {
    expect(cloudCard(session("unknown"), null, { archivedAt: at(5) }, text)).toMatchObject({ archivedAt: at(5) });
  });

  it("asks for nothing on a device that never listed it before", () => {
    const old = session("sleeping", { completedAt: at(5), lastPromptAt: at(1) });
    expect(createCloudCards()({}, [{ machine: null, session: old }], {}, text)).toMatchObject({ "cloud:local:s": { unread: false } });
    expect(cloudCard(old, null, undefined, text, at(4))).toMatchObject({ unread: true });
  });

  it("leaves the list when it is put away, and search still finds it", () => {
    const rows = [{ machine: null, session: session("sleeping") }];
    const marks = { "cloud:local:s": { archivedAt: at(5) } };
    const place = createCloudCards();
    expect(place({}, rows, marks, text)).toEqual({});
    expect(place({}, rows, marks, text, true)).toMatchObject({ "cloud:local:s": { archivedAt: null } });
  });

  it("names only what is known", () => {
    const bare = cloudCard(session("not_reported", { title: "" }), null, undefined, text);
    expect(bare.title).toBe("Devin session");
    for (const field of ["repositoryKey", "workspace", "pullRequestLinks", "machine"]) expect(bare).not.toHaveProperty(field);
    expect(cloudCard(session("pr_ready", { pullRequestUrl: "https://github.com/a/b/pull/7", branch: "fix" }), mac, undefined, text)).toMatchObject({
      machine: mac, workspace: { branch: "fix" }, pullRequestLinks: [{ host: "github.com", repository: "a/b", number: 7 }],
    });
    expect(cloudCard(session("pr_ready", { pullRequestUrl: "javascript:alert(1)" }), null, undefined, text)).not.toHaveProperty("pullRequestLinks");
  });

  it("gives its row the pull request without a claim about its state", () => {
    const shell = shellOf(session("pr_ready", { pullRequestUrl: "https://github.com/a/b/pull/7" }));
    expect(shell?.pullRequests).toMatchObject([{ number: 7, repository: "a/b", snapshot: null }]);
  });

  it("does not mix up two machines, and keeps the card of what did not change", () => {
    const place = createCloudCards();
    const cards = { t1: { id: "t1" } as ThreadCard };
    const rows = [{ machine: null, session: session("running") }, { machine: mac, session: session("sleeping") }];
    const marks = {};
    const first = place(cards, rows, marks, text);
    expect(Object.keys(first)).toHaveLength(3);
    expect(place(cards, rows, marks, text)).toBe(first);
    const next = place(cards, [rows[0]!, { machine: mac, session: session("running") }], marks, text);
    expect(Object.values(next).filter((card) => Object.values(first).includes(card))).toHaveLength(2);
    // The time of the last look is on no row.
    const looked = [rows[0]!, { machine: mac, session: session("running", { updatedAt: at(8) }) }];
    expect(place(cards, looked, marks, text)).toBe(next);
    expect(place(cards, [], marks, text)).toBe(cards);
  });
});

describe("what a person did with a row", () => {
  it("is kept on the device, one session at a time", () => {
    visitCloudSession("cloud:local:s", at(4));
    markCloudSession("cloud:local:s", { pinnedAt: at(5) });
    markCloudSession("cloud:n1:s", { unread: true });
    expect(readCloudMarks()).toEqual({ "cloud:local:s": { visitedAt: at(4), unread: false, pinnedAt: at(5) }, "cloud:n1:s": { unread: true } });
    window.localStorage.setItem("goat2:cloud:marks:v1", "[broken");
    expect(readCloudMarks()).toEqual({});
  });
});
