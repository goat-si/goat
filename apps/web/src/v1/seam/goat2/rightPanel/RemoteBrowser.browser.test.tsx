import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { useRightPanelStore } from "../../../rightPanelStore";
import { V1Boundary } from "../../V1Boundary";
import { rightPanelThreadRef, V1ThreadRightPanel } from "./V1ThreadRightPanel";

const browser = vi.hoisted(() => ({ mounted: vi.fn() }));
vi.mock("../remote/RemoteSurfaceNotice", async (importOriginal) => {
  const original = await importOriginal<typeof import("../remote/RemoteSurfaceNotice")>();
  return { ...original, useRemoteThreadMachine: () => ({ nodeId: "remote-node", name: "Remote Mac" }) };
});
vi.mock("../browser/V1BrowserTab", () => ({ V1BrowserTab: () => { browser.mounted(); return null; } }));

const ref = rightPanelThreadRef("remote-browser-test");
afterEach(() => {
  useRightPanelStore.getState().removeThread(ref);
  browser.mounted.mockClear();
});

it("shows the remote notice without mounting a local browser for a remote preview", async () => {
  const row = document.createElement("div");
  row.style.cssText = "display:flex;width:1100px;height:600px";
  document.body.append(row);
  const root = createRoot(row);
  try {
    useRightPanelStore.getState().openBrowser(ref, "remote-tab");
    useRightPanelStore.getState().setMaximized(ref, true);
    root.render(<V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%" }}>
      <V1ThreadRightPanel threadId="remote-browser-test" cwd="/tmp/project" container={row} />
    </V1Boundary>);
    await expect.poll(() => row.textContent).toContain("Browser on Remote Mac isn't available yet");
    expect(browser.mounted).not.toHaveBeenCalled();
  } finally {
    root.unmount();
    row.remove();
  }
});
