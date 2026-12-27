// G34 (P3-T): the thread drawer's height cap reserves the real header and composer, as v1 ChatView passes
// composerReservedHeight (ChatView.tsx:2341-2353, :4104) and the drawer reads [data-chat-header] inside [data-chat-column]
// (ThreadTerminalDrawer.tsx:1590-1610, terminalDrawerLayout.ts:36-44). Real drawer, demo host, Chromium.
import { useState } from "react";
import { ThreadId } from "@goat2/contracts";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat2/client/runtime/shared/keybindings";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld, withProjectScripts } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { useTerminalUiStateStore } from "../terminalUiStateStore";
import { PersistentThreadTerminalDrawer } from "../components/PersistentThreadTerminals.tsx";
import { toggleThreadTerminalDrawer, useThreadTerminalDrawer, V1ThreadTerminal } from "../V1ThreadTerminal";
import { LEGACY_WORKTREE_UPDATE_REASON, effectiveWritableThreadCwd } from "../host/threadCwd.ts";
import { useProjectScriptRunError, useProjectScriptRunner, useThreadTerminalCwd } from "./projectScripts.tsx";
import { threadRefOf } from "./projectScriptRun";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useTerminalUiStateStore.getState().removeTerminalUiState(threadRefOf("t-copy"));
});

function Column({ threadId, cwd }: { threadId: string; cwd: string }) {
  const [composerArea, setComposerArea] = useState<HTMLDivElement | null>(null);
  return (
    <div data-chat-column="" style={{ display: "flex", flexDirection: "column", height: 400, width: 900 }}>
      <div data-chat-header="" style={{ flexShrink: 0, height: 40 }} />
      <div style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0 }}>
        <div style={{ flex: 1, minHeight: 0 }} />
        <div ref={setComposerArea} data-composer-area="" style={{ flexShrink: 0, height: 150 }} />
      </div>
      <V1ThreadTerminal threadId={threadId} cwd={cwd} composerArea={composerArea} />
    </div>
  );
}

it("caps the drawer at the column minus the measured header and composer, and follows both as they resize", async () => {
  const world = demoWorld();
  const fake = new FakeHost(world, { connect: "open", now: () => "2026-11-28T15:41:00.000Z" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  const box = document.createElement("div");
  document.body.append(box);
  const root = createRoot(box);
  cleanups.push(() => { root.unmount(); box.remove(); });
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <Column threadId="t-copy" cwd={world.threads["t-copy"]!.card.engine.cwd} />
    </HostProvider>,
  );
  // A stored height far above any cap, so the drawer shows its cap.
  useTerminalUiStateStore.getState().setTerminalHeight(threadRefOf("t-copy"), 5000);
  toggleThreadTerminalDrawer("t-copy");
  const drawerHeight = () => document.querySelector("[data-thread-terminal-drawer]")?.getBoundingClientRect().height ?? -1;
  // The window cap (75% of the viewport) stays above the column's budget in this test.
  expect(Math.floor(window.innerHeight * 0.75)).toBeGreaterThan(210);
  await expect.poll(drawerHeight).toBe(400 - 40 - 150);

  box.querySelector<HTMLElement>("[data-composer-area]")!.style.height = "100px";
  await expect.poll(drawerHeight).toBe(400 - 40 - 100);
  box.querySelector<HTMLElement>("[data-chat-header]")!.style.height = "80px";
  await expect.poll(drawerHeight).toBe(400 - 80 - 100);
});

it("opens a thread terminal in the effective cwd when no launch context is supplied", async () => {
  const world = demoWorld();
  const card = world.threads["t-copy"]!.card;
  card.engine = { ...card.engine, cwd: "/project" };
  card.effectiveCwd = "/worktrees/copy";
  const fake = new FakeHost(world, { connect: "open" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  const box = document.createElement("div");
  document.body.append(box);
  const root = createRoot(box);
  cleanups.push(() => { root.unmount(); client.close(); box.remove(); });
  await expect.poll(() => client.getSnapshot().state.cards[card.id]?.effectiveCwd).toBe("/worktrees/copy");
  const threadRef = threadRefOf(card.id);
  useTerminalUiStateStore.getState().setTerminalOpen(threadRef, true);
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <PersistentThreadTerminalDrawer threadRef={threadRef} threadId={ThreadId.make(card.id)} active
        composerHeight={0} launchContext={null} keybindings={DEFAULT_RESOLVED_KEYBINDINGS}
        splitShortcutLabel={undefined} splitVerticalShortcutLabel={undefined} newShortcutLabel={undefined}
        closeShortcutLabel={undefined} onAddTerminalContext={() => {}} />
    </HostProvider>,
  );
  await expect.poll(() => fake.received.find((frame) => frame.type === "terminal_open")?.cwd).toBe("/worktrees/copy");
});

it("refuses project-root fallback for terminals and project scripts on a legacy worktree card with a projectId", async () => {
  const world = withProjectScripts(demoWorld());
  const project = world.projects![0]!;
  const entry = world.threads["t-copy"]!;
  const { effectiveCwd: _effectiveCwd, ...withoutEffective } = entry.card;
  entry.card = {
    ...withoutEffective,
    projectId: project.id,
    engine: { ...entry.card.engine, cwd: project.workspaceRoot },
    workspace: {
      mode: "worktree",
      root: project.workspaceRoot,
      worktreePath: "/worktrees/legacy-copy",
      branch: "goat2/legacy",
      baseRef: "main",
      managed: true,
      preparation: null,
    },
  };
  const fake = new FakeHost(world, { connect: "open", now: () => "2026-11-28T15:41:00.000Z" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  const box = document.createElement("div");
  document.body.append(box);
  const root = createRoot(box);
  const threadRef = threadRefOf(entry.card.id);
  useTerminalUiStateStore.getState().setTerminalOpen(threadRef, true);
  let projectsLoaded = false;
  const unwatch = client.watchProjects((feed) => {
    if (feed.projects.some((p) => p.id === project.id)) projectsLoaded = true;
  });
  cleanups.push(() => { unwatch(); root.unmount(); client.close(); box.remove(); });
  let latest: { folder: string | null; available: boolean; runError: string | null; trigger: (() => void) | null } = {
    folder: "unset",
    available: true,
    runError: null,
    trigger: null,
  };
  function Probe() {
    const writable = effectiveWritableThreadCwd(entry.card);
    const folder = useThreadTerminalCwd(entry.card.id, writable.cwd);
    const drawer = useThreadTerminalDrawer(entry.card.id, writable.cwd);
    const { run } = useProjectScriptRunner(entry.card.id, writable.cwd);
    const { error } = useProjectScriptRunError(entry.card.id);
    latest = {
      folder,
      available: drawer.available,
      runError: error,
      trigger: run
        ? () => run(
            { id: "s1", name: "Test", command: "echo hi", icon: "play", runOnWorktreeCreate: false },
            { id: project.id, workspaceRoot: project.workspaceRoot } as never,
          )
        : null,
    };
    return <V1ThreadTerminal threadId={entry.card.id} cwd={writable.cwd} />;
  }
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <Probe />
    </HostProvider>,
  );
  await expect.poll(() => client.getSnapshot().state.cards[entry.card.id]?.id).toBe(entry.card.id);
  await expect.poll(() => projectsLoaded).toBe(true);
  expect(latest.folder).toBeNull();
  expect(latest.available).toBe(false);
  latest.trigger?.();
  await expect.poll(() => latest.runError).toBe(LEGACY_WORKTREE_UPDATE_REASON);
  expect(fake.received.filter((frame) => frame.type === "terminal_open")).toHaveLength(0);
});
