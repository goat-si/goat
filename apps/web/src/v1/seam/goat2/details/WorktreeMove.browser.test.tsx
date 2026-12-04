import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { HostProvider } from "../../../../host/HostProvider";
import { HostClient } from "../../../../host/client";
import { memoryStorage } from "../../../../host/outbox";
import { demoWorld, withProjectScripts } from "../../../../host/demoWorld";
import { FakeHost } from "../../../../host/fakeHost";
import { ThreadMode } from "../../../../threads/ThreadMode";
import { DEFAULT_UI } from "../../../../ui-state/uiState";
import { ToastProvider } from "../../../components/ui/toast";
import { installForgePort } from "../forge/forgePort";
import { createTestForgePort } from "../forge/forgeUi.fixtures";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { useRightPanelStore } from "../../../rightPanelStore";
import { setGoat2HostProjects } from "../newThreadDraft";

for (const active of [false, true]) it(active ? "warns when a running thread tries to move" : "moves the details card to a sibling worktree", async () => {
  await page.viewport(1440, 900);
  const world = withProjectScripts(demoWorld());
  world.projects = world.projects!.map((p) => p.id === "api-server" ? { ...p, workspaceRoot: "/repo" } : p);
  world.projects.push({ ...world.projects[0]!, id: "sibling-project", workspaceRoot: "/sibling" });
  setGoat2HostProjects(world.projects);
  const thread = world.threads["t-billing"]!;
  thread.card = { ...thread.card, engine: { ...thread.card.engine, cwd: "/repo" }, effectiveCwd: "/repo", status: active ? "running" : "idle", workspace: { mode: "local", root: "/repo", worktreePath: null, branch: "main", baseRef: null, managed: false, preparation: null } };
  if (!active) thread.lines = thread.lines.filter((line) => !("runId" in line && line.runId === "run-b2"));
  const main = { name: "main", current: true, isDefault: true, isRemote: false, worktreePath: "/repo" };
  const sibling = { name: "feature", current: false, isDefault: false, isRemote: false, worktreePath: "/sibling" };
  world.refs = { "/repo": { refs: [main, sibling], hasPrimaryRemote: true }, "/sibling": { refs: [{ ...main, current: false }, { ...sibling, current: true }], hasPrimaryRemote: true } };
  const base = createTestForgePort({ enabled: true });
  installForgePort({ ...base, getGitStatus: async (input) => ({ ...await base.getGitStatus(input), refName: input.cwd === "/sibling" ? "feature" : "main" }) });
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: "integration" });
  const node = document.createElement("div"); document.body.append(node); const root = createRoot(node);
  try {
    useRightPanelStore.getState().setThreadPanelOpen(rightPanelThreadRef("t-billing"), "inline", false);
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ToastProvider /><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} toggleSidebar={() => {}} /></HostProvider>);
    await vi.waitFor(() => expect(node.querySelector('[data-header-slot]')?.textContent).toContain("Refactor billing webhooks"));
    const toggle = await vi.waitFor(() => { const button = node.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]'); expect(button).not.toBeNull(); return button!; });
    await userEvent.click(toggle);
    const trigger = await vi.waitFor(() => { const button = document.querySelector<HTMLButtonElement>('[aria-label^="Branch:"]'); expect(button, document.body.innerText).not.toBeNull(); return button!; });
    await userEvent.click(trigger);
    const option = await vi.waitFor(() => { const item = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((el) => el.textContent?.includes("feature")); expect(item).toBeDefined(); return item!; });
    await userEvent.click(option);
    if (active) {
      await vi.waitFor(() => expect(document.body.textContent).toContain("Stop the current turn to switch worktrees."));
      expect(world.threads["t-billing"]!.card.workspace?.worktreePath).toBeNull();
    } else {
      await vi.waitFor(() => expect(world.threads["t-billing"]!.card.workspace?.worktreePath).toBe("/sibling"));
      await vi.waitFor(() => expect(document.querySelector('[aria-label="Branch: feature"]')).not.toBeNull());
      const context = document.querySelector<HTMLElement>('[aria-label^="Run context:"]')!;
      const icons = context.querySelectorAll("svg");
      await userEvent.hover(icons[icons.length - 1]!);
      await vi.waitFor(() => expect(document.body.textContent).toContain("/sibling"));
    }
  } finally { root.unmount(); client.close(); node.remove(); installForgePort(null); setGoat2HostProjects([]); }
});
