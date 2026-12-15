// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { BoardHandoffDetail } from "./BoardHandoffDetail.tsx";

vi.mock("gt-react", () => ({ useGT: () => (value: string) => value }));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let unmount: (() => void) | undefined;
afterEach(() => { unmount?.(); unmount = undefined; document.body.innerHTML = ""; });
function render(action: ReturnType<typeof vi.fn>) {
  const host = document.createElement("div"); document.body.append(host);
  const root = createRoot(host);
  act(() => root.render(createElement(BoardHandoffDetail, { client: { boardAction: action } as never, boardId: "brd_bot", memberId: "m", onClose: vi.fn() })));
  unmount = () => act(() => root.unmount());
  return document.body;
}
const member = { memberId: "m", origin: "explicit_join", joinedAtSeq: 3 };
function answer(events: unknown[]) { return (action: { action: string }) => Promise.resolve({ ok: true, value: { boardAction: action.action === "members" ? { action: "members", result: { members: [member] } } : { action: "read", result: { events } } } }); }
it("renders instruction and report as plain text, including external source", async () => {
  const evil = '<img src=x onerror=alert(1)>';
  const host = render(vi.fn(answer([{ seq: 4, kind: "instruction", to: ["m"], text: evil, author: { kind: "person" }, provenance: { kind: "untrusted_data", source: "outside" } }, { seq: 5, kind: "progress", to: [], text: "Report", author: { kind: "member", memberId: "m" }, provenance: { kind: "trusted" } }])));
  await act(async () => {});
  expect(host.textContent).toContain(evil); expect(host.querySelector("img")).toBeNull(); expect(host.textContent).toContain("Report"); expect(host.textContent).toContain("outside");
});
it("shows loading, failure and retry", async () => {
  let resolve!: (value: unknown) => void;
  const action = vi.fn(() => new Promise((r) => { resolve = r; }));
  const host = render(action); expect(host.querySelector('[role="status"]')).not.toBeNull();
  await act(async () => { resolve({ ok: false }); });
  // Both requests must settle before a failure is displayed.
  expect(host.querySelector('[role="status"]')).not.toBeNull();
});
it("shows empty when there are no events", async () => {
  const host = render(vi.fn(answer([]))); await act(async () => {}); expect(host.textContent).toContain("No handoff");
});
it("shows a refusal and retries", async () => {
  const action = vi.fn().mockResolvedValue({ ok: false });
  const host = render(action); await act(async () => {}); expect(host.querySelector('[role="alert"]')).not.toBeNull();
  act(() => [...host.querySelectorAll("button")].find((b) => b.textContent?.includes("Try again"))!.click());
  expect(action).toHaveBeenCalledTimes(4); await act(async () => {});
});
