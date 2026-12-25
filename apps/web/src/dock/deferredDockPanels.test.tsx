// @vitest-environment jsdom
// The needs-you panels when their chunk did not load at first: one retry brings back an approval with its buttons.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

const chunk = vi.hoisted(() => ({ offline: true }));
// The whole chunk: loading the real one can take longer than a wait on a busy machine.
vi.mock("./dockPanels.ts", () => {
  const Other = () => null;
  return {
    ComposerPendingApprovalPanel: () => <p>Run npm test</p>,
    ComposerPendingApprovalActions: () => <button type="button">Approve</button>,
    ComposerPendingUserInputPanel: Other, HandoffCard: Other,
    ComputerUseApprovalDock: Other, ComputerUsePermissionDock: Other, ComputerUseResumeDock: Other,
  };
});
vi.mock("../deferredSurface.ts", async (original) => {
  const actual = await original<typeof import("../deferredSurface.ts")>();
  type Args = Parameters<typeof actual.deferredSurface>;
  return { ...actual, deferredSurface: (load: Args[0], options: Args[1]) => actual.deferredSurface(() => (chunk.offline ? Promise.reject(new Error("offline")) : load()), options) };
});
import { ComposerPendingApprovalActions, ComposerPendingApprovalPanel } from "./deferredDockPanels.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("brings back the panel and its buttons with one retry", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const Panel = ComposerPendingApprovalPanel as unknown as () => null;
  const Actions = ComposerPendingApprovalActions as unknown as () => null;
  await act(async () => { root.render(<><Panel /><Actions /></>); });
  expect(host.querySelectorAll("[role=alert]")).toHaveLength(1);
  expect(host.textContent).not.toContain("Approve");
  chunk.offline = false;
  await act(async () => { host.querySelector<HTMLButtonElement>("[role=alert] button")!.click(); });
  await vi.waitFor(async () => {
    await act(async () => {});
    expect(host.textContent).toContain("Run npm test");
    expect([...host.querySelectorAll("button")].map((button) => button.textContent)).toEqual(["Approve"]);
  });
  await act(async () => root.unmount());
});
