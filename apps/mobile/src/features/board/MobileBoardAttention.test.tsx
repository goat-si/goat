// @vitest-environment jsdom

import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import type { BoardPatch } from "../../connection/board-core";
import { MobileBoardAttention } from "./MobileBoardAttention";
import type { MobileBoardWriteResult } from "./useMobileBoard";

vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (text: string, options?: Record<string, unknown>) => text.replace(/\{(\w+)\}/g, (_, key) => String(options?.[key] ?? "")),
}));
vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  Pressable: ({ children, onPress, testID, disabled, accessibilityLabel }: { children?: ReactNode; onPress?: () => void; testID?: string; disabled?: boolean; accessibilityLabel?: string }) => (
    <button type="button" data-testid={testID} aria-label={accessibilityLabel} disabled={disabled} onClick={onPress}>{children}</button>
  ),
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const member = (memberId: string, active: boolean, alias?: string) => ({ memberId, threadKey: "t_" + memberId, origin: "implicit_child", membershipGeneration: 1, joinedAtSeq: 1, active, lastReadSeq: 0, trustPartition: "personal", ...(alias ? { alias } : {}) });
const event = (seq: number, memberId: string, kind: string) => ({ seq, eventId: "e" + seq, kind, text: "event " + seq, author: { type: "member", memberId } });
const group = (seq: number, memberId: string) => ({ rootEventId: "e" + seq, highest: "blocked", firstSeq: seq, latestSeq: seq, entries: [{ eventId: "e" + seq, seq, kind: "blocked", author: { type: "member", memberId } }] });
const patch = {
  members: [member("live", true), member("gone", false, "release")],
  events: [event(1, "gone", "blocked"), event(2, "live", "blocked")],
  attention: [group(2, "live"), group(1, "gone")],
} as unknown as BoardPatch;

function mount(canResolve: boolean, onResolve = vi.fn(async (_eventIds: ReadonlyArray<string>): Promise<MobileBoardWriteResult> => ({ ok: true }))) {
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(<MobileBoardAttention patch={patch} titles={{ t_live: "Docs lane" }} canResolve={canResolve} onResolve={onResolve} onJump={vi.fn()} />));
  return { host, root, onResolve };
}

describe("MobileBoardAttention", () => {
  it("names authors, resolves an item, and clears only the stale events of members who left", async () => {
    const { host, root, onResolve } = mount(true);
    expect(host.textContent).toContain("Docs lane");
    expect(host.textContent).toContain("Left or finished · 1");
    await act(async () => { (host.querySelector("[data-testid=board-resolve-e2]") as HTMLButtonElement).click(); });
    expect(onResolve).toHaveBeenLastCalledWith(["e2"]);
    act(() => (host.querySelector("[data-testid=board-stale-toggle]") as HTMLButtonElement).click());
    expect(host.textContent).toContain("@release");
    expect(host.textContent).toContain("Left the board");
    await act(async () => { (host.querySelector("[data-testid=board-clear-stale]") as HTMLButtonElement).click(); });
    expect(onResolve).toHaveBeenLastCalledWith(["e1"]);
    act(() => root.unmount());
  });

  it("explains an owning machine that cannot resolve yet, and offers nothing without permission", async () => {
    const refused = mount(true, vi.fn(async (_eventIds: ReadonlyArray<string>): Promise<MobileBoardWriteResult> => ({ ok: false, code: "forbidden", message: "" })));
    await act(async () => { (refused.host.querySelector("[data-testid=board-resolve-e2]") as HTMLButtonElement).click(); });
    expect(refused.host.textContent).toContain("Update GOAT on the machine that owns this board to clear items from here.");
    act(() => refused.root.unmount());
    const reader = mount(false);
    expect(reader.host.querySelector("[data-testid^=board-resolve]")).toBeNull();
    expect(reader.host.querySelector("[data-testid=board-clear-stale]")).toBeNull();
    act(() => reader.root.unmount());
  });
});
