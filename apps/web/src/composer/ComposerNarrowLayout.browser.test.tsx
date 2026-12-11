import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { ThreadId } from "@goat2/contracts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ModelChip } from "../providers/ModelChip.tsx";
import { ProvidersProvider } from "../providers/context.tsx";
import type { HostProviderPort } from "../providers/hostProviderPort.ts";
import { ContextUsageRing } from "../threads/ContextUsageRing.tsx";
import { ComposerBannerStack } from "../components/chat/ComposerBannerStack.tsx";
import { backgroundWorkBannerItem } from "../components/chat/ThreadActivityBanners.tsx";
import { V1I18n } from "../i18n.tsx";
import { V1ThreadComposer } from "./V1ThreadComposer.tsx";

const WIDTHS = [360, 480, 640] as const;

let activeCleanup: (() => void) | null = null;

afterEach(() => {
  activeCleanup?.();
  activeCleanup = null;
});

function makeProvidersPort(): HostProviderPort {
  const entries = demoProviderEntries("2026-12-03T11:55:00.000Z");
  return {
    subscribe: (listener: (list: ReadonlyArray<unknown>) => void) => {
      listener(entries);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn().mockResolvedValue(undefined) as unknown as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

function flushFrames(): Promise<void> {
  return new Promise((resolve) => {
    requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(resolve, 60)));
  });
}

function rectOf(el: Element): DOMRect {
  return el.getBoundingClientRect();
}

function isVisiblyLaidOut(el: Element): boolean {
  const rect = el.getBoundingClientRect();
  const style = getComputedStyle(el);
  return (
    rect.width > 1 &&
    rect.height > 1 &&
    style.visibility !== "hidden" &&
    style.display !== "none" &&
    style.opacity !== "0"
  );
}

describe("Narrow composer layout & duplicate banner info icon (360 / 480 / 640px)", () => {
  it("never renders duplicate (i) info icons on background work banner across 360/480/640px", async () => {
    const host = document.createElement("div");
    host.style.margin = "0";
    document.body.appendChild(host);
    const root = createRoot(host);
    activeCleanup = () => {
      root.unmount();
      host.remove();
    };

    const port = makeProvidersPort();
    const bannerItem = backgroundWorkBannerItem({
      threadId: ThreadId.make("t-narrow-banner"),
      tasks: [
        {
          taskId: "task-1",
          kind: "subagent",
          description: "cc-01-build-and-verify",
          childThreadId: ThreadId.make("c-1"),
          startedAt: "2026-12-03T10:00:00.000Z",
        },
        {
          taskId: "task-2",
          kind: "subagent",
          description: "cc-02-review-pass",
          childThreadId: ThreadId.make("c-2"),
          startedAt: "2026-12-03T10:01:00.000Z",
        },
        {
          taskId: "task-3",
          kind: "subagent",
          description: "cc-03-mobile-gate",
          childThreadId: ThreadId.make("c-3"),
          startedAt: "2026-12-03T10:02:00.000Z",
        },
        {
          taskId: "task-4",
          kind: "subagent",
          description: "cc-04-linux-check",
          childThreadId: ThreadId.make("c-4"),
          startedAt: "2026-12-03T10:03:00.000Z",
        },
      ],
      stopDisabled: false,
      stopping: false,
      onStop: async () => {},
      onOpenThread: () => {},
    })!;

    for (const width of WIDTHS) {
      host.style.width = `${width}px`;
      root.render(
        <V1I18n>
          <ProvidersProvider port={port}>
            <div style={{ width: "100%" }}>
              <V1ThreadComposer
                variant="thread"
                bannerDock={<ComposerBannerStack items={[bannerItem]} />}
                input={<div style={{ minHeight: 22 }}>Ask anything</div>}
                runtimeMode="full-access"
                onRuntimeModeChange={() => {}}
                picker={null}
                send={<button type="button" aria-label="Send">↑</button>}
              />
            </div>
          </ProvidersProvider>
        </V1I18n>,
      );
      await flushFrames();

      const infoButtons = [
        ...host.querySelectorAll<HTMLButtonElement>(
          'button[aria-label="Show title details"], button[aria-label="Show notice details"]',
        ),
      ];
      expect(
        infoButtons.length,
        `width=${width}px should have at most 1 (i) info button, got ${infoButtons.length} (${infoButtons.map((b) => b.getAttribute("aria-label")).join(", ")})`,
      ).toBeLessThanOrEqual(1);

      const bannerSurface = host.querySelector<HTMLElement>('[data-slot="composer-banner"]')!;
      const surfaceRect = rectOf(bannerSurface);
      const actionButtons = [
        ...host.querySelectorAll<HTMLButtonElement>('[data-slot="composer-banner-actions"] button'),
      ].filter(isVisiblyLaidOut);
      expect(actionButtons.length, `width=${width}px should show Details + Stop`).toBeGreaterThanOrEqual(2);
      for (const btn of actionButtons) {
        expect(rectOf(btn).right, `width=${width}px action button within banner`).toBeLessThanOrEqual(surfaceRect.right + 2);
      }
      if (infoButtons[0]) {
        const infoRect = rectOf(infoButtons[0]);
        expect(infoRect.right, `width=${width}px info button must not overlap Details`).toBeLessThanOrEqual(
          rectOf(actionButtons[0]!).left + 2,
        );
        if (width === 360) {
          infoButtons[0].click();
          await flushFrames();
          const popup = document.querySelector<HTMLElement>('[aria-label="Notice details"]');
          expect(popup?.textContent).toContain("Waiting on 4 subagents");
          expect(popup?.textContent).toContain("cc-01-build-and-verify");
          expect(popup?.textContent).toContain("cc-04-linux-check");
          infoButtons[0].click();
          await flushFrames();
        }
      }
    }
  });

  it("keeps composer footer controls non-overlapping and within bounds at 360px, 480px, and 640px", async () => {
    const host = document.createElement("div");
    host.style.margin = "0";
    document.body.appendChild(host);
    const root = createRoot(host);
    activeCleanup = () => {
      root.unmount();
      host.remove();
    };

    const port = makeProvidersPort();

    for (const width of WIDTHS) {
      host.style.width = `${width}px`;
      root.render(
        <V1I18n>
          <ProvidersProvider port={port}>
            <div style={{ width: "100%" }}>
              <V1ThreadComposer
                variant="thread"
                input={<div style={{ minHeight: 22 }}>Ask anything</div>}
                runtimeMode="full-access"
                onRuntimeModeChange={() => {}}
                interactionMode="default"
                showInteractionModeToggle={true}
                onToggleInteractionMode={() => {}}
                voice={{ scopeKey: "thread:narrow", disabled: false, onTranscript: () => {} }}
                attachments={{
                  available: true,
                  items: [],
                  uploading: false,
                  add: () => {},
                  remove: () => {},
                  retry: () => {},
                  clearSent: () => {},
                  readyAttachments: () => [],
                } as unknown as React.ComponentProps<typeof V1ThreadComposer>["attachments"]}
                picker={
                  <>
                    <ContextUsageRing
                      usage={{ usedTokens: 42_000, maxTokens: 200_000, inputTokens: 30_000, outputTokens: 12_000, cachedInputTokens: 0 }}
                      fallbackMaxTokens={200_000}
                      modelName="GPT-6.1 Sol"
                    />
                    <ModelChip
                      selection={{
                        instanceId: "codex",
                        model: "gpt-6.1-sol",
                        options: [{ id: "reasoningEffort", value: "high" }],
                      }}
                      onChange={() => {}}
                      label="Narrow thread"
                    />
                  </>
                }
                send={
                  <button
                    type="button"
                    aria-label="Send"
                    style={{ width: 32, height: 32, borderRadius: 999, flexShrink: 0 }}
                  >
                    ↑
                  </button>
                }
              />
            </div>
          </ProvidersProvider>
        </V1I18n>,
      );
      await flushFrames();

      const footer = host.querySelector<HTMLElement>('[data-chat-composer-footer="true"]')!;
      const footerRect = rectOf(footer);
      const modelChip = host.querySelector<HTMLElement>("[data-model-chip]")!;
      const modelBtn = modelChip.querySelector<HTMLButtonElement>("button:not([data-model-effort])")!;
      const modelLogo = modelBtn.querySelector<HTMLElement>("svg")!;
      const effortBtn = modelChip.querySelector<HTMLButtonElement>("button[data-model-effort]")!;
      const modeBlock = host.querySelector<HTMLElement>('[data-resting-block="mode"]')!;
      const rightActions = host.querySelector<HTMLElement>('[data-chat-composer-actions="right"]')!;

      const modelBtnRect = rectOf(modelBtn);
      const modelLogoRect = rectOf(modelLogo);
      const effortRect = rectOf(effortBtn);
      const modeRect = rectOf(modeBlock);
      const rightRect = rectOf(rightActions);

      // 1. Model logo & button must NEVER overlap the effort button ("High").
      expect(
        modelLogoRect.right,
        `width=${width}px: model logo (${modelLogoRect.right.toFixed(1)}) overlaps effort (${effortRect.left.toFixed(1)})`,
      ).toBeLessThanOrEqual(effortRect.left + 1);
      expect(
        modelBtnRect.right,
        `width=${width}px: model button (${modelBtnRect.right.toFixed(1)}) overlaps effort (${effortRect.left.toFixed(1)})`,
      ).toBeLessThanOrEqual(effortRect.left + 1);

      // 2. Mode controls must not overlap ModelChip, and ModelChip must not overlap right actions.
      expect(
        modeRect.right,
        `width=${width}px: mode (${modeRect.right.toFixed(1)}) overlaps modelChip (${rectOf(modelChip).left.toFixed(1)})`,
      ).toBeLessThanOrEqual(rectOf(modelChip).left + 1);
      expect(
        effortRect.right,
        `width=${width}px: effort (${effortRect.right.toFixed(1)}) overlaps rightActions (${rightRect.left.toFixed(1)})`,
      ).toBeLessThanOrEqual(rightRect.left + 1);

      // 3. Everything must fit inside the footer without horizontal overflow.
      expect(
        rightRect.right,
        `width=${width}px: right actions (${rightRect.right.toFixed(1)}) overflow footer (${footerRect.right.toFixed(1)})`,
      ).toBeLessThanOrEqual(footerRect.right + 2);
      expect(
        footer.scrollWidth,
        `width=${width}px: footer scrollWidth (${footer.scrollWidth}) > clientWidth (${footer.clientWidth})`,
      ).toBeLessThanOrEqual(footer.clientWidth + 2);

      // 4. Narrow widths collapse labels to icon-only so items stay clean.
      const effortLabel = effortBtn.querySelector<HTMLElement>("[data-model-effort-label]");
      const effortIcon = effortBtn.querySelector<SVGElement>("[data-model-effort-icon]");
      const modelLabel = modelBtn.querySelector<HTMLElement>("[data-model-chip-label]");
      if (width === 360) {
        expect(effortIcon && isVisiblyLaidOut(effortIcon), "360px: effort icon visible").toBe(true);
        expect(effortLabel ? isVisiblyLaidOut(effortLabel) : false, "360px: effort label collapsed").toBe(false);
        expect(modelLabel ? isVisiblyLaidOut(modelLabel) : false, "360px: model label collapsed").toBe(false);
      } else if (width === 480) {
        expect(effortIcon && isVisiblyLaidOut(effortIcon), "480px: effort icon visible").toBe(true);
        expect(effortLabel ? isVisiblyLaidOut(effortLabel) : false, "480px: effort label collapsed").toBe(false);
      } else {
        expect(effortLabel && isVisiblyLaidOut(effortLabel), "640px: effort label visible").toBe(true);
        expect(modelLabel && isVisiblyLaidOut(modelLabel), "640px: model label visible").toBe(true);
      }
    }
  });
});
