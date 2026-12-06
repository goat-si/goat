import "../../../app.css";
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { BotChat } from "../../../App.tsx";
import { ThreadMode } from "../../../threads/ThreadMode.tsx";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { HostClient } from "../../../host/client.ts";
import { FakeHost } from "../../../host/fakeHost.ts";
import { FakeProviders, demoProviderEntries } from "../../../host/fakeProviders.ts";
import { demoWorld } from "../../../host/demoWorld.ts";
import { memoryStorage } from "../../../host/outbox.ts";
import { ProvidersProvider } from "../../../providers/context.tsx";
import { hostProviderPort } from "../../../providers/hostProviderPort.ts";
import { DEFAULT_UI, type UiState } from "../../../ui-state/uiState.ts";
import type { BotRowData } from "../../../host/store.ts";
import { installProviderPort } from "./providerPort.ts";

it.each(["thread", "bot"] as const)("%s composer refreshes the selected instance and inserts its cwd command", async (kind) => {
  await page.viewport(1440, 1000);
  const world = demoWorld();
  const thread = world.threads["t-reviewer"]!;
  thread.lines = [];
  thread.card = { ...thread.card, status: "idle", needsYou: null, activeRunId: null,
    effectiveCwd: "/selected-workspace", workspace: { mode: "worktree", root: "/main-checkout", worktreePath: "/old-worktree", branch: null, baseRef: null, managed: true, preparation: null },
    engine: { ...thread.card.engine, providerInstanceId: "codex-2", modelSelection: { instanceId: "codex-2", model: "gpt-6.1-sol" }, cwd: "/main-checkout" } } as typeof thread.card;
  const entries = demoProviderEntries(new Date().toISOString());
  for (const entry of entries) {
    if (entry.instanceId === "codex") entry.probe = { ...entry.probe, slashCommands: [{ name: "wrong-instance" }] };
    if (entry.instanceId === "codex-2") entry.probe = { ...entry.probe, slashCommands: [{ name: "machine-only" }] };
  }
  class WorkspaceProviders extends FakeProviders {
    override run(body: { type: string } & Record<string, unknown>) {
      if (body.type === "refresh_providers" && body.instanceId === "codex-2" && body.cwd === "/selected-workspace") {
        const selected = this.entries.find((entry) => entry.instanceId === "codex-2")!;
        selected.workspaceSnapshots = [{ cwd: "/selected-workspace", checkedAt: new Date().toISOString(), slashCommands: [{ name: "workspace-review" }], skills: [{ name: "workspace-skill", path: "/selected-workspace/skills/workspace-skill/SKILL.md", scope: "project", enabled: true }] }];
      }
      return super.run(body);
    }
  }
  const fake = new FakeHost({ ...world, providers: new WorkspaceProviders(entries) });
  fake.setComposerSkills([{ name: "workspace-skill", source: "codex", path: "/global/skills/workspace-skill" }]);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "integration" });
  const port = hostProviderPort(client);
  installProviderPort(port);
  const host = document.createElement("div");
  host.style.cssText = "width:1200px;height:800px";
  document.body.append(host);
  const root = createRoot(host);
  const bot: BotRowData = { botId: "reviewer", name: "Reviewer", purpose: "", role: "member", face: { shape: "squircle", color: "goat", goat: true }, threadId: thread.card.id, card: thread.card, state: "idle", line: "", updatedAt: thread.card.updatedAt };
  function Mounted() {
    const [ui, setUi] = useState<UiState>({ ...DEFAULT_UI, mode: "threads", threadId: thread.card.id });
    return <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ProvidersProvider port={port}>{kind === "thread"
      ? <ThreadMode ui={ui} setUi={(patch) => setUi((old) => ({ ...old, ...(typeof patch === "function" ? patch(old) : patch) }))} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} />
      : <BotChat bot={bot} onOpenTask={() => {}} />}</ProvidersProvider></HostProvider>;
  }
  try {
    root.render(<Mounted />);
    await vi.waitFor(() => expect(fake.received.some((frame) => frame.type === "refresh_providers" && frame.instanceId === "codex-2" && frame.cwd === "/selected-workspace")).toBe(true));
    const editor = await vi.waitFor(() => {
      const element = host.querySelector<HTMLElement>('[data-testid="composer-editor"]');
      expect(element).not.toBeNull();
      return element!;
    });
    await userEvent.click(editor);
    await userEvent.keyboard("$workspace");
    const providerSkill = await vi.waitFor(() => {
      const item = document.querySelector<HTMLElement>('[data-composer-item-id="skill:catalog:workspace:workspace-skill"]');
      expect(item).not.toBeNull();
      expect(document.querySelector('[data-composer-item-id="skill:catalog:codex:workspace-skill"]')).not.toBeNull();
      return item!;
    });
    const sends = fake.received.filter((frame) => frame.type === "send_input" || frame.type === "start_thread").length;
    const selectAll = /Mac|iPhone|iPad/i.test(navigator.platform) ? "{Meta>}a{/Meta}" : "{Control>}a{/Control}";
    await userEvent.click(providerSkill);
    await vi.waitFor(() => expect(editor.querySelector('[data-composer-skill-chip="true"]')).not.toBeNull());
    expect(fake.received.filter((frame) => frame.type === "send_input" || frame.type === "start_thread")).toHaveLength(sends);
    await userEvent.keyboard(`${selectAll}{Backspace}`);
    await userEvent.keyboard("/skill:workspace");
    const globalSkill = await vi.waitFor(() => {
      const item = document.querySelector<HTMLElement>('[data-composer-item-id="skill:catalog:codex:workspace-skill"]');
      expect(item).not.toBeNull();
      return item!;
    });
    await userEvent.click(globalSkill);
    await vi.waitFor(() => expect(editor.querySelector('[data-composer-skill-chip="true"]')).not.toBeNull());
    expect(fake.received.filter((frame) => frame.type === "send_input" || frame.type === "start_thread")).toHaveLength(sends);
    await userEvent.keyboard(`${selectAll}{Backspace}`);
    await userEvent.keyboard("/workspace");
    await vi.waitFor(() => {
      const element = document.querySelector<HTMLElement>('[data-composer-item-id="provider-slash-command:codex:workspace-review"]');
      expect(element).not.toBeNull();
    });
    expect(document.querySelector('[data-composer-item-id="provider-slash-command:codex:wrong-instance"]')).toBeNull();
    expect(document.querySelector('[data-composer-item-id="provider-slash-command:codex:machine-only"]')).toBeNull();
    await userEvent.keyboard("{Enter}");
    await vi.waitFor(() => expect(editor.textContent).toBe("/workspace-review "));
    expect(fake.received.filter((frame) => frame.type === "send_input" || frame.type === "start_thread")).toHaveLength(sends);
  } finally {
    root.unmount();
    installProviderPort(null);
    port.dispose();
    client.close();
    host.remove();
  }
});
