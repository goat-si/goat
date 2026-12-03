// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { CommandBody, CommandResult, ThreadCard } from "../host/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const sent: CommandBody[] = [];
let answers: Array<(r: CommandResult) => void> = [];
const fakeClient = {
  command: (body: CommandBody) => {
    sent.push(body);
    return new Promise<CommandResult>((resolve) => answers.push(resolve));
  },
};
vi.mock("../host/HostProvider.tsx", () => ({ useClient: () => fakeClient }));
vi.mock("@v1/surfaces", () => ({ remoteReadToast: vi.fn() }));

const { useRemoteReadSync } = await import("./useRemoteReadSync.ts");

const card = (id: string) => ({ id, machine: { nodeId: "air", name: "macbookair" }, appliedSeq: 3, unread: true }) as unknown as ThreadCard;

afterEach(() => {
  sent.length = 0;
  answers = [];
  document.body.innerHTML = "";
});

describe("useRemoteReadSync", () => {
  it("sends every pending remote read through the cap, from the app shell, as earlier sends finish", async () => {
    const cards = Object.fromEntries(Array.from({ length: 6 }, (_, i) => ["k" + i, card("t" + i)]));
    const positions = Object.fromEntries(Object.keys(cards).map((k) => [k, { seq: 3, excerpt: "" }]));
    function Shell() {
      useRemoteReadSync(cards, positions);
      return null;
    }
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    await act(async () => root.render(createElement(Shell)));
    expect(sent).toHaveLength(4);
    // Each answer frees a slot; the hook starts the next pending read without any card or position change.
    for (let i = 0; i < 6; i += 1) {
      const answer = answers.shift();
      if (!answer) break;
      await act(async () => answer({ type: "command_result", reqId: "r", ok: true }));
    }
    expect(sent.map((b) => (b as { threadId: string }).threadId).sort()).toEqual(["t0", "t1", "t2", "t3", "t4", "t5"]);
    act(() => root.unmount());
  });
});
