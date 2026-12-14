import {
  applyTerminalAttachStreamEvent,
  EMPTY_TERMINAL_BUFFER_STATE,
  terminalOutputReplay,
} from "@goat2/client-runtime/state/terminal";
import { act, createRef, useImperativeHandle, useLayoutEffect, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import type { NativeSyntheticEvent } from "react-native";
import { expect, it, vi } from "vite-plus/test";

import type { NativeTerminalSurfaceProps } from "./nativeTerminalModule";

const mocks = vi.hoisted(() => ({
  revision: null as number | null,
  initialBuffers: [] as string[],
  capturedProps: [] as Array<Pick<NativeTerminalSurfaceProps, "sharedGrid" | "themeConfig" | "style" | "onCapture">>,
  mounts: vi.fn(),
  unmounts: vi.fn(),
  write: vi.fn(async (_data: string, _reset: boolean) => {}),
  flushComposition: vi.fn(async () => "한"),
}));

function RawView({
  ref: nativeRef,
  initialBuffer,
  onResize,
  sharedGrid,
  themeConfig,
  style,
  onCapture,
}: NativeTerminalSurfaceProps) {
  useImperativeHandle(nativeRef, () => ({
    nativeTag: 42,
    writeOutput: mocks.write,
    flushComposition() {
      // Receiver-sensitive check: calling detached without `this` returns empty string!
      return (this as { readonly nativeTag?: number } | undefined)?.nativeTag === 42
        ? mocks.flushComposition()
        : Promise.resolve("");
    },
  }));
  mocks.capturedProps.push({ sharedGrid, themeConfig, style, onCapture });
  useLayoutEffect(() => {
    mocks.mounts();
    return () => {
      mocks.unmounts();
    };
  }, []);
  useLayoutEffect(() => {
    mocks.initialBuffers.push(initialBuffer);
  }, [initialBuffer]);
  useLayoutEffect(() => {
    onResize?.({ nativeEvent: { cols: 80, rows: 24 } } as NativeSyntheticEvent<{
      cols: number;
      rows: number;
    }>);
  }, [onResize]);
  return null;
}

vi.mock("expo", () => ({
  requireNativeView: () => RawView,
  requireOptionalNativeModule: () =>
    mocks.revision === null ? {} : { outputRevision: mocks.revision },
}));
vi.mock("react-native", () => ({ View: ({ children }: { children: ReactNode }) => children }));
vi.mock("../../components/ui/AppText", () => ({ AppText: () => null }));
vi.mock("../../lib/typography", () => ({ MOBILE_TYPOGRAPHY: { label: { fontSize: 10 } } }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeAppearance: "dark", themeId: "default" }),
}));
vi.mock("./terminalTheme", () => ({
  buildGhosttyThemeConfig: () => "theme",
  getMobileTerminalTheme: () => ({}),
}));

import { TerminalSurface, type TerminalSurfaceHandle } from "./NativeTerminalSurface";

const STABLE_THEME = {
  background: "#171B22",
  foreground: "#F1F2F4",
  mutedForeground: "#9EA3B0",
  border: "#272D38",
  cursor: "#F1F2F4",
  palette: [],
};
const NOOP = () => {};

function setup(revision: number | null) {
  mocks.revision = revision;
  mocks.initialBuffers = [];
  mocks.capturedProps = [];
  mocks.write.mockReset();
  mocks.write.mockResolvedValue(undefined);
  mocks.flushComposition.mockReset();
  mocks.flushComposition.mockResolvedValue("한");
  mocks.mounts.mockClear();
  mocks.unmounts.mockClear();
  const document = { nodeType: 9, addEventListener() {}, removeEventListener() {} };
  const container = {
    nodeType: 1,
    tagName: "DIV",
    namespaceURI: "http://www.w3.org/1999/xhtml",
    ownerDocument: document,
    addEventListener() {},
    removeEventListener() {},
  };
  vi.stubGlobal("document", document);
  vi.stubGlobal("window", { document, HTMLIFrameElement: EventTarget });
  vi.stubGlobal("expo", { getViewConfig: () => ({}) });
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const root = createRoot(container as unknown as HTMLElement);
  const surfaceRef = createRef<TerminalSurfaceHandle>();
  return {
    surfaceRef,
    async render(
      state: typeof EMPTY_TERMINAL_BUFFER_STATE,
      terminalKey = "environment:thread:term-1",
    ) {
      await act(async () => {
        root.render(
          <TerminalSurface
            ref={surfaceRef}
            terminalKey={terminalKey}
            output={state.version === 0 ? null : state.output}
            buffer={
              state.version === 0
                ? null
                : (revision ?? 0) >= 1
                  ? ""
                  : terminalOutputReplay(state.output)
            }
            isRunning
            theme={STABLE_THEME as never}
            onCapture={NOOP}
            onInput={NOOP}
            onResize={NOOP}
          />,
        );
      });
    },
    async [Symbol.asyncDispose]() {
      await act(async () => root.unmount());
      vi.unstubAllGlobals();
    },
  };
}

it.each([null, 1])(
  "preserves the native view across rollover and uses legacy history on older binaries (revision %s)",
  async (revision) => {
    await using harness = setup(revision);
    let state = applyTerminalAttachStreamEvent(
      EMPTY_TERMINAL_BUFFER_STATE,
      {
        type: "output",
        threadId: "thread",
        terminalId: "term-1",
        data: "retained",
      },
      8,
    );
    await harness.render(state);
    state = applyTerminalAttachStreamEvent(
      state,
      {
        type: "output",
        threadId: "thread",
        terminalId: "term-1",
        data: "-new",
      },
      8,
    );
    await harness.render(state);
    await harness.render(EMPTY_TERMINAL_BUFFER_STATE);
    expect(mocks.mounts).toHaveBeenCalledTimes(1);
    expect(mocks.unmounts).not.toHaveBeenCalled();
    if (revision === 1) {
      expect(mocks.initialBuffers).toEqual([""]);
      expect(mocks.write.mock.calls).toEqual([
        ["retained", true],
        ["-new", false],
      ]);
      await harness.render(state, "another-environment:thread:term-1");
      expect(mocks.write).toHaveBeenLastCalledWith("ined-new", true);
    } else {
      expect(mocks.write).not.toHaveBeenCalled();
      expect(mocks.initialBuffers).toEqual(["retained", "ined-new"]);
      // An older binary recreates its emulator unless the next buffer extends the last one.
      // The buffer is full here, so the erase must not push the earlier output out.
      let cleared = applyTerminalAttachStreamEvent(
        state,
        { type: "output", threadId: "thread", terminalId: "term-1", data: "\u001b[?1049h" },
        16,
      );
      await harness.render(cleared);
      cleared = applyTerminalAttachStreamEvent(
        cleared,
        { type: "cleared", threadId: "thread", terminalId: "term-1" },
        16,
      );
      await harness.render(cleared);
      expect(mocks.initialBuffers.slice(2)).toEqual([
        "ined-new\u001b[?1049h",
        "ined-new\u001b[?1049h\u001b[H\u001b[2J\u001b[3J",
      ]);
    }
  },
);

it("keeps native surface props referentially stable during streaming output and forwards flushComposition", async () => {
  await using harness = setup(1);
  let state = applyTerminalAttachStreamEvent(EMPTY_TERMINAL_BUFFER_STATE, {
    type: "output",
    threadId: "thread",
    terminalId: "term-1",
    data: "chunk-1",
  });
  await harness.render(state);
  const first = mocks.capturedProps.at(-1)!;
  state = applyTerminalAttachStreamEvent(state, {
    type: "output",
    threadId: "thread",
    terminalId: "term-1",
    data: "chunk-2",
  });
  await harness.render(state);
  const second = mocks.capturedProps.at(-1)!;
  expect(second.sharedGrid).toBe(first.sharedGrid);
  expect(second.style).toBe(first.style);
  expect(second.themeConfig).toBe(first.themeConfig);
  expect(second.onCapture).toBe(first.onCapture);

  const flushed = await harness.surfaceRef.current?.flushComposition();
  expect(flushed).toBe("한");
  expect(mocks.flushComposition).toHaveBeenCalledTimes(1);
});
