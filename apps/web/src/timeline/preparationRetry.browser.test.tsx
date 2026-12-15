// Lane goat2_ts_p5_worktree_flows item 3 (PRD part5 index.md 완료 조건 3 "준비 실패와 다시 시도"): a failed workspace
// preparation shows its failure row and Retry in the timeline; Retry re-prepares the same run with no new message
// (GOAT 1 TimelineWorkEntryRow.tsx:329-340 + useWorktreeSetup.ts:141-148 @ 916b5ccc1b2). GOAT 1 offers it on every
// environment it is connected to; GOAT 2 offers it for a thread on another machine when this host forwards thread
// commands there (host status remoteThreadCommands; goat2-host-peer thread_commands.rs forwards retry_thread).
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import type { LogLine, MachineRef, ThreadCard } from "@goat2/contracts-rs";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { blankCard, FakeHost, item, line } from "../host/fakeHost.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { Transport } from "../host/transport.ts";
import { ThreadColumn } from "../threads/ThreadMode.tsx";

const AT = "2026-12-05T08:00:00.000Z";
const STUDIO: MachineRef = { nodeId: "studio-1", name: "Mac Studio" };

interface MountOptions {
  readonly folderLog?: string;
  readonly failureMessage?: string;
  readonly machine?: MachineRef;
  readonly remoteThreadCommands?: boolean;
  /** Default: a failed workspace preparation. "providerWait": a run the host gave up waiting on. */
  readonly scene?: "preparation" | "providerWait";
}

async function mount(opts: MountOptions = {}) {
  const world = demoWorld();
  const threadId = "t-prep-retry";
  const base = blankCard(threadId, "user", "Prep retry thread", AT, { botId: null, parent: null, model: "gpt-6-astra", cwd: "/demo/repo" });
  const preparation = (opts.scene ?? "preparation") === "preparation";
  const card: ThreadCard = {
    ...base,
    ...(preparation
      ? {
          status: "queued",
          workspace: { mode: "worktree", root: "/demo/repo", worktreePath: null, branch: null, baseRef: "origin/main", managed: true, preparation: "failed" },
        }
      : {
          status: "idle",
          providerWait: {
            state: "exhausted",
            runId: "run-1",
            failure: { class: "transport_error", message: "stream disconnected", code: null, retryable: false },
            retry: { attempt: 3, maxAttempts: 5, retryDelayMs: null },
            since: AT,
          },
        }),
    ...(opts.machine ? { machine: opts.machine } : {}),
  } as ThreadCard;
  const lines: LogLine[] = [
    line(1, AT, { type: "thread.created", kind: card.kind, title: card.title, projectId: null, botId: null, parent: null, engine: card.engine, followUpMode: card.followUpMode }),
    line(2, AT, { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text: "Fix the README typo", clientRequestId: "req-1" } as unknown as Parameters<typeof line>[2]),
    ...(preparation
      ? [
          line(3, AT, {
            type: "item.completed",
            runId: "run-prep-1",
            engineLocator: null,
            item: {
              ...item(threadId, "run-prep-1", "prep-1", AT, {
                type: "workspace_preparation",
                error: opts.folderLog === undefined
                  ? opts.failureMessage ?? "Could not fetch origin: network is unreachable."
                  : "The workspace folder could not be read. Check the drive or network share, then retry.",
                canRetry: true,
                log: opts.folderLog ?? "git fetch origin main",
                ...(opts.folderLog !== undefined ? { reason: "folder_io_error" } : {}),
              }),
              status: "failed",
            },
          }),
        ]
      : [
          line(3, AT, { type: "run.started", runId: "run-1", inputIds: ["in-1"], generation: 1, engineRef: null }),
          line(4, AT, { type: "run.finished", runId: "run-1", outcome: "failed", reason: "stream disconnected", tokenUsage: null as unknown as import("@goat2/contracts-rs").ThreadTokenUsageSnapshot }),
        ]),
  ];
  world.threads[threadId] = { card: { ...card, appliedSeq: lines.length }, lines };

  const fake = new FakeHost(world, { runStepMs: 60_000 });
  const sentFrames: Array<Record<string, unknown>> = [];
  const listeners = new Set<Parameters<Transport["onFrame"]>[0]>();
  const transport: Transport = {
    get state() {
      return fake.state;
    },
    send(frame) {
      sentFrames.push(frame as unknown as Record<string, unknown>);
      if (frame.type === "subscribe_host_status") {
        const subId = frame.subId;
        queueMicrotask(() => listeners.forEach((cb) => cb({ type: "host_status", subId, remoteThreadCommands: opts.remoteThreadCommands === true } as unknown as Parameters<Parameters<Transport["onFrame"]>[0]>[0])));
        return;
      }
      if (frame.type === "retry_thread") {
        const reqId = frame.reqId;
        queueMicrotask(() => listeners.forEach((cb) => cb({ type: "command_result", reqId, ok: true, value: { threadId } })));
        return;
      }
      fake.send(frame);
    },
    close: () => fake.close(),
    onState: (cb) => fake.onState(cb),
    onFrame: (cb) => {
      listeners.add(cb);
      const off = fake.onFrame((frame) => {
        if (frame.type === "thread_caught_up") {
          cb({ ...frame, ...(opts.machine ? { machine: opts.machine } : {}), nativeAgents: [], nativeAgentsFrom: 1, nativeAgentsTruncated: 0 });
          return;
        }
        if (opts.machine && (frame.type === "thread_event" || frame.type === "thread_reset") && frame.threadId === threadId) {
          cb({ ...frame, machine: opts.machine });
          return;
        }
        cb(frame);
      });
      return () => {
        listeners.delete(cb);
        off();
      };
    },
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "prep-retry" });
  await page.viewport(920, 640);
  const host = document.createElement("div");
  host.style.cssText = "height:560px;width:820px;display:flex;background:#fff;";
  document.body.append(host);
  const root = createRoot(host);
  root.render(
    <HostProvider value={{ client, now: () => new Date(AT), desktop: false, build: null }}>
      <ThreadColumn card={world.threads[threadId]!.card} onStarted={vi.fn()} />
    </HostProvider>,
  );
  const key = threadKey(threadId, opts.machine);
  await vi.waitFor(() => expect((client.getSnapshot().state.threads[key] ?? client.getSnapshot().state.threads[threadId])?.caughtUp).toBe(true));
  if (opts.machine) await vi.waitFor(() => expect(client.remoteThreadCommands()).toBe(opts.remoteThreadCommands === true));
  return {
    host,
    sentFrames,
    retryButton: () => [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Retry") ?? null,
    cleanup() {
      root.unmount();
      client.close();
      host.remove();
    },
  };
}

it("shows a failed preparation's row with Retry, and Retry re-prepares the run with no new message", async () => {
  const ctx = await mount();
  try {
    const retry = await vi.waitFor(() => {
      expect(ctx.host.textContent).toContain("Could not fetch origin: network is unreachable.");
      const button = ctx.retryButton();
      expect(button).not.toBeNull();
      return button!;
    });
    expect(ctx.host.textContent).toContain("Show log");
    expect(ctx.host.querySelector("details pre")?.textContent).toBe("git fetch origin main");
    retry.click();
    retry.click();
    await vi.waitFor(() => expect(ctx.sentFrames.filter((f) => f.type === "retry_thread")).toHaveLength(1));
    const sent = ctx.sentFrames.find((f) => f.type === "retry_thread")!;
    expect(sent).toMatchObject({ type: "retry_thread", threadId: "t-prep-retry" });
    expect(sent.machine).toBeUndefined();
    expect(ctx.sentFrames.some((f) => f.type === "send_input")).toBe(false);
  } finally {
    ctx.cleanup();
  }
});

it("offers the same Retry for a thread on another machine when this host forwards its commands there", async () => {
  const ctx = await mount({ machine: STUDIO, remoteThreadCommands: true });
  try {
    const retry = await vi.waitFor(() => {
      expect(ctx.host.textContent).toContain("Could not fetch origin: network is unreachable.");
      const button = ctx.retryButton();
      expect(button).not.toBeNull();
      return button!;
    });
    retry.click();
    await vi.waitFor(() => expect(ctx.sentFrames.filter((f) => f.type === "retry_thread")).toHaveLength(1));
    expect(ctx.sentFrames.find((f) => f.type === "retry_thread")).toMatchObject({ threadId: "t-prep-retry", machine: STUDIO });
    expect(ctx.sentFrames.some((f) => f.type === "send_input")).toBe(false);
  } finally {
    ctx.cleanup();
  }
});

it("keeps Retry hidden for a thread on another machine when this host cannot forward it", async () => {
  const ctx = await mount({ machine: STUDIO, remoteThreadCommands: false });
  try {
    await vi.waitFor(() => expect(ctx.host.textContent).toContain("Could not fetch origin: network is unreachable."));
    expect(ctx.retryButton()).toBeNull();
  } finally {
    ctx.cleanup();
  }
});

it("offers Retry on another machine's run the host gave up waiting on", async () => {
  const ctx = await mount({ machine: STUDIO, remoteThreadCommands: true, scene: "providerWait" });
  try {
    const retry = await vi.waitFor(() => {
      expect(ctx.host.textContent).toContain("Lost the connection to the model");
      const button = ctx.retryButton();
      expect(button).not.toBeNull();
      return button!;
    });
    retry.click();
    await vi.waitFor(() => expect(ctx.sentFrames.find((f) => f.type === "retry_thread")).toMatchObject({ threadId: "t-prep-retry", machine: STUDIO }));
  } finally {
    ctx.cleanup();
  }
});

for (const theme of ["light", "dark"] as const) {
  it(`${theme} hides a blank preparation log and keeps Retry available`, async () => {
    const html = document.documentElement;
    const wasDark = html.classList.contains("dark");
    const scheme = html.style.colorScheme;
    const ctx = await mount({ folderLog: theme === "light" ? " \n\t" : "```\n\n```" });
    try {
      html.classList.toggle("dark", theme === "dark");
      html.style.colorScheme = theme;
      ctx.host.style.background = "var(--surface-well)";
      await vi.waitFor(() => expect(ctx.retryButton()).not.toBeNull());
      expect(ctx.host.textContent).toContain("Check the drive");
      await page.screenshot({ element: ctx.host, path: `../../../../.vitest/preparation-retry-${theme}.png` });
      expect(ctx.host.textContent).not.toContain("Show log");
      expect(ctx.host.querySelector("details pre")).toBeNull();
    } finally {
      ctx.cleanup();
      html.classList.toggle("dark", wasDark);
      html.style.colorScheme = scheme;
    }
  });
}

it("bounds a multiline failure summary while keeping Retry and the log available", async () => {
  const failureMessage = "Could not prepare workspace.\n" + "Remote disconnected.\n".repeat(35) + "End of diagnostic.";
  const ctx = await mount({ failureMessage });
  try {
    await vi.waitFor(() => expect(ctx.retryButton()).not.toBeNull());
    const row = ctx.host.querySelector<HTMLElement>('[data-v2-item-type="error"]')!;
    const body = row.querySelector<HTMLElement>("[data-card-preview]")!;
    expect(body?.textContent).toBe(failureMessage);
    const button = row.querySelector<HTMLButtonElement>(`[aria-controls="${body.id}"]`)!;
    const height = body.clientHeight;
    expect(height).toBeGreaterThan(0);
    expect(height).toBeLessThanOrEqual(3 * parseFloat(getComputedStyle(body).lineHeight) + 1);
    expect(button.textContent).toBe("Show more");
    button.click();
    await expect.poll(() => button.textContent).toBe("Show less");
    expect(body.clientHeight).toBeGreaterThan(height);
    expect(ctx.retryButton()).not.toBeNull();
    expect(row.querySelector("details pre")?.textContent).toBe("git fetch origin main");
    button.click();
    await expect.poll(() => body.clientHeight).toBe(height);
  } finally {
    ctx.cleanup();
  }
});
