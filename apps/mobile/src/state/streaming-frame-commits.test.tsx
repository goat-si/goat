// @vitest-environment jsdom
import { RegistryContext, useAtomValue } from "@effect/atom-react";
import { Atom } from "effect/reactivity";
import { Profiler, act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

// The runtime's thread atoms change from inside (SubscriptionRef streams); these stand-ins do the same.
const pushers = vi.hoisted(() => new Map<string, (value: unknown) => void>());
vi.mock("./threads", async () => {
  const { Atom: RuntimeAtom } = await import("effect/reactivity");
  const families = new Map<string, Atom.Atom<unknown>>();
  const pushed = (key: string, initial: unknown) => {
    const existing = families.get(key);
    if (existing !== undefined) return existing;
    const atom = RuntimeAtom.make((get) => {
      pushers.set(key, (value) => get.setSelf(value));
      return initial;
    }).pipe(RuntimeAtom.keepAlive);
    families.set(key, atom);
    return atom;
  };
  return {
    environmentThreadDetails: {
      assistantMessageTextAtom: (_ref: unknown, _source: unknown, itemId: string) => pushed("text:" + itemId, ""),
      reasoningTextAtom: (_ref: unknown, _source: unknown, itemId: string) => pushed("reasoning:" + itemId, ""),
    },
    environmentThreadShells: {
      quietThreadShellsAtom: pushed("shells", []),
      quietThreadShellAtom: (ref: { readonly threadId: string }) => pushed("shell:" + ref.threadId, null),
      threadShellsAtom: pushed("loud-shells", []),
    },
    steadyNavigationThreadShellsAtom: pushed("navigation-shells", []),
  };
});

vi.mock("./threadLinkLookup", () => ({ useThreadLinkLookup: () => ({ checked: new Set(), titles: {}, projectIds: {} }) }));
vi.mock("./projects", async () => {
  const { Atom: ProjectAtom } = await import("effect/reactivity");
  return { environmentProjects: { projectAtom: () => ProjectAtom.make(null) } };
});
vi.mock("../lib/projectIcon", () => ({ resolveProjectChipIcon: () => null }));
vi.mock("./server", async () => {
  const { Atom: ServerAtom } = await import("effect/reactivity");
  return {
    environmentServerConfigsAtom: ServerAtom.make(new Map()),
    serverEnvironment: { configValueAtom: () => ServerAtom.make(null) },
  };
});
vi.mock("./assets", () => ({ projectFaviconUrlAtom: () => null }));
vi.mock("./appChipIcons", () => ({ useAppChipIcons: () => new Map() }));
vi.mock("../native/ProjectChipIconImages", () => ({
  projectGlyphImageAtom: () => null,
  projectGlyphKey: () => "",
}));

import { appAtomRegistry } from "./atom-registry";
import { useAssistantMessageText, useQuietThreadShells, useReasoningText } from "./entities";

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

function push(key: string, value: unknown) {
  const pusher = pushers.get(key);
  if (pusher === undefined) throw new Error("atom not built: " + key);
  pusher(value);
}

const REF = { environmentId: "env-1", threadId: "thread-1" } as never;
const row = (id: string) => ({ sourceThreadId: "thread-1", item: { id } }) as never;

function TextRow(props: { readonly id: string }) {
  return <span data-probe={props.id}>{useAssistantMessageText(REF, row(props.id))}</span>;
}
function ReasoningRow(props: { readonly id: string }) {
  return <span data-probe={"reasoning-" + props.id}>{useReasoningText(REF, row(props.id))}</span>;
}
function ShellCount() {
  return <span data-probe="shells">{useQuietThreadShells().length}</span>;
}
function Draft(props: { readonly atom: Atom.Atom<string> }) {
  return <span data-probe="draft">{useAtomValue(props.atom)}</span>;
}

async function mount(element: ReactNode) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const commits = { count: 0 };
  await act(async () =>
    root.render(
      <RegistryContext.Provider value={appAtomRegistry}>
        <Profiler id="leaves" onRender={() => (commits.count += 1)}>
          {element}
        </Profiler>
      </RegistryContext.Provider>,
    ),
  );
  await act(async () => runFrame());
  commits.count = 0;
  const text = (probe: string) => container.querySelector('[data-probe="' + probe + '"]')?.textContent;
  const unmount = async () => {
    await act(async () => root.unmount());
    container.remove();
  };
  return { commits, text, unmount };
}

describe("streamed render leaves on the app registry", () => {
  it("three assistant rows streamed by separate tasks reach the screen in one commit per frame", async () => {
    const view = await mount(
      <>
        <TextRow id="a" />
        <TextRow id="b" />
        <TextRow id="c" />
      </>,
    );
    try {
      // Separate tasks, as separate socket bursts and per-thread text flush timers arrive.
      for (const id of ["a", "b", "c"]) await act(async () => push("text:" + id, id + " streamed"));
      expect(view.commits.count).toBe(0);
      await act(async () => runFrame());
      expect(view.commits.count).toBe(1);
      expect(["a", "b", "c"].map((id) => view.text(id))).toEqual(["a streamed", "b streamed", "c streamed"]);
    } finally {
      await view.unmount();
    }
  });

  it("a reasoning delta and a Home shell update from separate tasks share one commit", async () => {
    const view = await mount(
      <>
        <ReasoningRow id="r" />
        <ShellCount />
      </>,
    );
    try {
      await act(async () => push("reasoning:r", "thinking"));
      await act(async () => push("shells", [{}, {}]));
      expect(view.commits.count).toBe(0);
      await act(async () => runFrame());
      expect(view.commits.count).toBe(1);
      expect(view.text("reasoning-r")).toBe("thinking");
      expect(view.text("shells")).toBe("2");
    } finally {
      await view.unmount();
    }
  });

  it("a write through the app registry renders at once and carries the streamed text waiting for the frame", async () => {
    const draft = Atom.make("").pipe(Atom.keepAlive);
    const view = await mount(
      <>
        <TextRow id="w" />
        <Draft atom={draft} />
      </>,
    );
    try {
      await act(async () => push("text:w", "partial reply"));
      await act(async () => appAtomRegistry.set(draft, "typed"));
      expect(view.commits.count).toBe(1);
      expect(view.text("w")).toBe("partial reply");
      expect(view.text("draft")).toBe("typed");
      await act(async () => runFrame());
      expect(view.commits.count).toBe(1);
    } finally {
      await view.unmount();
    }
  });
});
