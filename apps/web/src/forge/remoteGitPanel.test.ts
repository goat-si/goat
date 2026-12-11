// A thread that runs on another machine (owner 2026-12-04: "Git management like my own computer"): its Git panel's
// status, commit and push, branch list and diff go to that machine with its machine named, even when this machine has
// a thread with the same id (ids are per machine). The host forwards these frames to the owner (ui_remote_panels/1,
// crates/goat2-host/tests/remote_panels.rs remote_git_status_actions_branches_refs_diff_and_role_authorization).
import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { createHostForgePort } from "./forgePort.ts";

const STUDIO = { nodeId: "studio", name: "Mac Studio" };

function card(id: string, machine?: typeof STUDIO): ThreadCard {
  return {
    id, kind: "user", title: machine ? "On the Studio" : "Here", projectId: null, botId: null, parent: null,
    ...(machine ? { machine } : {}),
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: machine ? "/Users/jun/studio-repo" : "/tmp/local-repo" },
    engineRef: { driver: "codex", id: "s" }, status: "idle", needsYou: null, latestAnswerExcerpt: null, latestRunCompletedAt: null,
    children: { running: 0, total: 0 }, followUpMode: "steer", archivedAt: null, updatedAt: "2026-12-04T00:00:00Z", epoch: "e1", appliedSeq: 1, cardSeq: 1,
  } as unknown as ThreadCard;
}

function connected() {
  const sent: ClientFrame[] = [];
  let frameCb: ((frame: HostFrame) => void) | null = null;
  let stateCb: ((state: ConnectionState) => void) | null = null;
  const transport: Transport = {
    send(frame) { sent.push(frame); },
    onFrame(cb) { frameCb = cb; return () => { frameCb = null; }; },
    onState(cb) { stateCb = cb; return () => { stateCb = null; }; },
    close() {},
  } as Omit<Transport, "state"> as Transport;
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  const emit = (frame: HostFrame) => frameCb?.(frame);
  (stateCb as ((state: ConnectionState) => void) | null)?.("open");
  const port = createHostForgePort(client);
  const stop = port.subscribe(() => {});
  const cards = sent.find((f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards");
  if (!cards) throw new Error("expected subscribe_cards");
  emit({ type: "card_changed", subId: cards.subId, card: card("t1") } as unknown as HostFrame);
  emit({ type: "card_changed", subId: cards.subId, card: card("t1", STUDIO) } as unknown as HostFrame);
  emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: 1 } } as unknown as HostFrame);
  for (const sub of sent.filter((f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> => f.type === "subscribe_host_status")) {
    emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true } as unknown as HostFrame);
  }
  return { client, port, sent, emit, stop };
}

const ofType = <T extends ClientFrame["type"]>(sent: readonly ClientFrame[], type: T) =>
  sent.filter((f): f is Extract<ClientFrame, { type: T }> => f.type === type);

describe("Git panel of a thread on another machine", () => {
  it("reads status, commits and pushes, lists branches, diffs and finds its pull request on that machine, never on this one's same-id thread", async () => {
    const { client, port, sent, stop } = connected();
    expect(port.isEnabled()).toBe(true);
    const remote = threadKey("t1", STUDIO);
    const cwd = "/Users/jun/studio-repo";

    void port.getGitStatus({ cwd, threadId: remote, includePr: false });
    void port.runGitAction({ cwd, threadId: remote, action: "commit_push", commitMessage: "fix: from my laptop" });
    void client.listRefs({ cwd, threadId: remote, limit: 20 });
    void client.vcsDiff({ threadId: remote, scope: "turn", ignoreWhitespace: true }).catch(() => {});
    void port.getThreadPullRequest({ threadId: remote });

    for (const frame of [ofType(sent, "git_status")[0], ofType(sent, "git_run_action")[0], ofType(sent, "list_refs")[0], ofType(sent, "vcs_diff")[0], ofType(sent, "thread_pull_request")[0]]) {
      expect(frame).toMatchObject({ threadId: "t1", machine: { nodeId: "studio" } });
    }
    expect(ofType(sent, "git_run_action")[0]).toMatchObject({ cwd, action: "commit_push", commitMessage: "fix: from my laptop" });

    // The local thread with the same id keeps its own Git panel.
    void port.getGitStatus({ cwd: "/tmp/local-repo", threadId: "t1", includePr: false });
    const local = ofType(sent, "git_status").find((f) => f.cwd === "/tmp/local-repo");
    expect(local).toMatchObject({ threadId: "t1" });
    expect(local).not.toHaveProperty("machine");
    stop();
    client.close();
  });
});
