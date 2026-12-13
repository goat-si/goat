// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { usePerceivedPerfPrewarmList } from "./usePerceivedPerfPrewarm.ts";
import { noteIdleReclaimCandidate } from "~/lib/idleMemoryReclaim";
import { runPerceivedPerfPrewarm } from "~/lib/perceivedPerfPrewarm";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function SingleHookHarness({
  onPrewarm,
  enabled = true,
}: {
  readonly onPrewarm: () => void;
  readonly enabled?: boolean;
}) {
  const prewarm = usePerceivedPerfPrewarmList(
    "right-panel-tab",
    (key) => {
      void runPerceivedPerfPrewarm("right-panel-tab", key, onPrewarm).catch(() => undefined);
    },
    { delayMs: 80 },
  );
  return (
    <button type="button" data-testid="tab" {...prewarm.containerProps} {...prewarm.propsFor("preview:tab-1", enabled)}>
      Browser
    </button>
  );
}

function ListHookHarness({ onPrewarm }: { readonly onPrewarm: (key: string) => void }) {
  const list = usePerceivedPerfPrewarmList("settings-section", onPrewarm, { delayMs: 90 });
  return (
    <div {...list.containerProps}>
      <button type="button" data-testid="general" {...list.propsFor("/settings/general", false)}>
        General
      </button>
      <button type="button" data-testid="providers" {...list.propsFor("/settings/providers", true)}>
        Providers
      </button>
    </div>
  );
}

function FoldedTurnHarness({ onExpand }: { readonly onExpand: (runId: string) => void }) {
  const prewarm = usePerceivedPerfPrewarmList("folded-turn", (key) => {
    void runPerceivedPerfPrewarm("folded-turn", key, () => onExpand(key)).catch(() => undefined);
  });
  return (
    <button type="button" data-testid="folded" {...prewarm.containerProps} {...prewarm.propsFor("run-42")}>
      Expand
    </button>
  );
}

function dispatchPointer(el: Element, type: string, pointerType = "mouse"): void {
  const event = new MouseEvent(type, { bubbles: true, cancelable: true });
  Object.defineProperty(event, "pointerType", { value: pointerType });
  el.dispatchEvent(event);
}

describe("usePerceivedPerfPrewarm", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.useFakeTimers();
    noteIdleReclaimCandidate("window-hidden");
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    noteIdleReclaimCandidate("window-hidden");
    vi.useRealTimers();
  });

  it("fires single-control prewarm after hover delay and cancels on pointer leave or unmount", async () => {
    const spy = vi.fn();
    await act(async () => {
      root.render(<SingleHookHarness onPrewarm={spy} />);
    });
    const button = container.querySelector('[data-testid="tab"]');
    expect(button).not.toBeNull();
    if (!button) return;

    await act(async () => {
      dispatchPointer(button, "pointerover", "mouse");
    });
    vi.advanceTimersByTime(40);
    await act(async () => {
      dispatchPointer(button, "pointerout", "mouse");
    });
    vi.advanceTimersByTime(120);
    expect(spy).not.toHaveBeenCalled();

    await act(async () => {
      dispatchPointer(button, "pointerover", "mouse");
    });
    await vi.advanceTimersByTimeAsync(80);
    await vi.dynamicImportSettled();
    expect(spy).toHaveBeenCalledTimes(1);

    // Unmount cancels a pending prewarm.
    const spy2 = vi.fn();
    await act(async () => {
      root.render(<SingleHookHarness onPrewarm={spy2} />);
    });
    const button2 = container.querySelector('[data-testid="tab"]');
    if (!button2) return;
    await act(async () => {
      dispatchPointer(button2, "pointerover", "mouse");
    });
    await act(async () => {
      root.unmount();
    });
    vi.advanceTimersByTime(200);
    expect(spy2).not.toHaveBeenCalled();
  });

  it("fires list prewarm only for enabled items and skips active/disabled ones", async () => {
    const spy = vi.fn();
    await act(async () => {
      root.render(<ListHookHarness onPrewarm={spy} />);
    });
    const general = container.querySelector('[data-testid="general"]');
    const providers = container.querySelector('[data-testid="providers"]');
    expect(general).not.toBeNull();
    expect(providers).not.toBeNull();
    if (!general || !providers) return;

    await act(async () => {
      dispatchPointer(general, "pointerover", "mouse");
    });
    vi.advanceTimersByTime(150);
    expect(spy).not.toHaveBeenCalled();

    await act(async () => {
      dispatchPointer(providers, "pointerover", "mouse");
    });
    vi.advanceTimersByTime(90);
    expect(spy).toHaveBeenCalledWith("/settings/providers");
  });

  it("exposes folded-turn prewarm hook matching Hook 1 semantics", async () => {
    const expand = vi.fn();
    await act(async () => {
      root.render(<FoldedTurnHarness onExpand={expand} />);
    });
    const folded = container.querySelector('[data-testid="folded"]');
    expect(folded).not.toBeNull();
    if (!folded) return;

    await act(async () => {
      dispatchPointer(folded, "pointerover", "mouse");
    });
    await vi.advanceTimersByTimeAsync(120);
    await vi.dynamicImportSettled();
    expect(expand).toHaveBeenCalledWith("run-42");
  });
});
