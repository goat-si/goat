// @vitest-environment jsdom
import { act, createElement, useImperativeHandle, useSyncExternalStore, type ReactNode, type Ref } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => {
  let active = true;
  const listeners = new Set<() => void>();
  return {
    postMessage: vi.fn(),
    onMessage: null as null | ((event: { nativeEvent: { data: string } }) => void),
    get active() {
      return active;
    },
    setActive(next: boolean) {
      active = next;
      for (const listener of listeners) listener();
    },
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
});

vi.mock("./note-editor-page-uri", () => ({
  loadEditorUri: () => Promise.resolve("file:///editor/note-editor.html"),
}));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: (props: { readonly children?: ReactNode }) => createElement("div", null, props.children),
  useWindowDimensions: () => ({ width: 390, height: 844, fontScale: 1 }),
}));
vi.mock("react-native-webview", () => ({
  WebView: (props: {
    readonly ref?: Ref<{ postMessage: (data: string) => void }>;
    readonly onMessage: (event: { nativeEvent: { data: string } }) => void;
  }) => {
    useImperativeHandle(props.ref, () => ({ postMessage: mocks.postMessage }), []);
    mocks.onMessage = props.onMessage;
    return null;
  },
}));
vi.mock("../../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ appearance: {}, themeVariables: {}, themeAppearance: "light" }),
}));
vi.mock("../../../lib/appearancePreferences", () => ({
  resolveNativeMarkdownTypography: () => ({ fontSize: 16, lineHeight: 24, headingFontSizes: [] }),
}));
vi.mock("../useNoteFiles", () => ({ useNoteImageResolver: () => vi.fn() }));
vi.mock("../../../lib/screenActivity", () => ({
  useScreenActive: () => useSyncExternalStore(mocks.subscribe, () => mocks.active),
}));

import { NoteLiveEditor } from "./NoteLiveEditor";

const requestDocs = () =>
  mocks.postMessage.mock.calls.filter(([data]) => JSON.parse(String(data)).type === "requestDoc")
    .length;

function page(message: object) {
  act(() => mocks.onMessage?.({ nativeEvent: { data: JSON.stringify(message) } }));
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean; __DEV__?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  (globalThis as { __DEV__?: boolean }).__DEV__ = false;
  vi.useFakeTimers();
  mocks.postMessage.mockClear();
  mocks.onMessage = null;
  mocks.setActive(true);
});
afterEach(() => {
  vi.useRealTimers();
});

it("pauses the resync retry while the note is covered or backgrounded and asks once on return", async () => {
  const onUnavailable = vi.fn();
  const root = createRoot(document.createElement("div"));
  await act(async () => {
    root.render(
      createElement(NoteLiveEditor, {
        value: "hello",
        lineBreak: "\n",
        config: { theme: { background: "#fff" } },
        environmentId: "env-1",
        notePath: "notes/a.md",
        onChange: vi.fn(),
        onFocusChange: vi.fn(),
        onSourceChange: vi.fn(),
        onLink: vi.fn(),
        onUnavailable,
        onPendingChange: vi.fn(),
        onRecoveryLost: vi.fn(),
      } as never),
    );
  });
  expect(mocks.onMessage).not.toBeNull();
  page({ type: "ready", bootMs: 5 });
  // Leaving the editor asks the page for its whole text; until it answers, the editor retries.
  page({ type: "focus", focused: false });
  expect(requestDocs()).toBe(1);
  expect(vi.getTimerCount()).toBe(1);
  act(() => vi.advanceTimersByTime(1_000));
  expect(requestDocs()).toBe(2);

  act(() => mocks.setActive(false));
  expect(vi.getTimerCount(), "timers while covered or backgrounded").toBe(0);
  act(() => vi.advanceTimersByTime(30_000));
  expect(requestDocs()).toBe(2);

  act(() => mocks.setActive(true));
  expect(requestDocs()).toBe(3);
  expect(vi.getTimerCount()).toBe(1);
  act(() => vi.advanceTimersByTime(1_000));
  expect(requestDocs()).toBe(4);
  expect(onUnavailable).not.toHaveBeenCalled();
  act(() => root.unmount());
});

it("does not give up on a page that could not boot while the app was in the background", async () => {
  const onUnavailable = vi.fn();
  const root = createRoot(document.createElement("div"));
  await act(async () => {
    root.render(
      createElement(NoteLiveEditor, {
        value: "hello",
        lineBreak: "\n",
        config: { theme: { background: "#fff" } },
        environmentId: "env-1",
        notePath: "notes/a.md",
        onChange: vi.fn(),
        onFocusChange: vi.fn(),
        onSourceChange: vi.fn(),
        onLink: vi.fn(),
        onUnavailable,
        onPendingChange: vi.fn(),
        onRecoveryLost: vi.fn(),
      } as never),
    );
  });
  act(() => mocks.setActive(false));
  act(() => vi.advanceTimersByTime(60_000));
  expect(onUnavailable).not.toHaveBeenCalled();
  act(() => mocks.setActive(true));
  page({ type: "ready", bootMs: 5 });
  act(() => vi.advanceTimersByTime(60_000));
  expect(onUnavailable).not.toHaveBeenCalled();
  act(() => root.unmount());
});
