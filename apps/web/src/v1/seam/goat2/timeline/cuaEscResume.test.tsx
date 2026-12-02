// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
  }) => {
    const { createElement: h, Fragment } = require("react");
    return h(
      "div",
      { "data-mock-legend-list": "" },
      props.data.map((item, index) =>
        h(
          Fragment,
          { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) },
          props.renderItem({ item, index }),
        ),
      ),
      typeof props.ListFooterComponent === "function"
        ? h(props.ListFooterComponent)
        : props.ListFooterComponent ?? null,
    );
  },
}));

import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost, line as makeLine } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  window.matchMedia = () =>
    ({
      matches: false,
      media: "",
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }) as MediaQueryList;
}

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

async function flush(ms = 25): Promise<void> {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

describe("V1ThreadTimeline Esc emergency-stop history Resume wiring", () => {
  it("wires Resume on the latest Esc stop history line while emergency-stopped and sends resume_computer_use", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open", runStepMs: 60_000 });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    await flush();

    // Put host into emergency-stopped state.
    await client.stopComputerUse("Stopped computer use (Esc)");
    await flush();
    expect(client.getSnapshot().computerUseState?.emergencyStopped).toBe(true);

    const resumeSpy = vi.spyOn(client, "resumeComputerUse");
    const lines = [
      makeLine(1, "2026-12-01T14:00:00.000Z", {
        type: "request.resolved",
        requestId: "cua_esc_stop_older",
        outcome: "withdrawn",
        text: "Stopped computer use (Esc)",
      }),
      makeLine(2, "2026-12-01T14:05:00.000Z", {
        type: "request.resolved",
        requestId: "cua_esc_stop_latest",
        outcome: "withdrawn",
        text: "Stopped computer use (Esc)",
      }),
    ];

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    await act(async () => {
      root.render(
        createElement(
          HostProvider,
          { value: { client, now: () => new Date(), desktop: true, build: null } },
          createElement(V1ThreadTimeline, {
            threadId: "t-main",
            lines,
            streaming: {},
            onOpenThread: () => {},
            locale: "en",
          }),
        ),
      );
    });
    await flush();

    const historyLines = container.querySelectorAll('[data-cua-esc-history-line=""]');
    expect(historyLines).toHaveLength(2);
    // Only the latest Esc stop history line shows an active Resume button.
    expect(historyLines[0]?.querySelector('[data-cua-esc-history-resume=""]')).toBeNull();
    const resumeBtn = historyLines[1]?.querySelector<HTMLButtonElement>(
      'button[data-cua-esc-history-resume=""]',
    );
    expect(resumeBtn).not.toBeNull();

    await act(async () => {
      resumeBtn?.click();
      await Promise.resolve();
    });
    await flush();

    expect(resumeSpy).toHaveBeenCalledTimes(1);
    expect(client.getSnapshot().computerUseState?.emergencyStopped).toBe(false);
    // Once resumed on the host, the Resume button cleanly disappears.
    expect(container.querySelector('button[data-cua-esc-history-resume=""]')).toBeNull();
  });
});
