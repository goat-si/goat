// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { EnvironmentId, RunId, ThreadId } from "@goat2/contracts";
import { Atom, AtomRegistry } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

type NativeProps = {
  readonly children?: ReactNode;
  readonly accessibilityLabel?: string;
  readonly accessibilityRole?: string;
  readonly accessibilityHint?: string;
  readonly accessibilityState?: { readonly expanded?: boolean };
  readonly className?: string;
  readonly onPress?: () => void;
};

// React Native renders through react-dom here; role, label and expanded state become DOM
// attributes so the assertions read like what VoiceOver announces.
vi.mock("react-native", () => ({
  Platform: { OS: "ios", select: (opts: { ios?: unknown; default?: unknown }) => opts.ios ?? opts.default },
  View: (props: NativeProps) => <div className={props.className}>{props.children}</div>,
  Pressable: (props: NativeProps) => (
    <button
      aria-label={props.accessibilityLabel}
      aria-description={props.accessibilityHint}
      aria-expanded={props.accessibilityState?.expanded}
      className={props.className}
      data-role={props.accessibilityRole}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({}) }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
// Every thread shell, subagent children included, as the live store holds them.
vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    environmentThreadShells: {
      quietThreadShellsAtom: Atom.make([] as ReadonlyArray<unknown>).pipe(Atom.keepAlive),
    },
  };
});

vi.mock("../goat-bot/GoatBotFace", () => ({
  GoatBotFace: () => <span data-face="main" />,
  GoatBotFaceAvatar: (props: { emoji?: string; avatarImageUrl?: string }) => <span data-face="member" data-photo={props.avatarImageUrl}>{props.emoji}</span>,
}));
const roster = vi.hoisted(() => ({ bots: [] as Array<Record<string, unknown>> }));
vi.mock("../goat-bot/useMobileBotRoster", () => ({ useMobileBotRoster: () => ({ listedBots: roster.bots }) }));

import { makeThreadShellFixture } from "../../test-fixtures";
import { environmentThreadShells } from "../../state/threads";
import { ThreadListBotsFold } from "./ThreadListBotsFold";

const shellsAtom = environmentThreadShells.quietThreadShellsAtom as unknown as Atom.Writable<
  ReadonlyArray<EnvironmentThreadShell>
>;
const environmentId = EnvironmentId.make("environment-1");
const SESSION = "goat-bot-session:conversation";

function thread(
  id: string,
  botWorkKind: string | undefined,
  options: { readonly running?: boolean; readonly childOf?: string; readonly machine?: string } = {},
): EnvironmentThreadShell {
  const base = makeThreadShellFixture({ environmentId, id: ThreadId.make(id), title: `Title ${id}` });
  const running = options.running ?? true;
  return {
    ...base,
    ...(options.childOf === undefined
      ? {}
      : {
          lineage: {
            ...base.lineage,
            parentThreadId: ThreadId.make(options.childOf),
            relationshipToParent: "subagent" as const,
          },
        }),
    source: {
      ...base.source,
      activeRunId: running ? RunId.make(`run-${id}`) : null,
      ...(botWorkKind === undefined ? {} : { botWorkKind }),
      ...(options.machine === undefined
        ? {}
        : { remoteMachine: { nodeId: `node-${options.machine}`, name: options.machine } }),
    },
  };
}

let root: Root;
let container: HTMLDivElement;
let registry: AtomRegistry.AtomRegistry;
const onSelectThread = vi.fn();

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  registry = AtomRegistry.make();
  onSelectThread.mockReset();
  roster.bots = [];
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const mount = (visible = true) =>
  act(() =>
    root.render(
      <RegistryContext.Provider value={registry}>
        <ThreadListBotsFold visible={visible} onSelectThread={onSelectThread} />
      </RegistryContext.Provider>,
    ),
  );
const publish = (threads: ReadonlyArray<EnvironmentThreadShell>) =>
  act(() => registry.set(shellsAtom, threads));
const render = (threads: ReadonlyArray<EnvironmentThreadShell>) => {
  publish(threads);
  mount();
};
const header = () => container.querySelector<HTMLButtonElement>('button[aria-label^="Bots"]');
const rows = () =>
  [...container.querySelectorAll<HTMLButtonElement>("button")].filter((button) => button !== header());
const rowLabels = () => rows().map((row) => row.getAttribute("aria-label"));

describe("ThreadListBotsFold", () => {
  it("caps the running dots at eight", () => {
    render(Array.from({ length: 10 }, (_, index) => thread(`dot-${index}`, "coding")));
    expect(header()?.querySelectorAll(".bg-status-online")).toHaveLength(8);
  });
  it("shows the dispatching member face and name, with a borderless header", () => {
    roster.bots = [
      { botId: "main", role: "main", name: "Chief", environmentId, sessionThreadId: "thr_main" },
      { botId: "member", role: "member", name: "Mina", avatar: "🐐", environmentId, sessionThreadId: "thr_member" },
    ];
    const work = thread("a", "coding", { machine: "Mini" });
    render([{ ...work, source: { ...work.source, botId: "member" } }, thread("b", "coding")]);
    expect(header()?.parentElement?.className).not.toMatch(/border|rounded/);
    act(() => header()?.click());
    expect(container.querySelector('[data-face="member"]')?.textContent).toBe("🐐");
    expect(container.querySelector('[data-face="main"]')).not.toBeNull();
    expect(container.textContent).toContain("Mina · Mini");
    expect(container.textContent).toContain("Chief");
    expect(rowLabels()).toEqual(["Title a, Mina, on Mini, running", "Title b, Chief, running"]);
  });

  it("shows a main photo only for work matched to that bot", () => {
    const photo = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png";
    roster.bots = [
      { botId: "main", role: "main", name: "Chief", environmentId, sessionThreadId: "thr_main", avatarImageUrl: photo },
    ];
    const work = thread("a", "coding");
    render([{ ...work, source: { ...work.source, botId: "main" } }, thread("b", "coding")]);
    act(() => header()?.click());
    expect(rows()[0]?.querySelector("[data-photo]")?.getAttribute("data-photo")).toBe(photo);
    expect(rows()[1]?.querySelector("[data-photo]")).toBeNull();
    expect(rows()[1]?.querySelector('[data-face="main"]')).not.toBeNull();
  });

  it("removes archived work immediately during its hold", () => {
    vi.useFakeTimers();
    try {
      const coding = thread("a", "coding");
      render([coding]);
      publish([{ ...coding, source: { ...coding.source, activeRunId: null } }]);
      expect(header()).not.toBeNull();
      publish([{ ...coding, archivedAt: "2026-12-06T00:00:00.000Z" }]);
      expect(header()).toBeNull();
    } finally { vi.useRealTimers(); }
  });
  it("keeps an expanded thread through a short run interruption", () => {
    vi.useFakeTimers();
    try {
      render([thread("a", "coding")]);
      act(() => header()?.click());
      publish([thread("a", "coding", { running: false })]);
      expect(header()?.getAttribute("aria-expanded")).toBe("true");
      // The held row still counts: the header does not drop to zero between two turns.
      expect(header()?.getAttribute("aria-label")).toBe("Bots, 1 running");
      expect(header()?.querySelectorAll(".bg-status-online")).toHaveLength(1);
      expect(rowLabels()).toEqual(["Title a, GOAT, running"]);
      act(() => vi.advanceTimersByTime(2000));
      publish([thread("a", "coding")]);
      expect(header()?.getAttribute("aria-expanded")).toBe("true");
      act(() => vi.advanceTimersByTime(600));
      expect(rowLabels()).toEqual(["Title a, GOAT, running"]);
    } finally { vi.useRealTimers(); }
  });

  it("renders nothing while no bot coding thread runs", () => {
    render([thread("general", "general"), thread("plain", undefined), thread("done", "coding", { running: false })]);
    expect(container.innerHTML).toBe("");
  });

  it("shows one collapsed line with the running count, and its header only folds and unfolds", () => {
    render([thread("a", "coding"), thread("b", "coding"), thread("general", "general")]);
    expect(container.textContent).toContain("Bots · 2 running");
    expect(header()?.getAttribute("aria-expanded")).toBe("false");
    expect(header()?.getAttribute("data-role")).toBe("button");
    expect(header()?.getAttribute("aria-label")).toBe("Bots, 2 running");
    expect(rows()).toHaveLength(0);

    act(() => header()?.click());
    expect(header()?.getAttribute("aria-expanded")).toBe("true");
    expect(rowLabels()).toEqual(["Title a, GOAT, running", "Title b, GOAT, running"]);
    expect(onSelectThread).not.toHaveBeenCalled();

    act(() => header()?.click());
    expect(header()?.getAttribute("aria-expanded")).toBe("false");
    expect(rows()).toHaveLength(0);
    expect(onSelectThread).not.toHaveBeenCalled();
  });

  it("counts coding a bot started as a child of its session, which the navigation list leaves out", () => {
    const child = thread("bot-child", "coding", { childOf: SESSION });
    render([thread(SESSION, undefined), child, thread("general-child", "general", { childOf: SESSION })]);
    expect(container.textContent).toContain("Bots · 1 running");
    act(() => header()?.click());
    act(() => rows()[0]?.click());
    expect(onSelectThread).toHaveBeenCalledWith(child);
  });

  it("names the machine of a remote coding thread to screen readers", () => {
    render([thread("same-a", "coding", { machine: "Mac Studio" }), thread("same-b", "coding")]);
    act(() => header()?.click());
    expect(rowLabels()).toEqual(["Title same-a, GOAT, on Mac Studio, running", "Title same-b, GOAT, running"]);
    expect(container.textContent).toContain("Mac Studio");
  });

  it("opens a coding thread from its row", () => {
    const coding = thread("a", "coding");
    render([coding]);
    act(() => header()?.click());
    act(() => rows()[0]?.click());
    expect(onSelectThread).toHaveBeenCalledTimes(1);
    expect(onSelectThread).toHaveBeenCalledWith(coding);
  });

  it("drops a thread after the hold without touching the thread already opened", () => {
    vi.useFakeTimers();
    render([thread("a", "coding"), thread("b", "coding")]);
    act(() => header()?.click());
    act(() => rows()[0]?.click());
    expect(onSelectThread).toHaveBeenCalledTimes(1);

    publish([thread("a", "coding", { running: false }), thread("b", "coding")]);
    act(() => vi.advanceTimersByTime(2500));
    expect(container.textContent).toContain("Bots · 1 running");
    expect(rowLabels()).toEqual(["Title b, GOAT, running"]);

    publish([thread("a", "coding", { running: false }), thread("b", "coding", { running: false })]);
    act(() => vi.advanceTimersByTime(2500));
    expect(container.innerHTML).toBe("");
    vi.useRealTimers();
    // Completion only changes the fold; it never opens, closes or reselects a thread.
    expect(onSelectThread).toHaveBeenCalledTimes(1);
  });

  it("starts collapsed again when bots run after the fold emptied", () => {
    vi.useFakeTimers();
    render([thread("a", "coding")]);
    act(() => header()?.click());
    publish([thread("a", "coding", { running: false })]);
    act(() => vi.advanceTimersByTime(2500));
    publish([thread("c", "coding")]);
    expect(header()?.getAttribute("aria-expanded")).toBe("false");
    vi.useRealTimers();
  });

  it("keeps its last rows and stops reading shells while Threads is hidden", () => {
    render([thread("a", "coding")]);
    mount(false);
    publish([thread("a", "coding"), thread("b", "coding")]);
    expect(container.textContent).toContain("Bots · 1 running");
    mount(true);
    expect(container.textContent).toContain("Bots · 2 running");
  });
});
