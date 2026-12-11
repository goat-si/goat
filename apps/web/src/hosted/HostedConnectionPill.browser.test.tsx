import "../app.css";
import "../index.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import { V1I18n } from "../i18n";
import { HostedConnectionPill, HostedHostSwitcher } from "./HostedConnectionPill";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const cleanup: Array<() => void> = [];

afterEach(async () => {
  for (const fn of cleanup.splice(0)) await act(async () => fn());
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
  document.body.innerHTML = "";
});

for (const theme of ["light", "dark"] as const) {
  it(`dismisses HostedConnectionPill on outside click and restores trigger focus on Escape (${theme})`, async () => {
    await page.viewport(720, 460);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.dataset.theme = theme;

    const host = document.createElement("div");
    host.style.cssText = "min-height:100vh;padding:24px;background:var(--goat2-surface,var(--background));display:flex;gap:12px;align-items:flex-start;justify-content:flex-end;";
    document.body.append(host);
    const root = createRoot(host);
    cleanup.push(() => {
      root.unmount();
      host.remove();
    });

    await act(async () => {
      root.render(
        <V1I18n>
          <button type="button" data-outside-target="" style={{ marginRight: "auto" }}>
            Workspace
          </button>
          <HostedHostSwitcher
            hosts={[
              { nodeId: "node-a", name: "Mac Studio", role: "home", os: "macOS", online: true, lastSeenLabel: "now", runningThreads: 1, pendingApprovals: 0 },
              { nodeId: "node-b", name: "Mac mini", role: "child", os: "macOS", online: true, lastSeenLabel: "now", runningThreads: 0, pendingApprovals: 0 },
            ]}
            activeNodeId="node-a"
          />
          <HostedConnectionPill path="relay_e2ee" relayHost="relay.goat.dev" activeNodeId="node-a" />
        </V1I18n>,
      );
    });

    const trigger = host.querySelector<HTMLButtonElement>("[data-hosted-path-trigger]")!;
    await userEvent.click(trigger);
    await expect.poll(() => host.querySelector("[data-hosted-path-popover]")).not.toBeNull();

    // Outside click dismisses.
    await userEvent.click(host.querySelector<HTMLButtonElement>("[data-outside-target]")!);
    await expect.poll(() => host.querySelector("[data-hosted-path-popover]")).toBeNull();

    // Re-open and press Escape -> closes and restores focus to trigger.
    await userEvent.click(trigger);
    await expect.poll(() => host.querySelector("[data-hosted-path-popover]")).not.toBeNull();
    await userEvent.keyboard("{Escape}");
    await expect.poll(() => host.querySelector("[data-hosted-path-popover]")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });
}
