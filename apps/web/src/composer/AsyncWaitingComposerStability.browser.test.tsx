import { readRenderCounts, resetRenderCounts } from "../test/reactRenderCounter";
import { useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import type { HostFrame, LogLine, ThreadCard } from "@goat2/contracts-rs";
import { ComposerBanner } from "../components/chat/ComposerBanner.tsx";
import { ComposerBannerStack } from "../components/chat/ComposerBannerStack.tsx";
import { ComposerSurface } from "../components/chat/ComposerSurface.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { blankCard, FakeHost, line } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { Transport } from "../host/transport.ts";
import { ThreadColumn } from "../threads/ThreadMode.tsx";
import { __resetComposerDraftStoreForTests } from "./composerDraftStore.ts";

const AT = "2026-12-13T10:00:00.000Z";
const WAITING_LABEL = "Watch ci:full 49099445368 (6deac2c68d7d) to completion";

const raf = (count = 1) =>
  new Promise<void>((resolve) => {
    const step = (remaining: number) => {
      if (remaining <= 0) resolve();
      else requestAnimationFrame(() => step(remaining - 1));
    };
    step(count);
  });

afterEach(() => {
  __resetComposerDraftStoreForTests({ clearStorage: true });
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-motion-rest");
  document.documentElement.removeAttribute("data-reduced-motion");
  document.documentElement.style.fontSize = "";
});

function LiveThreadHarness({ client, threadId }: { readonly client: HostClient; readonly threadId: string }) {
  const card = useSyncExternalStore(
    (onStoreChange) => client.subscribe(onStoreChange),
    () => client.getSnapshot().state.cards[threadId],
  );
  if (!card) return null;
  return <ThreadColumn card={card} onStarted={vi.fn()} />;
}

async function mountWaitingThread(theme: "light" | "dark") {
  document.documentElement.classList.toggle("dark", theme === "dark");
  const world = demoWorld();
  const threadId = "t-async-wait";
  const baseCard = blankCard(threadId, "user", "Async waiting flicker test", AT, {
    botId: null,
    parent: null,
    model: "gpt-6-astra",
    cwd: "/demo/repo",
  });
  const makeCard = (activeProcesses: ReadonlyArray<Record<string, unknown>>): ThreadCard =>
    ({
      ...baseCard,
      cardSeq: 9,
      status: "idle",
      activeRunId: null as unknown as string,
      appliedSeq: 3,
      activeBackgroundProcesses: activeProcesses,
    }) as unknown as ThreadCard;

  const initialCard = makeCard([
    {
      processId: "proc-watch-1",
      label: WAITING_LABEL,
      mode: "command",
      startedAt: AT,
    },
  ]);

  const lines: LogLine[] = [
    line(1, AT, {
      type: "thread.created",
      kind: baseCard.kind,
      title: baseCard.title,
      projectId: null,
      botId: null,
      parent: null,
      engine: baseCard.engine,
      followUpMode: baseCard.followUpMode,
    }),
    line(2, AT, {
      type: "run.started",
      runId: "run-1",
      inputIds: [],
      generation: 1,
      engineRef: null,
    }),
    line(3, AT, {
      type: "run.finished",
      runId: "run-1",
      outcome: "completed",
      reason: null as unknown as string,
      tokenUsage: null as never,
    }),
  ];

  world.threads[threadId] = { card: initialCard, lines };

  const fake = new FakeHost(world, { runStepMs: 60_000 });
  const listeners = new Set<Parameters<Transport["onFrame"]>[0]>();
  const transport: Transport = {
    get state() {
      return fake.state;
    },
    send(frame) {
      fake.send(frame);
    },
    close: () => fake.close(),
    onState: (cb) => fake.onState(cb),
    onFrame: (cb) => {
      listeners.add(cb);
      const off = fake.onFrame((frame) => {
        cb(
          frame.type === "thread_caught_up"
            ? { ...frame, nativeAgents: [], nativeAgentsFrom: 1, nativeAgentsTruncated: 0 }
            : frame,
        );
      });
      return () => {
        listeners.delete(cb);
        off();
      };
    },
  };

  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "async-wait" });
  await page.viewport(1080, 680);
  const host = document.createElement("div");
  host.style.cssText = `height:620px;width:960px;display:flex;background:${theme === "dark" ? "#161920" : "#ffffff"};`;
  document.body.append(host);
  const root = createRoot(host);
  root.render(
    <HostProvider value={{ client, now: () => new Date(AT), desktop: false, build: null }}>
      <LiveThreadHarness client={client} threadId={threadId} />
    </HostProvider>,
  );

  await vi.waitFor(() => expect(client.getSnapshot().state.threads[threadId]?.caughtUp).toBe(true), {
    timeout: 10_000,
  });
  await vi.waitFor(() => {
    const surface = host.querySelector<HTMLElement>('[data-composer-banner-surface="attached"]');
    expect(surface?.textContent).toContain("Waiting");
    expect(surface?.textContent).toContain(WAITING_LABEL);
  });

  const emitCard = (card: ThreadCard) => {
    const subId = client.getSnapshot().state.cardsSubId;
    const frame: HostFrame = { type: "card_changed", subId, card } as unknown as HostFrame;
    for (const cb of listeners) cb(frame);
  };

  return {
    host,
    root,
    client,
    makeCard,
    emitCard,
    cleanup: () => {
      root.unmount();
      client.close();
      host.remove();
    },
  };
}

describe("Async waiting bottom composer stability", () => {
  it.each(["light", "dark"] as const)(
    "renders the Waiting banner without backdrop-filter/mask-image/infinite pulse and stays completely stable across identical card refreshes (%s)",
    async (theme) => {
      const ctx = await mountWaitingThread(theme);
      try {
        await raf(10);

        const bannerSurface = ctx.host.querySelector<HTMLElement>('[data-composer-banner-surface="attached"]');
        const composerMain = ctx.host.querySelector<HTMLElement>("[data-chat-composer-main-surface]");
        expect(bannerSurface).not.toBeNull();
        expect(composerMain).not.toBeNull();

        // 1. Opaque trimmed pseudo-element: zero backdrop-filter, zero mask-image, bottom stops at 1rem (16px).
        const beforeStyle = getComputedStyle(bannerSurface!, "::before");
        expect(beforeStyle.backdropFilter).toBe("none");
        expect(beforeStyle.maskImage).toBe("none");
        expect(Number.parseFloat(beforeStyle.bottom)).toBeCloseTo(16, 1);

        const composerArea =
          ctx.host.querySelector<HTMLElement>("[data-chat-composer-area]") ??
          composerMain!.closest<HTMLElement>("div") ??
          ctx.host;
        await page.screenshot({
          element: composerArea,
          path: `../../../../.vitest/async-waiting-composer-${theme}.png`,
        });

        // 2. Zero running infinite animations inside the Waiting banner or composer surface.
        const runningAnimations = [
          bannerSurface!,
          ...bannerSurface!.querySelectorAll("*"),
          composerMain!,
          ...composerMain!.querySelectorAll("*"),
        ].flatMap((el) => el.getAnimations().filter((anim) => anim.playState === "running"));
        expect(runningAnimations).toHaveLength(0);

        // 3. Repeated identical same-cardSeq card_changed refreshes must trigger 0 React renders, 0 DOM mutations,
        //    0 banner remounts, and 0 rect shifts on the banner or composer surface.
        const bannerRectBefore = bannerSurface!.getBoundingClientRect();
        const composerRectBefore = composerMain!.getBoundingClientRect();
        const mutations: MutationRecord[] = [];
        const observer = new MutationObserver((records) => mutations.push(...records));
        observer.observe(ctx.host, { attributes: true, childList: true, subtree: true, characterData: true });

        resetRenderCounts();
        for (let i = 0; i < 5; i += 1) {
          ctx.emitCard(
            ctx.makeCard([
              {
                processId: "proc-watch-1",
                label: WAITING_LABEL,
                mode: "command",
                startedAt: AT,
              },
            ]),
          );
          await raf(4);
        }
        await raf(10);

        const counts = readRenderCounts();
        observer.disconnect();

        expect(counts.commits).toBe(0);
        expect(counts.byName.get("ThreadColumn") ?? 0).toBe(0);
        expect(counts.byName.get("V1ThreadComposer") ?? 0).toBe(0);
        expect(counts.byName.get("ThreadComposerBannerStack") ?? 0).toBe(0);
        expect(mutations).toHaveLength(0);

        const bannerAfter = ctx.host.querySelector<HTMLElement>('[data-composer-banner-surface="attached"]');
        const composerAfter = ctx.host.querySelector<HTMLElement>("[data-chat-composer-main-surface]");
        expect(bannerAfter).toBe(bannerSurface);
        expect(composerAfter).toBe(composerMain);

        const bannerRectAfter = bannerAfter!.getBoundingClientRect();
        const composerRectAfter = composerAfter!.getBoundingClientRect();
        expect(Math.abs(bannerRectAfter.top - bannerRectBefore.top)).toBeLessThan(0.1);
        expect(Math.abs(bannerRectAfter.height - bannerRectBefore.height)).toBeLessThan(0.1);
        expect(Math.abs(composerRectAfter.top - composerRectBefore.top)).toBeLessThan(0.1);
        expect(Math.abs(composerRectAfter.height - composerRectBefore.height)).toBeLessThan(0.1);

        // 4. Genuine background process completion still updates immediately and clears the banner.
        ctx.emitCard(ctx.makeCard([]));
        await vi.waitFor(() => {
          expect(ctx.host.querySelector('[data-composer-banner-surface="attached"]')).toBeNull();
        });
      } finally {
        ctx.cleanup();
      }
    },
  );

  it.each([13, 14, 15])(
    "settles NoticeContent without a ResizeObserver oscillation loop at %dpx root font size when title overflows by <1.5px",
    async (rootFontPx) => {
      document.documentElement.style.fontSize = `${rootFontPx}px`;
      await page.viewport(900, 500);
      const host = document.createElement("div");
      host.setAttribute("data-v1", "");
      host.style.cssText = "padding:24px;width:760px;";
      document.body.append(host);
      const root = createRoot(host);

      try {
        root.render(
          <div data-testid="notice-container" style={{ width: "700px" }}>
            <ComposerBannerStack
              items={[
                {
                  id: "background-work:t-resize",
                  variant: "default",
                  priority: "activity",
                  icon: <span className="size-1.5 rounded-full bg-foreground" aria-hidden="true" />,
                  title: `Waiting · ${WAITING_LABEL}`,
                  actions: (
                    <>
                      <button type="button">Details</button>
                      <button type="button">Stop</button>
                    </>
                  ),
                },
              ]}
            />
          </div>,
        );

        await raf(4);
        const container = host.querySelector<HTMLDivElement>('[data-testid="notice-container"]');
        const contentEl = host.querySelector<HTMLElement>('[data-slot="composer-banner-content"]');
        const titleSpan = host.querySelector<HTMLSpanElement>('[data-slot="composer-banner-content"] span.truncate');
        expect(container).not.toBeNull();
        expect(contentEl).not.toBeNull();
        expect(titleSpan).not.toBeNull();

        // Measure the exact laid-out text width of the title while unconstrained, then shrink the container
        // so the title overflows its flex column by 0.25px–0.75px — squarely inside the old hardcoded
        // `offsetWidth + 4` over-reserve margin at 13px/14px/15px root font sizes (where `gap-1` is 3.25px–3.75px).
        const range = document.createRange();
        range.selectNodeContents(titleSpan!);
        const naturalTextWidth = range.getBoundingClientRect().width;
        const contentBoxWidth = contentEl!.getBoundingClientRect().width;
        const chromeWidth = 700 - contentBoxWidth;

        for (const overflowPx of [0.25, 0.5, 0.75]) {
          container!.style.width = `${chromeWidth + naturalTextWidth - overflowPx}px`;
          await raf(3);

          // Confirm overflow genuinely triggered and mounted the details button before watching for oscillation.
          expect(
            container!.querySelector('button[aria-label="Show title details"]'),
            `expected details trigger to mount at ${rootFontPx}px root with ${overflowPx}px overflow`,
          ).not.toBeNull();

          // Observe for 12 animation frames: the details button must NOT toggle on/off in a ResizeObserver loop.
          let toggleMutations = 0;
          const observer = new MutationObserver((records) => {
            toggleMutations += records.length;
          });
          observer.observe(container!, { childList: true, subtree: true });

          await raf(12);
          observer.disconnect();

          expect(toggleMutations, `oscillated at ${rootFontPx}px root with ${overflowPx}px overflow`).toBe(0);
        }

        // Widening back past the 1px hysteresis band must hide the details trigger again (never stuck open).
        container!.style.width = `${chromeWidth + naturalTextWidth + 4}px`;
        await raf(3);
        expect(container!.querySelector('button[aria-label="Show title details"]')).toBeNull();
      } finally {
        root.unmount();
        host.remove();
      }
    },
  );

  it.each(["light", "dark"] as const)(
    "keeps Request Dock and Prompt Stash Menu attached banner pseudo-elements trimmed at 1rem (no opaque 16px bottom skirt) (%s)",
    async (theme) => {
      document.documentElement.classList.toggle("dark", theme === "dark");
      await page.viewport(900, 500);
      const host = document.createElement("div");
      host.setAttribute("data-v1", "");
      host.setAttribute("data-goat2-dock", "");
      host.style.cssText = `padding:24px;width:640px;background:${theme === "dark" ? "#161920" : "#ffffff"};`;
      document.body.append(host);
      const root = createRoot(host);

      try {
        root.render(
          <div>
            <ComposerSurface.Host>
              <ComposerSurface.Main>
                <ComposerBanner.Attachment>
                  <ComposerBanner.Root variant="warning" density="comfortable">
                    <ComposerBanner.Row>
                      <ComposerBanner.Content>Approval required</ComposerBanner.Content>
                    </ComposerBanner.Row>
                  </ComposerBanner.Root>
                </ComposerBanner.Attachment>
                <div style={{ padding: "12px 16px", fontSize: "13px", opacity: 0.7 }}>
                  Composer body below request dock
                </div>
              </ComposerSurface.Main>
            </ComposerSurface.Host>
            <div data-prompt-stash-menu="true" className="mb-1" style={{ marginTop: "16px" }}>
              <ComposerBanner.Root density="comfortable">
                <ComposerBanner.Row>
                  <ComposerBanner.Content>Prompt stash</ComposerBanner.Content>
                </ComposerBanner.Row>
              </ComposerBanner.Root>
            </div>
          </div>,
        );

        await raf(3);
        const surfaces = [...host.querySelectorAll<HTMLElement>('[data-composer-banner-surface="attached"]')];
        expect(surfaces).toHaveLength(2);
        for (const surface of surfaces) {
          const before = getComputedStyle(surface, "::before");
          expect(before.backdropFilter).toBe("none");
          expect(before.maskImage).toBe("none");
          expect(Number.parseFloat(before.bottom)).toBeCloseTo(16, 1);
        }
        await page.screenshot({
          element: host,
          path: `../../../../.vitest/async-waiting-dock-and-stash-${theme}.png`,
        });
      } finally {
        root.unmount();
        host.remove();
      }
    },
  );

  it("pauses motion-safe:animate-status-pulse at data-motion-rest and disables it at data-reduced-motion", async () => {
    const host = document.createElement("div");
    host.setAttribute("data-v1", "");
    const dot = document.createElement("span");
    dot.className = "size-1.5 rounded-full motion-safe:animate-status-pulse";
    host.append(dot);
    document.body.append(host);

    try {
      await raf(2);
      expect(getComputedStyle(dot).animationName).toBe("status-pulse");
      expect(getComputedStyle(dot).animationPlayState).toBe("running");

      document.documentElement.setAttribute("data-motion-rest", "true");
      await raf(2);
      expect(getComputedStyle(dot).animationPlayState).toBe("paused");

      document.documentElement.removeAttribute("data-motion-rest");
      document.documentElement.setAttribute("data-reduced-motion", "true");
      await raf(2);
      expect(getComputedStyle(dot).animationName).toBe("none");
    } finally {
      host.remove();
    }
  });
});
