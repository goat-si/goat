// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const SELECTED = 5_000;
const rows = vi.hoisted(() =>
  Array.from({ length: 5_000 }, (_, index) => ({
    kind: "line" as const,
    id: `line-${index}`,
    change: "context" as const,
    oldLineNumber: null,
    newLineNumber: null,
    content: `const value${index} = ${index};`,
    additionTokenIndex: null,
    deletionTokenIndex: null,
    comparison: null,
  })),
);

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Pressable: ({ children }: { children?: ReactNode }) => <button>{children}</button>,
  useWindowDimensions: () => ({ width: 400, fontScale: 1 }),
}));
vi.mock("@legendapp/list/react-native", () => ({
  // Mounts the first window the way React Native's VirtualizedList does on its first pass.
  LegendList: (props: {
    data: ReadonlyArray<{ id: string }>;
    initialNumToRender?: number;
    renderItem: (info: { item: { id: string }; index: number }) => ReactNode;
    keyExtractor: (item: { id: string }) => string;
  }) => (
    <div>
      {props.data.slice(0, 10).map((item, index) => (
        <div key={props.keyExtractor(item)}>{props.renderItem({ item, index })}</div>
      ))}
    </div>
  ),
}));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ goBack: vi.fn() }) }));
vi.mock("expo-paste-input", () => ({
  TextInputWrapper: (p: { children: ReactNode }) => <div>{p.children}</div>,
}));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardAvoidingView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  KeyboardStickyView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, bottom: 0 }),
}));
vi.mock("../../components/FilePreviewModal", () => ({ FilePreviewModal: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  AppTextInput: () => <input />,
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ComposerAttachmentStrip", () => ({
  ComposerAttachmentStrip: () => null,
}));
vi.mock("../../components/ui/ControlPill", () => ({ ControlPill: () => null }));
vi.mock("../../lib/composerImages", () => ({
  pickComposerDraftImages: vi.fn(),
  convertPastedImagesToAttachments: vi.fn(),
}));
vi.mock("../../state/use-composer-drafts", () => ({
  releaseUnusedComposerAttachmentFiles: vi.fn(),
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  setPendingConnectionError: vi.fn(),
}));
vi.mock("../../state/thread-draft-review", () => ({ appendReviewCommentToDraft: vi.fn() }));
vi.mock("./reviewCommentSelection", () => ({
  clearReviewCommentTarget: vi.fn(),
  formatReviewCommentContext: vi.fn(),
  getReviewUnifiedLineNumber: () => null,
  getSelectedReviewCommentLines: () => rows,
  useReviewCommentTarget: () => ({
    filePath: "file.ts",
    lines: rows,
    startIndex: 0,
    endIndex: rows.length - 1,
  }),
}));
vi.mock("../settings/appearance/useAppearanceCodeSurface", () => ({
  useAppearanceCodeSurface: () => ({ codeSurface: { rowHeight: 20, fontSize: 12 } }),
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeAppearance: "dark" }),
}));
vi.mock("./reviewDiffRendering", () => ({
  changeTone: vi.fn(),
  DiffTokenText: (props: { fallback: string }) =>
    createElement("code", { "data-row": "" }, props.fallback),
  ReviewChangeBar: () => null,
}));
vi.mock("./highlightReviewSelectedLines", () => ({ highlightReviewSelectedLines: () => ({}) }));

import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { ReviewCommentComposerSheet } from "./ReviewCommentComposerSheet";

// A selection can span a whole file: the sheet's preview mounts the rows it shows, not all of them.
it("mounts a bounded window of a multi-thousand-line selection", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  try {
    await act(async () =>
      root.render(
        <ReviewCommentComposerSheet
          route={{
            params: { environmentId: EnvironmentId.make("env"), threadId: ThreadId.make("thread") },
          }}
        />,
      ),
    );
    expect(container.textContent).toContain(`${SELECTED} lines selected`);
    const mounted = container.querySelectorAll("[data-row]");
    expect(mounted.length).toBeGreaterThan(0);
    expect(mounted.length).toBeLessThan(50);
    expect(mounted[0]?.textContent).toBe("const value0 = 0;");
  } finally {
    await act(async () => root.unmount());
    container.remove();
    vi.unstubAllGlobals();
  }
});
