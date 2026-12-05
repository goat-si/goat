// @vitest-environment jsdom
// A thread on another machine (cc-03) that started a codex child: its inline subagent row shows the codex logo and
// the child card's title, the way a local thread's row does (owner report 2026-12-05: "UN" initials and the raw prompt).
import { act, createElement, Fragment, useLayoutEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ref?: { current: unknown } | ((value: unknown) => void);
  }) => {
    useLayoutEffect(() => {
      const handle = {
        scrollToEnd: vi.fn(),
        scrollToIndex: vi.fn(),
        scrollToOffset: vi.fn(),
        getScrollableNode: () => null,
        getState: () => ({ listen: () => () => {}, scroll: 0, scrollLength: 0, contentLength: 0, isAtEnd: true }),
      };
      if (typeof props.ref === "function") props.ref(handle);
      else if (props.ref) props.ref.current = handle;
    }, [props.ref]);
    return createElement(
      "div",
      null,
      props.data.map((item, index) =>
        createElement(
          Fragment,
          { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) },
          props.renderItem({ item, index }) as React.ReactNode,
        ),
      ),
    );
  },
}));

import type { MachineRef } from "@goat2/contracts-rs";
import { V1I18n, V1ThreadTimeline } from "@v1/surfaces";
import { HostClient } from "../../../../host/client.ts";
import { blankCard, line } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import type { ClientFrame, HostFrame, LogLine, ThreadCard } from "../../../../host/wire.ts";
import type { ServerProviderEntry } from "../../../../providers/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class TestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  send(frame: ClientFrame) {
    this.sent.push(frame);
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState() {
    return () => {};
  }
  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }
  close() {}
}

const CC03: MachineRef = { nodeId: "node-cc03", name: "cc-03" };
const AT = "2026-12-05T10:00:00.000Z";
const at = (s: number) => new Date(Date.parse(AT) + s * 1000).toISOString();
const PROMPT = "You are a reviewer. Read the diff on goat2_fix and report P0/P1 findings with file:line.";

const card = (id: string, patch: Partial<ThreadCard>): ThreadCard => ({
  ...blankCard(id, "user", `Thread ${id}`, AT, { botId: null, parent: null, model: "gpt-6.1-terra", cwd: "/repo" }),
  ...patch,
});

const lines: LogLine[] = [
  line(1, at(1), { type: "input.accepted", inputId: "u1", from: { kind: "user" }, mode: "followup", text: "Review it", clientRequestId: "c-u1" }),
  line(2, at(2), { type: "run.started", runId: "r1", inputIds: ["u1"], generation: 1, engineRef: null }),
  line(3, at(3), { type: "child.started", childThreadId: "thr_child", task: PROMPT, byItemId: "mcp:r1:task.create" }),
];

let cleanups: Array<() => void> = [];
const origMatchMedia = window.matchMedia;
const origRO = globalThis.ResizeObserver;
const origGetAnimations = Element.prototype.getAnimations;

beforeEach(() => {
  window.localStorage.clear();
  Element.prototype.getAnimations = () => [];
  window.matchMedia = vi.fn((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn(() => false),
  })) as unknown as typeof window.matchMedia;
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  }
  HTMLElement.prototype.scrollIntoView = vi.fn();
});

afterEach(() => {
  for (const fn of cleanups.splice(0)) fn();
  document.body.innerHTML = "";
  window.matchMedia = origMatchMedia;
  globalThis.ResizeObserver = origRO;
  Element.prototype.getAnimations = origGetAnimations;
});

function renderRemoteTimeline(
  cards: ReadonlyArray<ThreadCard>,
  onOpenThread: (id: string) => void,
  threadMachineProviders: ServerProviderEntry[] | null = null,
) {
  const transport = new TestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const sub = transport.sent.find((f) => f.type === "subscribe_cards");
  if (!sub || sub.type !== "subscribe_cards") throw new Error("expected subscribe_cards");
  act(() => {
    for (const c of cards) transport.emit({ type: "card_changed", subId: sub.subId, card: c });
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e1", cardSeq: 1, remotes: [{ nodeId: CC03.nodeId, epoch: "r1", cardSeq: cards.length }] } });
  });
  const host = document.createElement("div");
  document.body.appendChild(host);
  let root: Root | null = createRoot(host);
  act(() => {
    root?.render(
      createElement(HostProvider, {
        value: { client, now: () => new Date(at(5)), desktop: false, build: null },
        children: createElement(V1I18n, {
          children: createElement(V1ThreadTimeline, {
            threadId: threadKey("thr_parent", CC03),
            lines,
            streaming: {},
            streamKinds: {},
            running: {},
            onOpenThread,
            pending: [],
            threadMachineProviders,
          }),
        }),
      }),
    );
  });
  cleanups.push(() => {
    act(() => root?.unmount());
    root = null;
    host.remove();
  });
  return host;
}

describe("inline subagent row of a thread on another machine", () => {
  it("shows the child's provider logo and card title, and opens the child by its raw id from the thread's machine", () => {
    const parent = card("thr_parent", { machine: CC03, title: "Coordinator on cc-03" });
    const child = card("thr_child", {
      machine: CC03,
      title: "Review goat2_fix diff",
      parent: { threadId: "thr_parent", byItemId: "mcp:r1:task.create" },
      status: "running",
    });
    const onOpenThread = vi.fn();
    const host = renderRemoteTimeline([parent, child], onOpenThread);

    const row = host.querySelector<HTMLButtonElement>('[data-v2-item-type="subagent"]');
    expect(row).not.toBeNull();
    expect(row?.textContent).toContain("Review goat2_fix diff");
    expect(row?.textContent).not.toContain("You are a reviewer");

    const avatar = row?.querySelector("[data-subagent-avatar]");
    expect(avatar).not.toBeNull();
    expect(avatar?.querySelector("svg")).not.toBeNull();
    expect(avatar?.textContent?.trim()).not.toBe("UN");
    expect(avatar?.querySelector('[role="img"]')?.getAttribute("aria-label")).toMatch(/codex/i);

    act(() => row?.click());
    expect(onOpenThread).toHaveBeenCalledWith("thr_child");
  });

  it("reads a custom instance's driver from the remote machine's provider list", () => {
    const parent = card("thr_parent", { machine: CC03 });
    const child = card("thr_child", {
      machine: CC03,
      title: "Claude review",
      parent: { threadId: "thr_parent", byItemId: "mcp:r1:task.create" },
      engine: { ...parent.engine, providerInstanceId: "team-agent", modelSelection: { instanceId: "team-agent", model: "claude-opus-4-6" } },
    });
    const remoteCatalog = [{ instanceId: "team-agent", driver: "claudeAgent" }] as ServerProviderEntry[];
    const host = renderRemoteTimeline([parent, child], vi.fn(), remoteCatalog);

    const avatar = host.querySelector('[data-v2-item-type="subagent"] [data-subagent-avatar]');
    expect(avatar?.querySelector("svg")).not.toBeNull();
    expect(avatar?.querySelector('[role="img"]')?.getAttribute("aria-label")).toMatch(/claude/i);
  });
});
