import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import "../app.css";
import "../bot-home/botHome.css";
import "../index.css";
import "../lift-entry.css";
import { ComposerPrimaryActionButton } from "./ComposerPrimaryActionButton.tsx";
import { BotSidebar } from "../bot-home/BotSidebar.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { blankCard, FakeHost } from "../host/fakeHost.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { BotRowData } from "../host/store.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import type { HostProviderPort } from "../providers/hostProviderPort.ts";
import { ModelChip } from "../providers/ModelChip.tsx";
import { ContextUsageRing } from "../threads/ContextUsageRing.tsx";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { V1I18n } from "../i18n.tsx";
import { V1ThreadComposer } from "./V1ThreadComposer.tsx";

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

async function flushFramesAndTransitions(root: ParentNode): Promise<void> {
  await new Promise<void>((resolve) => {
    requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
  });
  const animations = [...root.querySelectorAll("*")]
    .flatMap((el) => el.getAnimations())
    .filter((anim) => Number.isFinite(anim.effect?.getComputedTiming().iterations ?? 1));
  if (animations.length > 0) {
    await Promise.all(animations.map((anim) => anim.finished.catch(() => {})));
    await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
  }
}

describe("Micro-polish Chromium regressions: Composer Send/Stop stability & Pinned bot tile selection", () => {
  it("keeps 0.0px horizontal shift and identical 28x28 footprint across Disabled Send -> Enabled Send -> Stop -> Stopping -> Disabled Send", async () => {
    const host = document.createElement("div");
    host.style.width = "760px";
    host.style.margin = "0";
    document.body.appendChild(host);
    const root = createRoot(host);
    activeCleanup = () => {
      root.unmount();
      host.remove();
    };

    const port = makeProvidersPort();
    const requestStop = vi.fn();
    const onSend = vi.fn();

    type Phase = "send-disabled" | "send-ready" | "stop" | "stopping" | "send-disabled-after";
    const renderPhase = (phase: Phase) => {
      const mode = phase === "stop" || phase === "stopping" ? "stop" : "send";
      const canSend = phase === "send-ready";
      const isStopping = phase === "stopping";
      root.render(
        <V1I18n>
          <ProvidersProvider port={port}>
            <div style={{ width: "100%" }}>
              <V1ThreadComposer
                variant="thread"
                input={<div style={{ minHeight: 22 }}>Ask anything</div>}
                runtimeMode="full-access"
                onRuntimeModeChange={() => {}}
                voice={{ scopeKey: "thread:polish", onTranscript: () => {} }}
                picker={
                  <div style={{ display: "flex", alignItems: "center", gap: 2, minWidth: 0, flexShrink: 1 }}>
                    <ContextUsageRing
                      usage={{ usedTokens: 42_000, maxTokens: 200_000 }}
                      modelName="Hydrogen"
                    />
                    <ModelChip
                      variant="composer"
                      label="Polish thread"
                      selection={{
                        instanceId: "codex",
                        model: "gpt-5.4",
                        options: { reasoningEffort: "high" } as unknown as { id: string; value: string | boolean }[],
                      }}
                      onChange={() => {}}
                    />
                  </div>
                }
                send={
                  <ComposerPrimaryActionButton
                    mode={mode}
                    canSend={canSend}
                    sendAriaLabel="Send"
                    onSend={onSend}
                    stop={{ isStopping, requestStop }}
                  />
                }
              />
            </div>
          </ProvidersProvider>
        </V1I18n>,
      );
    };

    interface Snapshot {
      readonly buttonNode: HTMLButtonElement;
      readonly buttonRect: DOMRect;
      readonly micRect: DOMRect;
      readonly chipRect: DOMRect;
      readonly ringRect: DOMRect;
      readonly backgroundColor: string;
      readonly transitionProperty: string;
    }

    const snapshots = new Map<Phase, Snapshot>();
    const phases: readonly Phase[] = [
      "send-disabled",
      "send-ready",
      "stop",
      "stopping",
      "send-disabled-after",
    ];

    for (const phase of phases) {
      renderPhase(phase);
      await flushFramesAndTransitions(host);
      const buttonNode = host.querySelector<HTMLButtonElement>("[data-composer-primary-action]")!;
      const micNode = host.querySelector<HTMLElement>("[data-composer-voice-button]")!;
      const chipNode = host.querySelector<HTMLElement>("[data-model-chip]")!;
      const ringNode = host.querySelector<HTMLElement>('[aria-label*="Context window"], [data-context-usage-ring], button[aria-haspopup="dialog"]')!;
      expect(buttonNode).not.toBeNull();
      expect(micNode).not.toBeNull();
      expect(chipNode).not.toBeNull();
      expect(ringNode).not.toBeNull();

      const style = getComputedStyle(buttonNode);
      snapshots.set(phase, {
        buttonNode,
        buttonRect: buttonNode.getBoundingClientRect(),
        micRect: micNode.getBoundingClientRect(),
        chipRect: chipNode.getBoundingClientRect(),
        ringRect: ringNode.getBoundingClientRect(),
        backgroundColor: style.backgroundColor,
        transitionProperty: style.transitionProperty,
      });
    }

    const base = snapshots.get("send-disabled")!;
    expect(base.buttonRect.width).toBe(26);
    expect(base.buttonRect.height).toBe(26);
    expect(base.transitionProperty).toContain("background-color");

    for (const phase of phases) {
      const snap = snapshots.get(phase)!;
      // Same persistent <button> DOM instance stays mounted across all Send <-> Stop transitions.
      expect(snap.buttonNode, `phase=${phase} should reuse the same DOM button`).toBe(base.buttonNode);
      expect(snap.buttonRect.width, `phase=${phase} width`).toBe(26);
      expect(snap.buttonRect.height, `phase=${phase} height`).toBe(26);
      expect(Math.abs(snap.buttonRect.left - base.buttonRect.left), `phase=${phase} button left drift`).toBe(0);
      expect(Math.abs(snap.buttonRect.right - base.buttonRect.right), `phase=${phase} button right drift`).toBe(0);
      expect(Math.abs(snap.micRect.left - base.micRect.left), `phase=${phase} mic left drift`).toBe(0);
      expect(Math.abs(snap.chipRect.left - base.chipRect.left), `phase=${phase} model chip left drift`).toBe(0);
      expect(Math.abs(snap.ringRect.left - base.ringRect.left), `phase=${phase} context ring left drift`).toBe(0);
    }

    // Stop uses GOAT 2 neutral primary ink (matching Enabled Send), never harsh crimson red (#CD222A = rgb(205, 34, 42)).
    const ready = snapshots.get("send-ready")!;
    const stop = snapshots.get("stop")!;
    expect(stop.backgroundColor).toBe(ready.backgroundColor);
    expect(stop.backgroundColor).not.toBe("rgb(205, 34, 42)");
  });

  it("renders selected pinned bot tile with clean subtle fill and zero circular black ring around .bh-tile-face", async () => {
    const fakeHost = new FakeHost(demoWorld());
    const client = new HostClient(fakeHost, { outbox: { load: () => [], save: () => {} }, cache: null, demo: null });
    const host = document.createElement("div");
    host.style.width = "260px";
    host.style.margin = "0";
    document.body.appendChild(host);
    const root = createRoot(host);
    activeCleanup = () => {
      root.unmount();
      client.close();
      fakeHost.close();
      host.remove();
    };

    const rows: BotRowData[] = [
      { botId: "main", threadId: null, name: "GOAT", purpose: "Chief of staff", face: null, role: "main", state: "idle", line: "Ready", updatedAt: null, card: null },
      { botId: "scout", threadId: null, name: "Scout", purpose: "Research", face: null, role: "member", state: "idle", line: "Idle", updatedAt: null, card: { ...blankCard("t-scout", "bot", "Scout", "2026-12-01T00:00:00Z", { botId: "scout", parent: null, model: "m", cwd: "~" }), pinnedAt: "2026-12-01T00:00:00Z" } },
    ];

    root.render(
      <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-07T00:00:00Z") }}>
        <BotSidebar
          rows={rows}
          ui={{ ...DEFAULT_UI, mode: "bots", botId: "main" }}
          setUi={() => {}}
          connection="open"
          onNewBot={() => {}}
          onOpenPalette={() => {}}
          owner={null}
          onOpenRoom={() => {}}
        />
      </HostProvider>,
    );
    await flushFramesAndTransitions(host);

    const selectedTile = host.querySelector<HTMLElement>('[data-tile="main"]')!;
    const unselectedTile = host.querySelector<HTMLElement>('[data-tile="scout"]')!;
    const selectedFace = selectedTile.querySelector<HTMLElement>(".bh-tile-face")!;
    const selectedName = selectedTile.querySelector<HTMLElement>(".bh-tile-name")!;

    expect(selectedTile.dataset.selected).toBe("true");
    expect(selectedTile.getAttribute("aria-current")).toBe("true");
    expect(unselectedTile.dataset.selected).toBe("false");

    const tileStyle = getComputedStyle(selectedTile);
    const faceStyle = getComputedStyle(selectedFace);
    const nameStyle = getComputedStyle(selectedName);

    // Clean rounded tile fill, NO circular black ring shadow around the face.
    // --radius-row, the corner scale of DESIGN.md 2.3 (#7306).
    expect(tileStyle.borderRadius).toBe("12px");
    expect(tileStyle.backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
    expect(faceStyle.boxShadow).toBe("none");
    expect(Number(nameStyle.fontWeight)).toBeGreaterThanOrEqual(600);
  });
});
