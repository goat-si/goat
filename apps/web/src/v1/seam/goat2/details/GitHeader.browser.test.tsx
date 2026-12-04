import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { HostProvider } from "../../../../host/HostProvider";
import { HostClient } from "../../../../host/client";
import { memoryStorage } from "../../../../host/outbox";
import { demoWorld } from "../../../../host/demoWorld";
import { FakeHost } from "../../../../host/fakeHost";
import { ThreadMode } from "../../../../threads/ThreadMode";
import { DEFAULT_UI } from "../../../../ui-state/uiState";
import { installForgePort } from "../forge/forgePort";
import { createTestForgePort } from "../forge/forgeUi.fixtures";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore";

it("keeps git text out of the thread header", async () => {
  await page.viewport(1440, 900);
  const base = createTestForgePort({ enabled: true });
  installForgePort({ ...base, getGitStatus: async (input) => {
    const status = await base.getGitStatus(input);
    return { ...status, refName: "feat/x", aheadCount: 2, behindCount: 1,
      workingTree: { ...status.workingTree, files: [...status.workingTree.files, { path: "third", insertions: 1, deletions: 0 }] } };
  } });
  const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  const host = document.createElement("div"); document.body.append(host);
  const root = createRoot(host);
  try {
    useRightPanelStore.getState().setThreadPanelOpen(rightPanelThreadRef("t-billing"), "inline", false);
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={<span data-build-stamp="">abc1234 · build-branch</span>} toggleSidebar={() => {}} /></HostProvider>);
    await vi.waitFor(() => expect(host.querySelector('[data-header-slot]')?.textContent).toContain("Refactor billing webhooks"));
    const header = host.querySelector('[data-topbar]')!;
    expect(header.querySelector('[data-git-actions-control]')).toBeNull();
    expect(header.querySelector('[data-thread-pr-chip]')).toBeNull();
    expect(header.textContent).not.toMatch(/Pull|changes|feat\/x|ahead|behind|#7712|abc1234|build-branch/i);
    expect(header.querySelector('[data-terminal-drawer-toggle]')).not.toBeNull();
    expect(header.querySelector('[data-right-panel-toggle]')).not.toBeNull();
    const terminal = header.querySelector<HTMLElement>('[data-terminal-drawer-toggle]')!;
    await userEvent.click(terminal);
    await vi.waitFor(() => expect(terminal.getAttribute("aria-pressed")).toBe("true"));
    await userEvent.click(terminal);
    const rightPanel = header.querySelector<HTMLElement>('[data-right-panel-toggle]')!;
    await userEvent.click(rightPanel);
    await vi.waitFor(() => expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("t-billing")).isOpen).toBe(true));
    useRightPanelStore.getState().close(rightPanelThreadRef("t-billing"));
    await vi.waitFor(() => expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("t-billing")).isOpen).toBe(false));
    const toggle = () => host.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')!;
    expect(toggle().getAttribute("aria-expanded")).toBe("false");
    await userEvent.click(toggle());
    await vi.waitFor(() => expect(toggle().getAttribute("aria-expanded")).toBe("true"));
    // GOAT 1 layout (v1 chat/ThreadDetailsPanel.tsx:216-247, GitActionsControl.tsx:943-1104 @ 916b5ccc1b2): PR, branch
    // selector, one split quick action + chevron menu, then the Changes row; no invented "Branch:" / "ahead ·" rows.
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Version Control"] [data-changes-action]')).not.toBeNull());
    const section = document.querySelector<HTMLElement>('[aria-label="Version Control"]')!;
    await vi.waitFor(() => expect(section.textContent).toContain("#7712"));
    await vi.waitFor(() => expect(section.textContent).toContain("feat/x"));
    expect(section.textContent).not.toContain("Branch:");
    expect(section.textContent).not.toMatch(/ahead · /);
    expect(section.querySelector('[data-git-actions-control]')).not.toBeNull();
    const options = section.querySelector<HTMLButtonElement>('[aria-label="Git action options"]')!;
    expect(options).not.toBeNull();
    expect(section.querySelector('[data-changes-action]')?.textContent).toContain("Changes (Uncommitted)");
    const text = section.textContent!;
    const order = ["#7712", "feat/x", "Changes ("].map((label) => text.indexOf(label));
    expect(order.every((position, index) => position >= 0 && (index === 0 || position > order[index - 1]!))).toBe(true);
    await userEvent.click(options);
    await vi.waitFor(() => expect(document.querySelector('[role="menu"]')?.textContent).toContain("Commit"));
    const menu = document.querySelector<HTMLElement>('[role="menu"]')!;
    expect(menu.textContent).toContain("Push");
    expect(menu.textContent).toContain("Create PR");
    await userEvent.keyboard("{Escape}");
    expect(document.body.textContent).toContain("abc1234 · build-branch");
    await userEvent.click(section.querySelector<HTMLButtonElement>('[data-thread-pr-checks-trigger]')!);
    await vi.waitFor(() => expect(document.querySelector('[data-thread-pr-unlink]')).not.toBeNull());
    await userEvent.keyboard("{Escape}");
    await userEvent.click(section.querySelector<HTMLButtonElement>('[data-changes-action]')!);
    await vi.waitFor(() => expect(document.querySelector('[data-right-panel="diff"]')).not.toBeNull());
    useRightPanelStore.getState().close(rightPanelThreadRef("t-billing"));
    await vi.waitFor(() => expect(document.querySelector('[data-right-panel="diff"]')).toBeNull());
    if (!document.querySelector('[data-thread-pr-chip-open]')) await userEvent.click(toggle());
    await vi.waitFor(() => expect(document.querySelector('[data-thread-pr-chip-open]')).not.toBeNull());
    await userEvent.click(document.querySelector<HTMLButtonElement>('[data-thread-pr-chip-open]')!);
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("t-billing")).surfaces.some((surface) => surface.kind === "pull-request")).toBe(true);
  } finally { root.unmount(); client.close(); host.remove(); installForgePort(null); }
});
