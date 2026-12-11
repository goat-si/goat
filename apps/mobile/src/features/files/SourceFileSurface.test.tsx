// @vitest-environment jsdom
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

type Props = Record<string, unknown> & { readonly children?: ReactNode };
type ListProps = {
  readonly data: ReadonlyArray<string>;
  readonly extraData?: unknown;
  readonly keyExtractor: (item: string, index: number) => string;
  readonly renderItem: (info: { item: string; index: number; extraData?: unknown }) => ReactNode;
} & Record<string, unknown>;

const harness = vi.hoisted(() => ({
  platform: { OS: "ios" as "ios" | "android" },
  webViewLoads: 0,
  gutterRenders: [] as number[],
  legendListProps: null as Record<string, unknown> | null,
  scrolledToIndex: [] as number[],
  surface: null as unknown,
}));

vi.mock("react-native", () => {
  const List = (props: ListProps) => (
    <div>
      {props.data.map((item, index) => (
        <div key={props.keyExtractor(item, index)}>
          {props.renderItem({ item, index, extraData: props.extraData })}
        </div>
      ))}
    </div>
  );
  return {
    FlatList: List,
    Platform: harness.platform,
    Pressable: (props: Props) => <div>{props.children}</div>,
    RefreshControl: () => null,
    ScrollView: (props: Props) => <div>{props.children}</div>,
    Text: (props: Props) => {
      if (typeof props.children === "number") harness.gutterRenders.push(props.children);
      return <span>{props.children}</span>;
    },
    useWindowDimensions: () => ({ width: 390, height: 844, fontScale: 1 }),
    View: (props: Props) => <div>{props.children}</div>,
  };
});
vi.mock("@legendapp/list/react-native", async () => {
  const { useImperativeHandle } = await import("react");
  const LegendList = (props: ListProps & { readonly ref?: unknown }) => {
    harness.legendListProps = props;
    useImperativeHandle(props.ref as never, () => ({
      getState: () => ({ data: props.data, positionAtIndex: () => 0, sizeAtIndex: () => 20 }),
      scrollToIndex: (params: { index: number }) => {
        harness.scrolledToIndex.push(params.index);
        return Promise.resolve();
      },
    }));
    return (
      <div>
        {props.data.map((item, index) => (
          <div key={props.keyExtractor(item, index)}>
            {props.renderItem({ item, index, extraData: props.extraData })}
          </div>
        ))}
      </div>
    );
  };
  return { LegendList };
});
vi.mock("react-native-webview", () => {
  harness.webViewLoads += 1;
  return { WebView: () => <div data-testid="source-web-selection" /> };
});
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
vi.mock("@goat2/client-runtime/state/runtime", () => ({
  settlePromise: async (run: () => Promise<unknown>) => run(),
}));
vi.mock("@effect/atom-react", async () => {
  const { AsyncResult } = await import("effect/reactivity");
  const initial = AsyncResult.initial();
  return { useAtomValue: () => initial };
});
vi.mock("@goat/mobile-source-text", () => ({
  SourceText: (props: Props) => <span>{props.children}</span>,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: Props) => <span>{props.children}</span>,
}));
vi.mock("../../components/ui/LoadingStrip", () => ({ LoadingStrip: () => null }));
vi.mock("../../native/NativeScrollViewMarker", () => ({
  NativeScrollView: (props: Props) => <div>{props.children}</div>,
}));
vi.mock("../../native/native-layout-metrics", () => ({ useNativeColumnLayoutMetrics: () => null }));
vi.mock("../diffs/nativeReviewDiffSurface", () => ({ resolveNativeReviewDiffView: () => null }));
vi.mock("../review/nativeReviewDiffAdapter", () => ({ createNativeReviewDiffTheme: () => ({}) }));
vi.mock("../review/reviewDiffRendering", () => ({
  REVIEW_MONO_FONT_FAMILY: "monospace",
  renderVisibleWhitespace: (value: string) => value,
}));
function codeSurfaceWithRowHeight(rowHeight: number) {
  return {
    codeSurface: { fontSize: 13, gutterWidth: 44, lineNumberFontSize: 11, rowHeight },
    codeWordBreak: false,
    nativeSourceStyle: { rowHeight },
  };
}
vi.mock("../settings/appearance/useAppearanceCodeSurface", () => ({
  useAppearanceCodeSurface: () => harness.surface,
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => {
  const preferences = { themeAppearance: "light", themeId: "default" };
  return { useAppearancePreferences: () => preferences };
});
vi.mock("../../lib/useUniwindTheme", () => {
  const theme = { "--color-foreground": "#111111", "--color-focus": "#3366ff" };
  return { useUniwindTheme: () => theme };
});
vi.mock("./nativeSourceFileAdapter", () => ({
  buildNativeSourceTokens: () => [],
  NATIVE_SOURCE_CONTENT_WIDTH: 32_000,
  nativeSourceRowId: (index: number) => String(index),
}));
vi.mock("./source-file-document", () => {
  const documents = new Map<string, { contents: string; lines: string[]; rowsJson: string }>();
  return {
    boundedSelectableSourceTokens: () => null,
    prepareSourceFileDocument: (contents: string) => {
      const cached = documents.get(contents);
      if (cached) return cached;
      const document = { contents, lines: contents.split("\n"), rowsJson: "[]" };
      documents.set(contents, document);
      return document;
    },
    selectableSourceHtml: () => "<html></html>",
  };
});
vi.mock("./sourceHighlightingState", () => ({ sourceHighlightAtom: () => ({}) }));

const LINE_COUNT = 40;
const CONTENTS = Array.from({ length: LINE_COUNT }, (_, index) => `const line${index + 1} = ${index};`).join("\n");

const container = document.createElement("div");
let root: ReturnType<typeof createRoot> | null = null;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  harness.platform.OS = "ios";
  harness.gutterRenders.length = 0;
  harness.legendListProps = null;
  harness.scrolledToIndex.length = 0;
  harness.surface = codeSurfaceWithRowHeight(20);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.useRealTimers();
});

async function renderSurface(props: { initialLine?: number; selectable?: boolean }) {
  const { SourceFileSurface } = await import("./SourceFileSurface");
  act(() =>
    root?.render(
      <SourceFileSurface contents={CONTENTS} path="src/example.ts" embedded {...props} />,
    ),
  );
}

it("renders the iOS line list without loading react-native-webview", async () => {
  await renderSurface({ initialLine: 3 });
  await renderSurface({ initialLine: 3, selectable: true });

  expect(container.textContent).toContain("const line3 = 2;");
  expect(harness.webViewLoads).toBe(0);
});

it("keeps the Android selection WebView behind a literal require Metro can still resolve", () => {
  const source = NodeFS.readFileSync(NodePath.join(__dirname, "SourceFileSurface.tsx"), "utf8");

  expect(source).not.toMatch(/^import\s+(?!type\b)[^;]*from\s+"react-native-webview";/mu);
  expect(source).toMatch(/require\("react-native-webview"\)/u);
});

it("lists lines in a recycled LegendList with fixed row sizes", async () => {
  await renderSurface({ initialLine: 3 });

  const list = harness.legendListProps;
  expect(list).not.toBeNull();
  expect(list?.recycleItems).toBe(true);
  expect(list?.estimatedItemSize).toBe(20);
  expect((list?.getFixedItemSize as (() => number) | undefined)?.()).toBe(20);
  expect(list?.renderScrollComponent).toBeUndefined();
});

it("re-renders only the rows whose highlight changes when the target line moves", async () => {
  await renderSurface({ initialLine: 3 });
  expect(new Set(harness.gutterRenders).size).toBe(LINE_COUNT);

  harness.gutterRenders.length = 0;
  await renderSurface({ initialLine: 30 });

  expect([...harness.gutterRenders].sort((a, b) => a - b)).toEqual([3, 30]);
});

it("jumps back to the target line after a code font size change remounts the list", async () => {
  vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame", "setTimeout", "clearTimeout"] });
  await renderSurface({ initialLine: 30 });
  act(() => vi.runAllTimers());
  expect(harness.scrolledToIndex).toEqual([29]);

  harness.scrolledToIndex.length = 0;
  harness.surface = codeSurfaceWithRowHeight(26);
  await renderSurface({ initialLine: 30 });
  act(() => vi.runAllTimers());

  expect(harness.scrolledToIndex).toEqual([29]);
});
