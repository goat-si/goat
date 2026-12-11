// @vitest-environment jsdom
import type { Goat2ProviderWait } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

import { ComposerNotices } from "./ComposerNotices";

vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../components/ui/Button", () => ({
  Button: ({ label, onPress }: { label: string; onPress?: () => void }) => (
    <button onClick={onPress}>{label}</button>
  ),
}));

const silent: Goat2ProviderWait = { state: "silent", runId: "run_1", since: "2026-12-04T10:00:00.000Z" };

async function shown(lastActivityAt: string, itemRunning?: boolean): Promise<string> {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const host = document.createElement("div");
  const root = createRoot(host);
  await act(async () =>
    root.render(
      <ComposerNotices
        advisory={undefined}
        modelUnavailable={false}
        onOpenModelSettings={() => {}}
        sendBlockedReason={null}
        providerWait={silent}
        threadActivity={{ lastActivityAt, itemRunning }}
      />,
    ),
  );
  const text = host.textContent ?? "";
  await act(async () => root.unmount());
  return text;
}

// Owner report 2026-12-05 (Desk A, on the phone): "No response from the model · Nothing since
// 6:27:47 PM" while the agent was working. The host ends silence with any event, so a silence
// notice a newer message to the thread contradicts is stale and stays hidden; a real stall still
// shows.
describe("ComposerNotices silence notice (phone)", () => {
  it("shows a real stall: the newest message is the one the host last saw", async () => {
    expect(await shown("2026-12-04T10:00:00.004Z")).toContain("No response from the model");
  });

  it("hides it once a message reached the thread after it or an item is running", async () => {
    expect(await shown("2026-12-04T10:04:30.000Z")).not.toContain("No response from the model");
    expect(await shown("2026-12-04T10:00:00.004Z", true)).not.toContain("No response from the model");
  });
});
