// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { AsyncResult, Atom } from "effect/reactivity";
import { expect, it, vi } from "vite-plus/test";

vi.mock("react-native", async () => {
  const { createElement } = await import("react");
  const View = ({ children }: { children?: ReactNode }) => createElement("div", null, children);
  const Text = ({ children }: { children?: ReactNode }) => createElement("span", null, children);
  return {
    View,
    Text,
    Pressable: View,
    ScrollView: View,
    ActivityIndicator: () => null,
    Image: { resolveAssetSource: () => null },
    Platform: { OS: "ios", select: (options: { ios?: unknown }) => options.ios },
    Share: { share: vi.fn() },
    StyleSheet: { create: <T,>(styles: T) => styles, hairlineWidth: 1, absoluteFill: {} },
    TurboModuleRegistry: {
      get: () => null,
      getEnforcing: () => ({
        getNativeLocales: () => [],
        nativeStoreGet: () => null,
        nativeStoreSet: () => {},
      }),
    },
  };
});
// The native renderer shows the reply and the Copy item of its text selection menu.
vi.mock("react-native-enriched-markdown", async () => {
  const { createElement } = await import("react");
  return {
    EnrichedMarkdownText: (props: {
      markdown: string;
      selectionMenuConfig: { copy: { label: string } };
    }) =>
      createElement(
        "p",
        { "data-selection-copy": props.selectionMenuConfig.copy.label },
        props.markdown,
      ),
  };
});
vi.mock("./persistence/namespaced-secure-store", () => ({ secureStore: { getItem: async () => null, setItem: async () => {}, removeItem: async () => {} } }));
vi.mock("./state/session", () => ({ environmentSession: {} }));
vi.mock("./features/cloud/CloudAuthProvider", () => ({
  CloudAuthProvider: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("./features/settings/appearance/AppearancePreferencesProvider", () => ({
  AppearancePreferencesProvider: ({ children }: { children: ReactNode }) => children,
  useAppearancePreferences: () => ({
    themeAppearance: "light",
    mathRenderingEnabled: false,
    themeVariables: new Proxy({}, { get: () => "#336699" }),
  }),
}));
vi.mock("./native/useEnrichedLinkVariants", () => ({
  useEnrichedLinkVariants: () => ({ linkVariants: {}, linkPillContent: undefined }),
}));
// Saved preferences live in native storage; the language stays the default while they load.
vi.mock("./state/preferences", () => ({
  mobilePreferencesAtom: Atom.make(AsyncResult.initial()),
}));
vi.mock("./native/HighlightedCodeBlock", async () => ({
  HighlightedCodeBlock: () => null,
  OpenFenceCodeContext: (await import("react")).createContext(null),
}));
vi.mock("./native/MermaidCodeBlock", () => ({ MermaidCodeBlock: () => null }));
vi.mock("./components/ui/Menu", () => ({ Menu: () => null }));
vi.mock("./lib/copyTextWithHaptic", () => ({ copyTextWithHaptic: vi.fn() }));

import { useAtomValue } from "@effect/atom-react";
import { Profiler } from "react";

import { AppProviders } from "./AppProviders";
import { appAtomRegistry } from "./state/atom-registry";

// The frame clock: the app's React subscribers flush on requestAnimationFrame, which this test runs by hand.
const frames = new Map<number, FrameRequestCallback>();
let nextFrameId = 0;
vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
  nextFrameId += 1;
  frames.set(nextFrameId, callback);
  return nextFrameId;
});
vi.stubGlobal("cancelAnimationFrame", (id: number) => {
  frames.delete(id);
});
function runFrame() {
  const due = [...frames.values()];
  frames.clear();
  for (const callback of due) callback(0);
}

/** An atom whose value changes from inside, the way the runtime's thread and shell streams update their atoms. */
function pushedAtom(initial: string) {
  let push: ((value: string) => void) | undefined;
  const atom = Atom.make((get) => {
    push = (value) => get.setSelf(value);
    return initial;
  }).pipe(Atom.keepAlive);
  return {
    atom,
    push: (value: string) => {
      if (push === undefined) throw new Error("atom not built");
      push(value);
    },
  };
}

function Probe(props: { readonly atom: Atom.Atom<string>; readonly label: string }) {
  const value = useAtomValue(props.atom);
  return <span data-probe={props.label}>{value}</span>;
}

async function mount(element: ReactNode) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const commits = { count: 0 };
  await act(async () =>
    root.render(
      <AppProviders>
        <Profiler id="probes" onRender={() => (commits.count += 1)}>
          {element}
        </Profiler>
      </AppProviders>,
    ),
  );
  await act(async () => runFrame());
  commits.count = 0;
  const text = (label: string) => container.querySelector('[data-probe="' + label + '"]')?.textContent;
  const unmount = async () => {
    await act(async () => root.unmount());
    container.remove();
  };
  return { commits, text, unmount };
}

it("streams pushed by three tasks within one frame reach the screen in one commit", async () => {
  const threads = ["a", "b", "c"].map((label) => ({ label, ...pushedAtom(label + "0") }));
  const view = await mount(
    <>
      {threads.map((thread) => (
        <Probe key={thread.label} atom={thread.atom} label={thread.label} />
      ))}
    </>,
  );
  try {
    // Separate tasks, as separate socket bursts and the runtime's per-thread text flush timers arrive.
    for (const thread of threads) await act(async () => thread.push(thread.label + "1"));
    expect(view.commits.count).toBe(0);
    await act(async () => runFrame());
    expect(view.commits.count).toBe(1);
    expect(threads.map((thread) => view.text(thread.label))).toEqual(["a1", "b1", "c1"]);
  } finally {
    await view.unmount();
  }
});

it("a write through the registry renders at once and carries the pushes still waiting for the frame", async () => {
  const stream = pushedAtom("reply");
  const draft = Atom.make("").pipe(Atom.keepAlive);
  const view = await mount(
    <>
      <Probe atom={stream.atom} label="stream" />
      <Probe atom={draft} label="draft" />
    </>,
  );
  try {
    await act(async () => stream.push("reply, more"));
    await act(async () => appAtomRegistry.set(draft, "typed"));
    expect(view.commits.count).toBe(1);
    expect(view.text("stream")).toBe("reply, more");
    expect(view.text("draft")).toBe("typed");
    await act(async () => runFrame());
    expect(view.commits.count).toBe(1);
  } finally {
    await view.unmount();
  }
});

