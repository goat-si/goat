// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS, type TimestampFormat } from "@goat2/contracts";
import { __setClientSettingsForTests, updateClientSettings } from "../hooks/useSettings.ts";

const capturedTimestampFormats: Array<TimestampFormat | undefined> = [];

vi.mock("../components/chat/MessagesTimeline.tsx", () => ({
  MessagesTimeline: (props: { readonly timestampFormat?: TimestampFormat }) => {
    capturedTimestampFormats.push(props.timestampFormat);
    return createElement("div", { "data-testid": "mock-timeline", "data-timestamp-format": props.timestampFormat });
  },
}));

import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
let disposeClientSettings: Disposable | null = null;

beforeEach(() => {
  capturedTimestampFormats.length = 0;
  localStorage.clear();
  disposeClientSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  disposeClientSettings?.[Symbol.dispose]();
  disposeClientSettings = null;
  localStorage.clear();
  document.body.innerHTML = "";
});

describe("V1ThreadTimeline live timestampFormat", () => {
  it("reads timestampFormat from useClientSettings and updates reactively when settings change", async () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(V1ThreadTimeline, {
          threadId: "t-ts-format",
          lines: [],
          streaming: {},
          running: false as unknown as NonNullable<import("react").ComponentProps<typeof V1ThreadTimeline>["running"]>,
          onOpenThread: () => {},
        }),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const el = () => container.querySelector<HTMLElement>('[data-testid="mock-timeline"]');
    expect(el()?.dataset.timestampFormat).toBe("locale");

    await act(async () => {
      await updateClientSettings({ timestampFormat: "24-hour" });
    });
    expect(el()?.dataset.timestampFormat).toBe("24-hour");

    await act(async () => {
      await updateClientSettings({ timestampFormat: "12-hour" });
    });
    expect(el()?.dataset.timestampFormat).toBe("12-hour");
    expect(capturedTimestampFormats.slice(-3)).toEqual(["locale", "24-hour", "12-hour"]);
  });
});
