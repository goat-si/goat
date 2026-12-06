import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import type { LogLine, MachineRef, ThreadCard } from "@goat2/contracts-rs";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { blankCard, FakeHost, line } from "../../../../host/fakeHost.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import type { Transport } from "../../../../host/transport.ts";
import { ThreadColumn } from "../../../../threads/ThreadMode.tsx";

const AT = "2026-12-04T12:00:00.000Z";
const SHOT_PREFIX = "../../../../../.vitest/composer-queue-above";

interface MountOptions {
  readonly queuedTexts?: ReadonlyArray<string>;
  readonly parentCardPatch?: Partial<ThreadCard> & Record<string, unknown>;
  readonly machine?: MachineRef;
  readonly remoteThreadCommands?: boolean;
  readonly theme?: "light" | "dark";
}

function setDocumentTheme(theme: "light" | "dark") {
  const root = document.documentElement;
  if (theme === "dark") {
    root.classList.add("dark");
    root.style.colorScheme = "dark";
  } else {
    root.classList.remove("dark");
    root.style.colorScheme = "light";
  }
}

/** Returns whichever composer container currently paints the visible card border (Host when standalone, Main when attached banners sit above). */
// Tailwind spells "no shadow" as a list of transparent zero-size layers.
function paintsNoShadow(boxShadow: string): boolean {
  return boxShadow === "none" || boxShadow.split(/,(?![^(]*\))/).every((layer) => layer.trim().startsWith("rgba(0, 0, 0, 0)"));
}

// The single-layer composer card (DESIGN.md) is painted by Host, or by Main while a banner is attached above it.
// Main draws its 1px rim as a ring outside its box, so its visible rect is one pixel larger on each side.
function resolveVisibleComposerCard(container: HTMLElement): { element: HTMLElement; rect: DOMRect } {
  const main = container.querySelector<HTMLElement>('[data-chat-composer-main-surface="true"]');
  const host = container.querySelector<HTMLElement>('[data-slot="composer-host"]');
  if (!main || !host) throw new Error("Missing composer host or main surface");
  if (getComputedStyle(host).backgroundColor !== "rgba(0, 0, 0, 0)") return { element: host, rect: host.getBoundingClientRect() };
  const r = main.getBoundingClientRect();
  return { element: main, rect: new DOMRect(r.x - 1, r.y - 1, r.width + 2, r.height + 2) };
}

async function mountThreadColumn(opts: MountOptions = {}) {
  const theme = opts.theme ?? "light";
  setDocumentTheme(theme);

  const world = demoWorld();
  const threadId = "t-queue-layout";
  const baseCard = blankCard(threadId, "user", "Queued messages layout thread", AT, {
    botId: null,
    parent: null,
    model: "gpt-6-astra",
    cwd: "/demo/repo",
  });
  const card: ThreadCard = {
    ...baseCard,
    status: "running",
    activeRunId: "run-queue-1",
    activeRunStartedAt: AT,
    ...(opts.machine ? { machine: opts.machine } : {}),
    ...(opts.parentCardPatch ?? {}),
  };

  const parentLines: LogLine[] = [
    line(1, AT, {
      type: "thread.created",
      kind: card.kind,
      title: card.title,
      projectId: null,
      botId: null,
      parent: null,
      engine: card.engine,
      followUpMode: card.followUpMode,
    }),
    line(2, AT, {
      type: "input.accepted",
      inputId: "in-active",
      from: { kind: "user" },
      mode: "followup",
      text: "Check the composer layout with queued follow-ups",
      clientRequestId: "req-active",
    }),
    line(3, AT, {
      type: "run.started",
      runId: "run-queue-1",
      inputIds: ["in-active"],
      generation: 1,
      engineRef: null,
    }),
    ...(opts.queuedTexts ?? []).map((text, index) =>
      line(4 + index, AT, {
        type: "input.accepted",
        inputId: `in-q-${index + 1}`,
        from: { kind: "user" },
        mode: "followup",
        text,
        clientRequestId: `req-q-${index + 1}`,
      }),
    ),
  ];

  const cardKey = threadKey(threadId, opts.machine);
  world.threads[threadId] = {
    card: { ...card, appliedSeq: parentLines.length },
    lines: parentLines,
  };

  const fake = new FakeHost(world, { runStepMs: 60_000 });
  const sentFrames: Array<Record<string, unknown>> = [];
  const listeners = new Set<(frame: unknown) => void>();
  const transport: Transport = {
    get state() {
      return fake.state;
    },
    send(frame) {
      sentFrames.push(frame as unknown as Record<string, unknown>);
      if (frame.type === "subscribe_host_status") {
        const subId = frame.subId;
        queueMicrotask(() => {
          listeners.forEach((cb) =>
            cb({
              type: "host_status",
              subId,
              remoteThreadCommands: opts.remoteThreadCommands === true,
            }),
          );
        });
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
          cb({
            ...frame,
            ...(opts.machine ? { machine: opts.machine } : {}),
            nativeAgents: [],
            nativeAgentsFrom: 1,
            nativeAgentsTruncated: 0,
          });
          return;
        }
        if (
          opts.machine &&
          (frame.type === "thread_event" || frame.type === "thread_reset") &&
          frame.threadId === threadId
        ) {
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

  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "composer-queue" });
  await page.viewport(920, 640);
  const host = document.createElement("div");
  host.style.cssText =
    theme === "dark"
      ? "height:560px;width:820px;display:flex;background:#181818;color:#ECECEC;"
      : "height:560px;width:820px;display:flex;background:#FFFFFF;color:#0D0D0D;";
  document.body.append(host);
  const root = createRoot(host);
  const onStarted = vi.fn();

  root.render(
    <HostProvider value={{ client, now: () => new Date(AT), desktop: false, build: null }}>
      <ThreadColumn card={world.threads[threadId]!.card} onStarted={onStarted} />
    </HostProvider>,
  );

  await vi.waitFor(() => {
    const t = client.getSnapshot().state.threads[cardKey] ?? client.getSnapshot().state.threads[threadId];
    expect(t?.caughtUp).toBe(true);
  });

  return {
    host,
    root,
    client,
    sentFrames,
    cleanup() {
      root.unmount();
      client.close();
      host.remove();
      setDocumentTheme("light");
    },
  };
}

const SIX_QUEUED = [
  "First queued follow-up: check composer height stays steady",
  "Second queued follow-up: verify attached border seam",
  "Third queued follow-up: verify dark mode seam shading",
  "Fourth queued follow-up: long queue should scroll cleanly",
  "Fifth queued follow-up: drag handle reorder works",
  "Sixth queued follow-up: collapse chevron rotates cleanly",
];

it.each(["light", "dark"] as const)(
  "stacks the queued messages panel above the composer as an attached surface without growing the composer card (%s)",
  async (theme) => {
    // Baseline without queued messages.
    const emptyCtx = await mountThreadColumn({ queuedTexts: [], theme });
    let baselineHeight = 0;
    try {
      await vi.waitFor(() => {
        expect(emptyCtx.host.querySelector('[data-chat-composer-main-surface="true"]')).not.toBeNull();
      });
      baselineHeight = resolveVisibleComposerCard(emptyCtx.host).rect.height;
      expect(baselineHeight).toBeGreaterThan(60);
    } finally {
      emptyCtx.cleanup();
    }

    const ctx = await mountThreadColumn({ queuedTexts: SIX_QUEUED, theme });
    try {
      await vi.waitFor(() => {
        expect(ctx.host.textContent).toContain("First queued follow-up");
      });

      const composerArea = ctx.host.querySelector<HTMLElement>("[data-chat-composer-area]");
      if (composerArea) {
        await page.screenshot({ element: composerArea, path: `${SHOT_PREFIX}-${theme}.png` });
      }

      // 1. Visible composer card height MUST remain unchanged when 6 queued messages are shown.
      const shell = ctx.host.querySelector<HTMLElement>('[data-slot="composer-shell"]')!;
      const hostEl = ctx.host.querySelector<HTMLElement>('[data-slot="composer-host"]')!;
      const mainSurface = ctx.host.querySelector<HTMLElement>('[data-chat-composer-main-surface="true"]')!;
      const visibleCard = resolveVisibleComposerCard(ctx.host);
      const cardRect = visibleCard.rect;
      expect(Math.abs(cardRect.height - baselineHeight)).toBeLessThanOrEqual(1.5);
      expect(visibleCard.element).toBe(mainSurface);

      // 2. Host yields the card to Main while the queue is attached (no rim, fill or float of its own), so the composer
      //    card itself owns the rim and keeps its height; no pseudo-element outline layers paint a second frame.
      expect(getComputedStyle(shell, "::before").content).toBe("none");
      expect(getComputedStyle(hostEl, "::after").content).toBe("none");
      expect(getComputedStyle(mainSurface, "::after").content).toBe("none");
      expect(getComputedStyle(hostEl).borderTopColor).toBe("rgba(0, 0, 0, 0)");
      expect(paintsNoShadow(getComputedStyle(hostEl).boxShadow)).toBe(true);
      expect(getComputedStyle(mainSurface).backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
      expect(getComputedStyle(mainSurface).boxShadow).toMatch(/0px 0px 0px 1px/);

      // 3. Queue must render as a GOAT 1 attached ComposerBanner surface (also read by resolveScrollToEndClearance).
      const queueSurface = ctx.host.querySelector<HTMLElement>(
        '[data-composer-queued-messages="true"][data-composer-banner-surface="attached"]',
      );
      expect(queueSurface).not.toBeNull();
      expect(queueSurface?.closest('[data-slot="composer-banner-attachment"]')).not.toBeNull();

      // 4. Queue surface sits strictly ABOVE the composer card (never inside it).
      expect(mainSurface.contains(queueSurface!)).toBe(false);
      const queueRect = queueSurface!.getBoundingClientRect();
      const overlapPx = parseFloat(getComputedStyle(queueSurface!, "::after").height) || 0;
      const visibleQueueBottom = queueRect.bottom - overlapPx;
      expect(queueRect.top).toBeLessThan(cardRect.top);
      expect(visibleQueueBottom).toBeLessThanOrEqual(cardRect.top + 1);

      // Queue rows list also terminates strictly above the composer card's top edge.
      const list = queueSurface!.querySelector<HTMLElement>("ol")!;
      expect(list).not.toBeNull();
      const scrollViewport = queueSurface!.querySelector<HTMLElement>('[data-slot="scroll-area-viewport"]')!;
      expect(scrollViewport).not.toBeNull();
      expect(scrollViewport.getBoundingClientRect().bottom).toBeLessThanOrEqual(cardRect.top);

      // 5. Queue surface is inset on both sides (GOAT 1 --chat-composer-drawer-inset: 22px) with rounded top corners.
      expect(queueRect.left).toBeGreaterThan(cardRect.left + 16);
      expect(queueRect.right).toBeLessThan(cardRect.right - 16);
      const beforeStyle = getComputedStyle(queueSurface!, "::before");
      expect(parseFloat(beforeStyle.borderTopLeftRadius)).toBeGreaterThanOrEqual(14);
      expect(parseFloat(beforeStyle.borderTopRightRadius)).toBeGreaterThanOrEqual(14);

      // 6. Long queue (6 items) caps height at max-h-32 (128px) and overflows vertically with scroll.
      expect(scrollViewport.clientHeight).toBeLessThanOrEqual(132);
      expect(scrollViewport.scrollHeight).toBeGreaterThan(scrollViewport.clientHeight);
    } finally {
      ctx.cleanup();
    }
  },
);

it("keeps collapse chevron, edit, Steer, remove, and drag + keyboard reorder working on the attached queue surface", async () => {
  const ctx = await mountThreadColumn({
    queuedTexts: ["Alpha message", "Beta message", "Gamma message"],
    theme: "light",
  });
  try {
    const queueSurface = await vi.waitFor(() => {
      const el = ctx.host.querySelector<HTMLElement>(
        '[data-composer-queued-messages="true"][data-composer-banner-surface="attached"]',
      );
      expect(el).not.toBeNull();
      return el!;
    });
    const mainSurface = ctx.host.querySelector<HTMLElement>('[data-chat-composer-main-surface="true"]')!;
    const expandedCardHeight = mainSurface.getBoundingClientRect().height;

    // 1. Collapse & expand chevron.
    const collapseBtn = queueSurface.querySelector<HTMLButtonElement>('[aria-label="Collapse queued messages"]')!;
    expect(collapseBtn.getAttribute("aria-expanded")).toBe("true");
    collapseBtn.click();
    const expandBtn = await vi.waitFor(() => {
      const btn = queueSurface.querySelector<HTMLButtonElement>('[aria-label="Expand queued messages"]');
      expect(btn).not.toBeNull();
      return btn!;
    });
    expect(expandBtn.getAttribute("aria-expanded")).toBe("false");
    expect(expandBtn.querySelector('[data-slot="composer-banner-actions"] svg')?.getAttribute("class")).toContain(
      "rotate-180",
    );
    expect(Math.abs(mainSurface.getBoundingClientRect().height - expandedCardHeight)).toBeLessThanOrEqual(1.5);
    expandBtn.click();
    await vi.waitFor(() => {
      expect(queueSurface.querySelector('[aria-label="Collapse queued messages"]')).not.toBeNull();
    });

    // 2. Keyboard arrow reorder from the grip button ([in-q-1, in-q-2, in-q-3] -> [in-q-2, in-q-1, in-q-3]).
    const grips = queueSurface.querySelectorAll<HTMLButtonElement>('[aria-label="Reorder queued message (arrow keys)"]');
    expect(grips.length).toBe(3);
    grips[0]!.focus();
    await userEvent.keyboard("{ArrowDown}");
    await vi.waitFor(() => {
      expect(
        ctx.sentFrames.some(
          (f) =>
            f.type === "reorder_queued" &&
            Array.isArray(f.inputIds) &&
            f.inputIds.join(",") === "in-q-2,in-q-1,in-q-3",
        ),
      ).toBe(true);
      expect(queueSurface.querySelector("ol > li")?.textContent).toContain("Beta message");
    });

    // 3. HTML5 drag-and-drop reorder armed from the grip handle: drag row 0 (in-q-2) below row 2 (in-q-3) -> [in-q-1, in-q-3, in-q-2].
    const reorderedGrips = queueSurface.querySelectorAll<HTMLButtonElement>(
      '[aria-label="Reorder queued message (arrow keys)"]',
    );
    const rows = queueSurface.querySelectorAll<HTMLLIElement>("ol > li");
    expect(rows.length).toBe(3);
    const dataTransfer = new DataTransfer();
    reorderedGrips[0]!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0 }));
    rows[0]!.dispatchEvent(new DragEvent("dragstart", { bubbles: true, cancelable: true, dataTransfer }));
    const lastRowRect = rows[2]!.getBoundingClientRect();
    rows[2]!.dispatchEvent(
      new DragEvent("dragover", {
        bubbles: true,
        cancelable: true,
        clientY: lastRowRect.bottom - 1,
        dataTransfer,
      }),
    );
    rows[2]!.dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer }));
    rows[0]!.dispatchEvent(new DragEvent("dragend", { bubbles: true, dataTransfer }));
    await vi.waitFor(() => {
      expect(
        ctx.sentFrames.some(
          (f) =>
            f.type === "reorder_queued" &&
            Array.isArray(f.inputIds) &&
            f.inputIds.join(",") === "in-q-1,in-q-3,in-q-2",
        ),
      ).toBe(true);
      expect(queueSurface.querySelector("ol > li")?.textContent).toContain("Alpha message");
    });

    // 4. Edit loads row 1 (Gamma message, in-q-3) into composer, marks the row active, and cancels cleanly.
    const editBtns = queueSurface.querySelectorAll<HTMLButtonElement>('[aria-label="Edit queued message"]');
    editBtns[1]!.click();
    await vi.waitFor(() => {
      expect(queueSurface.querySelector('li[aria-current="true"]')).not.toBeNull();
      expect(queueSurface.querySelector('[aria-label="Cancel editing queued message"]')).not.toBeNull();
    });
    const editor = ctx.host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;
    expect(editor.textContent).toContain("Gamma message");
    const cancelBtn = queueSurface.querySelector<HTMLButtonElement>('[aria-label="Cancel editing queued message"]')!;
    cancelBtn.click();
    await vi.waitFor(() => {
      expect(queueSurface.querySelector('li[aria-current="true"]')).toBeNull();
    });

    // 5. Steer sends promote_to_steer for row 0 (in-q-1).
    const steerBtns = queueSurface.querySelectorAll<HTMLButtonElement>('[aria-label="Steer now"]');
    expect(steerBtns.length).toBe(3);
    steerBtns[0]!.click();
    await vi.waitFor(() => {
      expect(ctx.sentFrames.some((f) => f.type === "promote_to_steer" && f.inputId === "in-q-1")).toBe(true);
    });

    // 6. Remove sends cancel_queued for the last remaining row (in-q-2).
    const removeBtns = queueSurface.querySelectorAll<HTMLButtonElement>('[aria-label="Delete queued message"]');
    expect(removeBtns.length).toBeGreaterThanOrEqual(1);
    removeBtns[removeBtns.length - 1]!.click();
    await vi.waitFor(() => {
      expect(ctx.sentFrames.some((f) => f.type === "cancel_queued" && f.inputId === "in-q-2")).toBe(true);
    });
  } finally {
    ctx.cleanup();
  }
});

it("stacks the queue cleanly above another attached composer banner and keeps remote-thread notice outside the composer", async () => {
  const ctx = await mountThreadColumn({
    queuedTexts: ["Remote first", "Remote second", "Remote third"],
    machine: { nodeId: "studio-1", name: "Mac Studio" },
    remoteThreadCommands: false,
    parentCardPatch: {
      goal: {
        objective: "Finish queue parity",
        status: "active",
        checks: 2,
      },
    },
    theme: "light",
  });
  try {
    const attached = await vi.waitFor(() => {
      const surfaces = [...ctx.host.querySelectorAll<HTMLElement>('[data-composer-banner-surface="attached"]')];
      expect(surfaces.length).toBe(2);
      return surfaces;
    });
    const mainSurface = ctx.host.querySelector<HTMLElement>('[data-chat-composer-main-surface="true"]')!;
    const mainRect = mainSurface.getBoundingClientRect();
    const queueSurface = ctx.host.querySelector<HTMLElement>('[data-composer-queued-messages="true"]')!;
    const goalBanner = attached.find((el) => el !== queueSurface)!;

    // Queue sits above the goal banner, which sits above the composer card.
    expect(queueSurface.getBoundingClientRect().top).toBeLessThan(goalBanner.getBoundingClientRect().top);
    expect(goalBanner.getBoundingClientRect().top).toBeLessThan(mainRect.top);
    const goalOverlap = parseFloat(getComputedStyle(goalBanner, "::after").height) || 0;
    expect(goalBanner.getBoundingClientRect().bottom - goalOverlap).toBeLessThanOrEqual(mainRect.top + 1);

    // Clicking a queue action on a locked remote thread shows the notice OUTSIDE and ABOVE the composer.
    const beforeCardHeight = mainRect.height;
    const editBtn = queueSurface.querySelector<HTMLButtonElement>('[aria-label="Edit queued message"]')!;
    editBtn.click();
    const alert = await vi.waitFor(() => {
      const el = [...ctx.host.querySelectorAll<HTMLElement>('[role="alert"]')].find((node) =>
        node.textContent?.includes("Queued messages of a thread on Mac Studio can't be changed from here yet."),
      );
      expect(el).toBeDefined();
      return el!;
    });
    expect(mainSurface.contains(alert)).toBe(false);
    expect(alert.getBoundingClientRect().bottom).toBeLessThanOrEqual(
      queueSurface.getBoundingClientRect().top + 1,
    );
    expect(alert.getBoundingClientRect().bottom).toBeLessThanOrEqual(
      mainSurface.getBoundingClientRect().top,
    );
    expect(Math.abs(mainSurface.getBoundingClientRect().height - beforeCardHeight)).toBeLessThanOrEqual(1.5);
    expect(ctx.sentFrames.some((f) => f.type === "edit_queued")).toBe(false);
  } finally {
    ctx.cleanup();
  }
});
