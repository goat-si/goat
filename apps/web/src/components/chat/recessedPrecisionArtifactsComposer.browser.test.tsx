import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import "../../app.css";
import "../../index.css";
import "../../lift-entry.css";
import * as DateTime from "effect/DateTime";
import { HTML_RENDER_DEFAULT_FONTS, htmlRenderTheme } from "@goat2/client/html-render";
import { EnvironmentId, ProviderInstanceId, RunId, ThreadId, TurnItemId, type Handoff } from "@goat2/contracts";
import { DEFAULT_SANS_FONT_STACK } from "../../appearanceFonts.ts";
import { demoProviderEntries } from "../../host/fakeProviders.ts";
import { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "../../lib/themePaletteColors.ts";
import { ModelChip } from "../../providers/ModelChip.tsx";
import { ProvidersProvider } from "../../providers/context.tsx";
import type { HostProviderPort } from "../../providers/hostProviderPort.ts";
import { ContextUsageRing } from "../../threads/ContextUsageRing.tsx";
import { V1Boundary } from "../../V1Boundary.tsx";
import { V1I18n } from "../../i18n.tsx";
import { V1ThreadComposer } from "../../composer/V1ThreadComposer.tsx";
import ChatMarkdown from "../ChatMarkdown.tsx";
import { DiffCommentAnnotation } from "../diffs/DiffCommentAnnotation.tsx";
import { ChartJsonCard } from "./ChartJsonCard.tsx";
import { ComposerBannerStack } from "./ComposerBannerStack.tsx";
import { ComposerSurface } from "./ComposerSurface.tsx";
import { HandoffCard } from "./HandoffCard.tsx";
import { ProposedPlanCard } from "./ProposedPlanCard.tsx";
import { SecretRequestCard, type SecretRequestTurnItem } from "./SecretRequestCard.tsx";
import { backgroundWorkBannerItem } from "./ThreadActivityBanners.tsx";
import { ToolCallCard } from "./ToolCallCard.tsx";

const ENV_ID = EnvironmentId.make("env-phase11-12");
const THREAD_ID = ThreadId.make("t-phase11-12");

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.documentElement.classList.remove("dark", "light");
  document.documentElement.removeAttribute("data-theme");
});

function setTheme(theme: "light" | "dark") {
  document.documentElement.classList.toggle("dark", theme === "dark");
  document.documentElement.classList.toggle("light", theme === "light");
  document.documentElement.setAttribute("data-theme", theme);
  document.documentElement.style.colorScheme = theme;
}

function makeProvidersPort(): HostProviderPort {
  const entries = demoProviderEntries("2026-12-17T12:00:00.000Z");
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

function waitFrames(): Promise<void> {
  return new Promise((resolve) => {
    requestAnimationFrame(() =>
      requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
    );
  });
}

function mount(theme: "light" | "dark", node: React.ReactNode): HTMLElement {
  setTheme(theme);
  const host = document.createElement("div");
  host.style.width = "760px";
  host.style.padding = "16px";
  document.body.appendChild(host);
  const root = createRoot(host);
  root.render(
    <V1I18n>
      <V1Boundary>{node}</V1Boundary>
    </V1I18n>,
  );
  cleanup = () => {
    root.unmount();
    host.remove();
  };
  return host;
}

const SAMPLE_HANDOFF: Handoff = {
  handoffId: TurnItemId.make("ho-p11"),
  kind: "approval",
  title: "Approve release",
  reason: "Confirm release notes.",
  requestedBy: { threadId: THREAD_ID, providerInstanceId: ProviderInstanceId.make("codex"), path: "deploy.confirm" },
  target: { environmentId: ENV_ID, path: "deploy.confirm" },
  dedupeKey: "deploy:p11",
  state: "pending",
  expiresAt: null,
  createdAt: DateTime.makeUnsafe("2026-12-17T12:00:00.000Z"),
  actor: { type: "server" },
  apps: ["Safari", "Terminal"],
};

const SAMPLE_SECRET: SecretRequestTurnItem = {
  id: TurnItemId.make("sec-p11"),
  threadId: THREAD_ID,
  runId: RunId.make("run-p11"),
  nodeId: null,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal: 1,
  status: "pending",
  title: null,
  startedAt: DateTime.makeUnsafe("2026-12-17T12:00:00.000Z"),
  completedAt: null,
  updatedAt: DateTime.makeUnsafe("2026-12-17T12:00:00.000Z"),
  type: "secret_request",
  label: "API Token",
  reason: "Required for publish.",
  secretStatus: "pending",
};

describe("Phase 11 + 12 Recessed Precision invariants", () => {
  it("syncs htmlRenderTheme 5-step Recessed Precision surface tokens and Korean sans stack without overriding --hairline-width", () => {
    expect(HTML_RENDER_DEFAULT_FONTS.sans).toBe(DEFAULT_SANS_FONT_STACK);
    for (const [appearance, colors] of [
      ["light", GOAT_LIGHT_THEME_COLORS],
      ["dark", GOAT_DARK_THEME_COLORS],
    ] as const) {
      const theme = htmlRenderTheme(colors, appearance);
      expect(theme.variables["--surface-canvas"]).toBe(colors.canvas);
      expect(theme.variables["--surface-code-well"]).toBe(colors.codeBackground);
      expect(theme.variables["--surface-card"]).toBe(colors.surface);
      expect(theme.variables["--surface-card-raised"]).toBe(colors.surfaceRaised);
      expect(theme.variables["--surface-overlay"]).toBe(colors.surfaceOverlay);
      expect(theme.variables["--hairline-width"]).toBeUndefined();
    }
  });

  it.each(["light", "dark"] as const)(
    "removes all side stripes on alerts, blockquotes, diff comments, and cards and unifies code surfaces onto --surface-code-well (%s)",
    async (theme) => {
      const host = mount(
        theme,
        <div className="flex flex-col gap-3">
          <ChatMarkdown
            text={[
              "> [!NOTE]",
              "> Alert body with `inlineCode` and **강조 텍스트**.",
              "",
              "> Plain blockquote without side stripe.",
              "",
              "```ts",
              "const well = 1;",
              "```",
            ].join("\n")}
            cwd={undefined}
            environmentId={ENV_ID}
            isStreaming={false}
          />
          <div className="composer-tiptap">
            <blockquote>Composer draft quote</blockquote>
          </div>
          <DiffCommentAnnotation
            kind="comment"
            rangeLabel="L1-L2"
            text="Diff review comment"
            onCancel={() => {}}
            onComment={() => {}}
          />
          <ToolCallCard title="Shell">
            <span>ok</span>
          </ToolCallCard>
          <ProposedPlanCard
            planMarkdown={"# Plan\n\n- Step 1"}
            environmentId={ENV_ID}
            cwd={undefined}
            workspaceRoot={undefined}
          />
          <HandoffCard
            environmentId={ENV_ID}
            handoff={SAMPLE_HANDOFF}
            inherited={true}
            onResolve={async () => {}}
          />
          <SecretRequestCard
            environmentId={ENV_ID}
            item={SAMPLE_SECRET}
            visibility="local"
            onSubmit={async () => {}}
          />
          <ChartJsonCard
            code={JSON.stringify({
              type: "grouped-bar",
              title: "Latency",
              labels: ["A", "B"],
              showLegend: true,
              series: [
                { name: "Light", values: [10, 20] },
                { name: "Dark", values: [14, 18] },
              ],
              footer: "Unit: ms",
            })}
            isFinal={true}
          />
        </div>,
      );
      await waitFrames();

      const expectedCodeWell = theme === "light" ? "rgb(245, 246, 248)" : "rgb(16, 17, 20)";

      // 1. Alert card: full perimeter border (no 2px side-stripe asymmetry) on --surface-code-well.
      const alertEl = host.querySelector<HTMLElement>('[data-markdown-alert="note"]')!;
      const alertStyle = getComputedStyle(alertEl);
      expect(alertStyle.backgroundColor).toBe(expectedCodeWell);
      expect(alertStyle.borderLeftWidth).toBe(alertStyle.borderTopWidth);
      expect(alertStyle.borderLeftWidth).toBe(alertStyle.borderRightWidth);
      expect(Number.parseFloat(alertStyle.borderLeftWidth)).toBeLessThanOrEqual(1);
      expect(Number.parseFloat(alertStyle.borderTopLeftRadius)).toBeCloseTo(10, 0);

      // 2. Plain blockquote & composer-tiptap blockquote: full perimeter, zero 2px side stripe.
      for (const bq of host.querySelectorAll<HTMLElement>("blockquote")) {
        const s = getComputedStyle(bq);
        expect(s.backgroundColor).toBe(expectedCodeWell);
        expect(s.borderLeftWidth).toBe(s.borderTopWidth);
        expect(Number.parseFloat(s.borderLeftWidth)).toBeLessThanOrEqual(1);
      }

      // 3. Inline code & code block unified onto --surface-code-well, no double border on inner <pre>.
      const inlineCode = host.querySelector<HTMLElement>(".chat-markdown :not(pre) > code")!;
      expect(getComputedStyle(inlineCode).backgroundColor).toBe(expectedCodeWell);
      expect(Number.parseFloat(getComputedStyle(inlineCode).fontSize)).toBeGreaterThanOrEqual(12);

      const codeBlock = host.querySelector<HTMLElement>(".chat-markdown-codeblock")!;
      expect(getComputedStyle(codeBlock).backgroundColor).toBe(expectedCodeWell);
      const innerPre = codeBlock.querySelector<HTMLElement>("pre");
      expect(innerPre).not.toBeNull();
      expect(Number.parseFloat(getComputedStyle(innerPre!).borderTopWidth)).toBe(0);

      // 4. Korean bold >= 600.
      const strong = host.querySelector<HTMLElement>(".chat-markdown strong")!;
      expect(Number.parseInt(getComputedStyle(strong).fontWeight, 10)).toBeGreaterThanOrEqual(600);

      // 5. Diff comment annotation: full perimeter on --surface-code-well, zero 2px side stripe.
      const diffComment = host.querySelector<HTMLElement>("[data-diff-comment-annotation]")!;
      const diffStyle = getComputedStyle(diffComment);
      expect(diffStyle.backgroundColor).toBe(expectedCodeWell);
      expect(diffStyle.borderLeftWidth).toBe(diffStyle.borderTopWidth);
      expect(Number.parseFloat(diffStyle.borderLeftWidth)).toBeLessThanOrEqual(1);

      // 6. ToolCallCard, HandoffCard, SecretRequestCard on --surface-code-well.
      const toolCard = host.querySelector<HTMLElement>("[data-tool-call-card]")!;
      expect(getComputedStyle(toolCard).backgroundColor).toBe(expectedCodeWell);

      const handoffCard = host.querySelector<HTMLElement>("[data-handoff-card]")!;
      expect(getComputedStyle(handoffCard).backgroundColor).toBe(expectedCodeWell);

      const secretCard = host.querySelector<HTMLElement>("[data-secret-request-card]")!;
      expect(getComputedStyle(secretCard).backgroundColor).toBe(expectedCodeWell);

      // 7. ChartJsonCard on --surface-code-well with borderless legend chip (INV-03) and >=12px text.
      const chartCard = host.querySelector<HTMLElement>('[data-chart-json="true"]')!;
      expect(getComputedStyle(chartCard).backgroundColor).toBe(expectedCodeWell);
      const legendBtn = chartCard.querySelector<HTMLElement>("[data-chart-legend-item]");
      expect(legendBtn).not.toBeNull();
      expect(Number.parseFloat(getComputedStyle(legendBtn!).borderTopWidth)).toBe(0);
      expect(Number.parseFloat(getComputedStyle(legendBtn!).fontSize)).toBeGreaterThanOrEqual(12);
    },
  );

  it.each(["light", "dark"] as const)(
    "aligns ComposerBanner and ComposerSurface onto 14px var(--well-radius) with 10px borderless ContextStrip and zero default blur (%s)",
    async (theme) => {
      const port = makeProvidersPort();
      const bannerItem = backgroundWorkBannerItem({
        threadId: THREAD_ID,
        tasks: [
          {
            taskId: "task-1",
            kind: "subagent",
            description: "verify-composer-alignment",
            childThreadId: ThreadId.make("c-1"),
            startedAt: "2026-12-17T12:00:00.000Z",
          },
        ],
        stopDisabled: false,
        stopping: false,
        onStop: async () => {},
        onOpenThread: () => {},
      })!;

      const host = mount(
        theme,
        <ProvidersProvider port={port}>
          <V1ThreadComposer
            variant="thread"
            bannerDock={<ComposerBannerStack items={[bannerItem]} />}
            input={<div style={{ minHeight: 22 }}>Prompt</div>}
            runtimeMode="full-access"
            onRuntimeModeChange={() => {}}
            interactionMode="default"
            showInteractionModeToggle={true}
            onToggleInteractionMode={() => {}}
            picker={
              <>
                <ContextUsageRing
                  usage={{ usedTokens: 10_000, maxTokens: 200_000, inputTokens: 6_000, outputTokens: 4_000, cachedInputTokens: 0 }}
                  fallbackMaxTokens={200_000}
                  modelName="GPT-6.3 Astra"
                />
                <ModelChip
                  selection={{
                    instanceId: "codex",
                    model: "gpt-6.1-sol",
                    options: [{ id: "reasoningEffort", value: "high" }],
                  }}
                  onChange={() => {}}
                  label="Composer test"
                />
              </>
            }
            send={<button type="button" aria-label="Send">↑</button>}
            contextStrip={
              <ComposerSurface.ContextStrip>
                <span className="text-xs text-muted-foreground">Local · goat/378b3846</span>
              </ComposerSurface.ContextStrip>
            }
          />
        </ProvidersProvider>,
      );
      await waitFrames();

      const expectedComposerBg = theme === "light" ? "rgb(253, 253, 254)" : "rgb(43, 46, 53)";
      const mainSurface = host.querySelector<HTMLElement>("[data-chat-composer-main-surface]")!;
      const bannerSurface = host.querySelector<HTMLElement>('[data-composer-banner-surface="attached"]')!;
      const contextStrip = host.querySelector<HTMLElement>('[data-slot="composer-context-strip"]')!;

      const mainStyle = getComputedStyle(mainSurface);
      const bannerBefore = getComputedStyle(bannerSurface, "::before");
      const stripStyle = getComputedStyle(contextStrip);

      // 14px shoulder alignment across ComposerSurface & ComposerBanner.
      expect(Number.parseFloat(mainStyle.borderTopLeftRadius)).toBeCloseTo(14, 0);
      expect(Number.parseFloat(bannerBefore.borderTopLeftRadius)).toBeCloseTo(14, 0);
      expect(Number.parseFloat(bannerBefore.borderTopRightRadius)).toBeCloseTo(14, 0);
      // Concentric 10px borderless ContextStrip.
      expect(Number.parseFloat(stripStyle.borderBottomLeftRadius)).toBeCloseTo(10, 0);
      expect(Number.parseFloat(stripStyle.borderBottomRightRadius)).toBeCloseTo(10, 0);
      expect(stripStyle.borderLeftColor).toBe("rgba(0, 0, 0, 0)");

      // Solid opaque --surface-bevel-inner with zero default blur layers.
      expect(mainStyle.backgroundColor).toBe(expectedComposerBg);
      expect(bannerBefore.backgroundColor).toBe(expectedComposerBg);
      expect(mainStyle.backdropFilter).toBe("none");
      expect(bannerBefore.backdropFilter).toBe("none");
      expect(stripStyle.backdropFilter).toBe("none");

      // Resting inner composer controls stay borderless (INV-03) and preserve 26px control height.
      const modeTrigger = host.querySelector<HTMLElement>('[data-composer-shortcut="composer.mode"]')!;
      const modeStyle = getComputedStyle(modeTrigger);
      expect(modeStyle.borderTopColor).toBe("rgba(0, 0, 0, 0)");
      expect(Number.parseFloat(modeStyle.height)).toBeCloseTo(26, 1);
    },
  );
});
