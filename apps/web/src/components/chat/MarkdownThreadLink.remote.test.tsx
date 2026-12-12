// @vitest-environment jsdom
// Owner bug 2026-12-04: a goat-thread link to a thread a lane on another machine started (depth 2+) opened nothing.
// GOAT 1 opens the environment of the thread the link resolves to (MarkdownThreadLink.tsx:40 @916b5ccc): a held card
// on another machine opens there, an id no held card names is looked up through the host (locate_thread), and two
// machines holding the id open neither.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { threadKey } from "../../host/threadIdentity.ts";
import type { Transport } from "../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../host/wire.ts";
import { setGoat2Navigator } from "../../npm-shims/tanstack-react-router.tsx";
import { toastManager } from "../ui/toast.tsx";
import { parseThreadLinkHref } from "~/runtime-overrides/shared/threadLinks.ts";
import { threadLinkMarkdown } from "../../sidebar/threadLinkMarkdown.ts";
import { MarkdownThreadLink } from "./MarkdownThreadLink.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const STUDIO = { nodeId: "peer-b", name: "Mac Studio" };
const MINI = { nodeId: "peer-c", name: "Mac mini" };

function card(id: string, title: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id, kind: "user", botId: null, title, projectId: null, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: "/repo" },
    engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, total: 0 },
    followUpMode: "followup", archivedAt: null, updatedAt: "2026-12-04T12:00:00.000Z", epoch: "e1", appliedSeq: 1, cardSeq: 1,
    ...overrides,
  } as ThreadCard;
}

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  vi.restoreAllMocks();
});

function renderLink(cards: ReadonlyArray<ThreadCard>, threadId: string, environmentId = "goat2-local") {
  const sent: ClientFrame[] = [];
  const listeners = new Set<(frame: HostFrame) => void>();
  const transport: Transport = {
    state: "open",
    send: (frame) => void sent.push(frame),
    close() {},
    onState: () => () => {},
    onFrame: (cb) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
  };
  const client = new HostClient(transport, {
    outbox: memoryStorage(),
    cache: { load: () => ({ cards: Object.fromEntries(cards.map((c) => [threadKey(c.id, c.machine), c])), bots: {} }), save: () => {} },
    demo: null,
  });
  const navigated: string[] = [];
  setGoat2Navigator((options) => void navigated.push(String(options.to)));
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanup = () => {
    act(() => root.unmount());
    client.close();
    container.remove();
    cleanup = null;
  };
  act(() => {
    root.render(
      createElement(
        HostProvider as React.ComponentType<Omit<React.ComponentProps<typeof HostProvider>, "children"> & { children?: React.ReactNode }>,
        { value: { client, now: () => new Date(), desktop: false, build: null } },
        createElement(MarkdownThreadLink, {
          environmentId: EnvironmentId.make(environmentId),
          threadId: ThreadId.make(threadId),
          label: "Thread: review task",
          markdown: `[review task](goat-thread://v1/${threadId})`,
        }),
      ),
    );
  });
  const emit = (frame: HostFrame) => {
    for (const cb of listeners) cb(frame);
  };
  const button = () => container.querySelector<HTMLButtonElement>("[data-markdown-thread-link]")!;
  return { container, sent, emit, navigated, button };
}

const locates = (sent: ReadonlyArray<ClientFrame>) => sent.filter((frame) => frame.type === "locate_thread") as Array<Extract<ClientFrame, { type: "locate_thread" }>>;

async function answer(emit: (frame: HostFrame) => void, reqId: string, threadLocation: unknown) {
  await act(async () => {
    emit({ type: "command_result", reqId, ok: true, value: { threadLocation } } as never);
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("goat-thread links to a thread on another machine", () => {
  // A remote row's Copy > Thread (threadLinkMarkdown) pasted anywhere: the scoped link names its machine and its id is
  // decoded once, so an id holding a percent escape opens as written (review round 1 P2).
  it("opens a copied scoped link on its machine with its id as written, card or not", () => {
    const markdown = threadLinkMarkdown({ id: "x%2Fy", title: "Escaped id", machine: STUDIO });
    const token = parseThreadLinkHref(/\]\((.+)\)$/.exec(markdown)?.[1] ?? "");
    expect(token).not.toBeNull();
    const unheld = renderLink([], token!);
    act(() => unheld.button().click());
    expect(locates(unheld.sent)).toHaveLength(0);
    expect(unheld.navigated).toEqual(["/peer-b/" + encodeURIComponent("x%2Fy")]);
    cleanup?.();
    const held = renderLink([card("x%2Fy", "Escaped id on the studio", { machine: STUDIO }), card("x/y", "Other id", { machine: STUDIO })], token!);
    expect(held.button().textContent).toBe("Escaped id on the studio");
    act(() => held.button().click());
    expect(held.navigated).toEqual(["/peer-b/" + encodeURIComponent("x%2Fy")]);
  });

  it("opens a held depth-2 card on its own machine, never this machine's route", () => {
    const lane = card("t-lane", "Lane on the studio", { machine: STUDIO });
    const review = card("t-review", "Review round 1", { machine: STUDIO, parent: { threadId: "t-lane", byItemId: "call-1" } as never });
    const { button, navigated } = renderLink([lane, review], "t-review");
    expect(button().textContent).toBe("Review round 1");
    act(() => button().click());
    expect(navigated).toEqual(["/peer-b/t-review"]);
  });

  it("asks the host which machine holds an id no card here names, then opens it there", async () => {
    const { button, navigated, sent, emit } = renderLink([], "t-gate");
    act(() => button().click());
    expect(navigated).toEqual([]);
    const asked = locates(sent);
    expect(asked).toHaveLength(1);
    expect(asked[0]!.threadId).toBe("t-gate");
    await answer(emit, asked[0]!.reqId, { threadId: "t-gate", outcome: "remote", machine: STUDIO });
    expect(navigated).toEqual(["/peer-b/t-gate"]);
  });

  it("opens neither machine when two hold the id, and names the unreachable machine when nobody answered for it", async () => {
    const toasts = vi.spyOn(toastManager, "add");
    const both = renderLink([card("t-dup", "On studio", { machine: STUDIO }), card("t-dup", "On mini", { machine: MINI })], "t-dup");
    act(() => both.button().click());
    expect(both.navigated).toEqual([]);
    expect(locates(both.sent)).toHaveLength(0);
    expect(toasts.mock.calls.at(-1)?.[0]).toMatchObject({ title: "More than one machine has a thread with this id" });
    cleanup?.();

    const offline = renderLink([], "t-far");
    act(() => offline.button().click());
    await answer(offline.emit, locates(offline.sent)[0]!.reqId, { threadId: "t-far", outcome: "not_found", unreachable: [STUDIO] });
    expect(offline.navigated).toEqual([]);
    expect(toasts.mock.calls.at(-1)?.[0]).toMatchObject({ title: "This thread isn't on any machine that answered", description: "On Mac Studio · can't reach it" });
    cleanup?.();

    // A fleet of 100: past the 16 names the host counts the other machines that did not answer, and the card says so.
    const fleet = renderLink([], "t-fleet");
    act(() => fleet.button().click());
    await answer(fleet.emit, locates(fleet.sent)[0]!.reqId, { threadId: "t-fleet", outcome: "not_found", unreachable: [STUDIO], unreachableOmitted: 83 });
    expect(toasts.mock.calls.at(-1)?.[0]).toMatchObject({ description: "On Mac Studio · can't reach it\n83 more machines didn't answer" });
  });

  it("a scoped link opens the machine it names, never another machine's card with that id", () => {
    const { button, navigated, sent } = renderLink([card("t-x", "Studio thread", { machine: STUDIO })], "thread:peer-c:t-x");
    act(() => button().click());
    expect(locates(sent)).toHaveLength(0);
    expect(navigated).toEqual(["/peer-c/t-x"]);
  });

  it("inside a thread on another machine, a card that machine holds wins over this machine's card with that id", () => {
    const { button, navigated, sent } = renderLink([card("t-child", "Here"), card("t-child", "On the studio", { machine: STUDIO })], "t-child", "peer-b");
    act(() => button().click());
    expect(locates(sent)).toHaveLength(0);
    expect(navigated).toEqual(["/peer-b/t-child"]);
  });

  it("inside a thread on another machine, a card only this machine holds opens here", () => {
    const { button, navigated, sent } = renderLink([card("t-child", "A local thread")], "t-child", "peer-b");
    act(() => button().click());
    expect(locates(sent)).toHaveLength(0);
    expect(navigated).toEqual(["/goat2-local/t-child"]);
  });

  // The host's locate_thread answers "local" whenever this machine holds the id, so it cannot settle this one.
  it("inside a thread on machine A, an id this machine and B both hold opens neither and asks nobody", () => {
    const toasts = vi.spyOn(toastManager, "add");
    const { button, navigated, sent } = renderLink([card("t-child", "Here"), card("t-child", "On the studio", { machine: STUDIO })], "t-child", "peer-a");
    act(() => button().click());
    expect(navigated).toEqual([]);
    expect(locates(sent)).toHaveLength(0);
    expect(toasts.mock.calls.at(-1)?.[0]).toMatchObject({ title: "More than one machine has a thread with this id" });
  });

  it("tries the written and the decoded id on this machine before any other machine", () => {
    const { button, navigated } = renderLink([card("x%2Fy", "On the studio", { machine: STUDIO }), card("x/y", "Here")], "x%2Fy");
    act(() => button().click());
    expect(navigated).toEqual(["/goat2-local/x%2Fy"]);
  });

  // Audit P1-2 (AUDIT-SAME-PEN-UNIFIED-UX): from machine C, a thread on machine A links a child that machine B runs
  // (A's agent repeats the bare id peer_launch returned). It opened A:<child> and waited forever in RemoteThreadPending.
  it("inside a thread on machine A, a bare link to a child whose card machine B holds opens on B at once", () => {
    const MACHINE_A = { nodeId: "peer-a", name: "Machine A" };
    const { button, navigated, sent } = renderLink(
      [card("t-lane", "Lane on A", { machine: MACHINE_A }), card("t-child", "Child on B", { machine: STUDIO })],
      "t-child",
      "peer-a",
    );
    expect(button().textContent).toBe("Child on B");
    act(() => button().click());
    expect(locates(sent)).toHaveLength(0);
    expect(navigated).toEqual(["/peer-b/t-child"]);
  });

  it("inside a thread on machine A, two other machines holding the id open neither", () => {
    const toasts = vi.spyOn(toastManager, "add");
    const { button, navigated, sent } = renderLink(
      [card("t-child", "On studio", { machine: STUDIO }), card("t-child", "On mini", { machine: MINI })],
      "t-child",
      "peer-a",
    );
    act(() => button().click());
    expect(navigated).toEqual([]);
    expect(locates(sent)).toHaveLength(0);
    expect(toasts.mock.calls.at(-1)?.[0]).toMatchObject({ title: "More than one machine has a thread with this id" });
  });

  it("inside a thread on machine A, an id no card here names is looked up, never opened on A blindly", async () => {
    const { button, navigated, sent, emit } = renderLink([card("t-lane", "Lane on A", { machine: { nodeId: "peer-a", name: "Machine A" } })], "t-child", "peer-a");
    act(() => button().click());
    expect(navigated).toEqual([]);
    const asked = locates(sent);
    expect(asked).toHaveLength(1);
    expect(asked[0]!.threadId).toBe("t-child");
    await answer(emit, asked[0]!.reqId, { threadId: "t-child", outcome: "remote", machine: STUDIO });
    expect(navigated).toEqual(["/peer-b/t-child"]);
  });

  it("inside a thread on machine A, a host without locate_thread opens the id on A", async () => {
    const { button, navigated, sent, emit } = renderLink([], "t-child", "peer-a");
    act(() => button().click());
    const asked = locates(sent);
    expect(asked).toHaveLength(1);
    await act(async () => {
      emit({ type: "command_result", reqId: asked[0]!.reqId, ok: false, error: { code: "unavailable", reason: "unsupported", message: "Unsupported command on this host.", retryable: false } } as never);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(navigated).toEqual(["/peer-a/t-child"]);
  });

  it("inside a thread on machine A, a lookup that fails for another reason says so and opens nothing", async () => {
    const toasts = vi.spyOn(toastManager, "add");
    const { button, navigated, sent, emit } = renderLink([], "t-child", "peer-a");
    act(() => button().click());
    await act(async () => {
      emit({ type: "command_result", reqId: locates(sent)[0]!.reqId, ok: false, error: { code: "unavailable", reason: "peer_timeout", message: "No answer in time.", retryable: true } } as never);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(navigated).toEqual([]);
    expect(toasts.mock.calls.at(-1)?.[0]).toMatchObject({ type: "error", title: "Can't look up this thread right now", description: "No answer in time." });
  });
});
