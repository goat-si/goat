import "../app.css";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { HostProvider } from "../host/HostProvider";
import { HostClient } from "../host/client";
import { memoryStorage } from "../host/outbox";
import { demoWorld } from "../host/demoWorld";
import { FakeHost } from "../host/fakeHost";
import { ThreadMode } from "../threads/ThreadMode";
import { DEFAULT_UI } from "../ui-state/uiState";
import { installForgePort } from "../forge/forgePort";
import { createTestForgePort, PR_OPEN } from "../forge/forgeUi.fixtures";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";

// The publish dialog ids come from useId, so its fields are found by role and label. Each label wraps its control,
// so the accessible name continues with the control's value ("Protocol SSH"): match the label as a prefix.
const publishDialog = () => page.getByRole("dialog");
const repositoryField = () => publishDialog().getByRole("textbox", { name: /^Repository/ });

it("keeps git text out of the thread header", async () => {
  await page.viewport(1440, 900);
  const base = createTestForgePort({ enabled: true });
  installForgePort({ ...base, getGitStatus: async (input) => {
    const status = await base.getGitStatus(input);
    return { ...status, refName: "feat/x", aheadCount: 2, behindCount: 1,
      workingTree: { ...status.workingTree, files: [...status.workingTree.files, { path: "third", insertions: 1, deletions: 0 }] } };
  } });
  // The host carries the thread's linked PR on its card; the chip renders from the card.
  const world = demoWorld();
  world.threads["t-billing"]!.card = { ...world.threads["t-billing"]!.card, pullRequests: [PR_OPEN] as unknown as NonNullable<typeof world.threads[string]["card"]["pullRequests"]> };
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: "integration" });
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
    // The card shows GOAT 1's PR rows (lane goat2_pr_presentation_parity S6); the PR's row opens its panel tab.
    // Closing the diff panel briefly leaves the details card as the closed popover before it returns to the
    // inline-open card; a click in that window would close it again, so wait for the open card instead.
    await vi.waitFor(() => expect(toggle().getAttribute("aria-expanded")).toBe("true"));
    await vi.waitFor(() => expect(document.querySelector('[data-thread-pr-row="7712"]')).not.toBeNull());
    await userEvent.click(document.querySelector<HTMLButtonElement>('[data-thread-pr-row="7712"]')!);
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("t-billing")).surfaces.some((surface) => surface.kind === "pull-request")).toBe(true);
  } finally { root.unmount(); client.close(); host.remove(); installForgePort(null); }
});

it("publishes a repository from the details card", async () => {
  await page.viewport(1440, 900);
  const transport = new FakeHost(demoWorld());
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "integration" });
  const base = createTestForgePort({ enabled: true });
  let attemptsMade = 0;
  installForgePort({ ...base,
    getGitStatus: async (input) => ({ ...await base.getGitStatus(input), hasPrimaryRemote: false }),
    listProviders: async () => [{ kind: "github", label: "GitHub", executable: "gh", status: "available", version: null, installHint: "Install gh", detail: null, auth: { status: "authenticated", account: "owner", host: "github.com", detail: null }, publishAuth: { status: "authenticated", account: "owner", host: "github.com", detail: null } }],
    publishRepository: async (input, requestId) => { await client.publishRepository(input, requestId); if (++attemptsMade === 1) throw new Error("Repository created, but the push failed."); return { repository: { provider: "github", nameWithOwner: "owner/example", url: "https://github.com/owner/example", sshUrl: "git@github.com:owner/example.git" }, remoteName: "origin", remoteUrl: "https://github.com/owner/example", branch: "main", status: "pushed" as const }; },
  });
  const host = document.createElement("div"); document.body.append(host);
  const root = createRoot(host);
  try {
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
    await vi.waitFor(() => expect(host.querySelector('[aria-label="Toggle thread details panel"]')).not.toBeNull());
    const toggle = host.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')!;
    if (toggle.getAttribute("aria-expanded") !== "true") await userEvent.click(toggle);
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Version Control"] [aria-label="Git action options"]')).not.toBeNull());
    await userEvent.click(document.querySelector<HTMLButtonElement>('[aria-label="Version Control"] [aria-label="Git action options"]')!);
    await vi.waitFor(() => expect(document.querySelector('[role="menu"]')?.textContent).toContain("Publish repository"));
    const menuItem = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((item) => item.textContent?.includes("Publish repository"))!;
    await userEvent.click(menuItem);
    await vi.waitFor(() => expect(document.body.textContent).toContain("Publishing uses GitHub CLI"));
    await vi.waitFor(() => expect([...document.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Next")?.disabled).toBe(false));
    await userEvent.click([...document.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Next")!);
    await userEvent.type(repositoryField(), "example");
    await userEvent.click(publishDialog().getByRole("radio", { name: "Public" }));
    await userEvent.click([...document.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Advanced")!);
    await userEvent.selectOptions(publishDialog().getByRole("combobox", { name: /^Protocol/ }), "https");
    await userEvent.click([...document.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Publish")!);
    await vi.waitFor(() => expect(transport.received.find((frame) => frame.type === "publish_repository")).toMatchObject({ provider: "github", repository: "owner/example", expectedAccount: "owner", visibility: "public", remoteName: "origin", protocol: "https", threadId: "t-billing" }));
    await vi.waitFor(() => expect(document.body.textContent).toContain("Resume publishing"));
    expect(document.body.textContent).toContain("push failed");
    await userEvent.click([...document.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Resume publishing")!);
    await vi.waitFor(() => expect(transport.received.filter((frame) => frame.type === "publish_repository")).toHaveLength(2));
    const attempts = transport.received.filter((frame) => frame.type === "publish_repository");
    expect(attempts[0]?.clientRequestId).not.toBe(attempts[1]?.clientRequestId);
    await vi.waitFor(() => expect(document.body.textContent).toContain("Repository published"));
  } finally { root.unmount(); client.close(); host.remove(); installForgePort(null); }
});

it("offers a saved publish for resumption even after the remote was added", async () => {
  await page.viewport(1440, 900);
  const base = createTestForgePort({ enabled: true });
  let confirmationAttempts = 0;
  const publish = vi.fn(async (_input: unknown, _requestId?: string) => { if (++confirmationAttempts === 1) throw new Error("GitHub temporarily unavailable"); throw new Error("Repository https://github.com/owner/example already exists (visibility: public, archived: no). GOAT will not attach or push to it."); });
  installForgePort({ ...base,
    getGitStatus: async (input) => ({ ...await base.getGitStatus(input), hasPrimaryRemote: true, publishPending: { repository: "owner/example", expectedAccount: "owner", visibility: "private", remoteName: "origin", protocol: "https", stage: "creating" } }),
    listProviders: async () => [{ kind: "github", label: "GitHub", executable: "gh", status: "available", version: null, installHint: "Install gh", detail: null, auth: { status: "unknown", account: null, host: null, detail: null }, publishAuth: { status: "authenticated", account: "owner", host: "github.com", detail: null } }],
    publishRepository: publish,
  });
  const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  const host = document.createElement("div"); document.body.append(host);
  const root = createRoot(host);
  try {
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
    await vi.waitFor(() => expect(host.querySelector('[aria-label="Toggle thread details panel"]')).not.toBeNull());
    const toggle = host.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')!;
    if (toggle.getAttribute("aria-expanded") !== "true") await userEvent.click(toggle);
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Version Control"] [aria-label="Git action options"]')).not.toBeNull());
    await userEvent.click(document.querySelector<HTMLButtonElement>('[aria-label="Version Control"] [aria-label="Git action options"]')!);
    await vi.waitFor(() => expect(document.querySelector('[role="menu"]')?.textContent).toContain("Resume publishing"));
    await userEvent.click([...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((item) => item.textContent?.includes("Resume publishing"))!);
    await vi.waitFor(() => expect(document.body.textContent).toContain("Resume publishing as owner"));
    await expect.element(repositoryField()).toHaveValue("owner/example");
    const resumeButton = [...document.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Resume publishing")!;
    await vi.waitFor(() => expect(resumeButton.disabled).toBe(false));
    await userEvent.click(resumeButton);
    await vi.waitFor(() => expect(publish).toHaveBeenCalledWith(expect.objectContaining({ repository: "owner/example", expectedAccount: "owner" }), expect.any(String)));
    expect(publish.mock.calls[0]?.[0]).not.toHaveProperty("confirmReconciliation");
    await vi.waitFor(() => expect(resumeButton.disabled).toBe(false));
    await userEvent.click(resumeButton);
    await vi.waitFor(() => expect(publish).toHaveBeenCalledTimes(2));
    expect(publish.mock.calls[0]?.[1]).not.toBe(publish.mock.calls[1]?.[1]);
    await vi.waitFor(() => expect(document.body.textContent).toContain("visibility: public"));
  } finally { root.unmount(); client.close(); host.remove(); installForgePort(null); }
});
