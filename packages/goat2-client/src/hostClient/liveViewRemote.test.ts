import { describe, expect, it, vi } from "vitest";
import type { LiveViewRemoteState } from "@goat2/contracts-rs";
import { setup } from "./coreSetup.test-utils.ts";

const active: LiveViewRemoteState = {
  sessions: [{ threadId: "t-1", surface: "browser", tabId: "tab-2", viewer: "phone" }],
  paused: false,
};

describe("remote viewer guard", () => {
  it("sends live_view_remote_guard and tells listeners the state the host answered", async () => {
    const { client, sent, deliver } = setup();
    const heard = vi.fn();
    client.subscribeLiveViewRemote(heard);

    const answered = client.liveViewRemoteGuard("pause");
    const frame = sent.at(-1) as { type: string; reqId: string; clientRequestId: string; action: string };
    expect(frame).toMatchObject({ type: "live_view_remote_guard", action: "pause" });
    expect(frame.clientRequestId).toEqual(expect.any(String));
    const paused = { ...active, paused: true };
    deliver({ type: "command_result", reqId: frame.reqId, ok: true, value: { liveViewRemote: paused } });

    await expect(answered).resolves.toMatchObject({ ok: true, value: { liveViewRemote: paused } });
    expect(heard).toHaveBeenLastCalledWith(paused);
  });

  it("passes pushed live_view_remote_changed frames to listeners until they unsubscribe", () => {
    const { client, deliver } = setup();
    const heard = vi.fn();
    const stop = client.subscribeLiveViewRemote(heard);
    deliver({ type: "live_view_remote_changed", state: active });
    expect(heard).toHaveBeenCalledWith(active);
    stop();
    deliver({ type: "live_view_remote_changed", state: { sessions: [], paused: false } });
    expect(heard).toHaveBeenCalledTimes(1);
  });
});

describe("git_apply_patch", () => {
  it("sends the hunk patch with its action, folder and thread", () => {
    const { client, sent } = setup();
    void client.gitApplyPatch({ cwd: "/work/repo", threadId: "t-1", patch: "diff --git a/a b/a\n", action: "revert" });
    expect(sent.at(-1)).toMatchObject({
      type: "git_apply_patch",
      cwd: "/work/repo",
      threadId: "t-1",
      patch: "diff --git a/a b/a\n",
      action: "revert",
      clientRequestId: expect.any(String),
    });
  });
});
