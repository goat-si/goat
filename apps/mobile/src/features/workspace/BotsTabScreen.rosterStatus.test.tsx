// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { Atom, AtomRegistry } from "effect/reactivity";
import { formatMessage } from "generaltranslation";
import { hashSource } from "generaltranslation/id";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

import { fallbackTranslate, type SafeGTFn } from "../../i18n/safeGT";
import ko from "../../i18n/translations/ko.json";

const shells = vi.hoisted(() => new Map<string, unknown>());
const reads = vi.hoisted(() => ({ count: 0 }));

vi.mock("../../state/threads", async () => {
  const { Atom: AtomModule } = await import("effect/reactivity");
  const atoms = new Map<string, unknown>();
  return {
    environmentThreadShells: {
      quietThreadShellAtom: (ref: { readonly environmentId: string; readonly threadId: string }) => {
        const key = ref.environmentId + ":" + ref.threadId;
        reads.count += 1;
        if (!atoms.has(key)) atoms.set(key, AtomModule.make<unknown>(shells.get(key) ?? null));
        return atoms.get(key);
      },
    },
  };
});

const { botStatusLine, useRosterShells } = await import("./BotsTabScreen.rosterStatus");
const { environmentThreadShells } = await import("../../state/threads");
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

type Ref = { readonly environmentId: string; readonly threadId: string } | null;

describe("botStatusLine", () => {
  const korean: SafeGTFn = (source, options) => {
    const message = (ko as Record<string, string>)[hashSource({ source, dataFormat: "ICU" })];
    if (!message) throw new Error(`Missing Korean translation for ${source}`);
    return formatMessage(message, { locales: "ko", variables: options as Record<string, string | number> });
  };
  const nowMs = Date.parse("2026-12-15T12:00:00Z");
  const running = (minutes: number, waiting = false) =>
    ({
      archivedAt: null,
      deletedAt: null,
      latestRun: null,
      hasPendingUserInput: waiting,
      runtime: { status: "running", activityStartedAt: new Date(nowMs - minutes * 60_000).toISOString() },
    }) as EnvironmentThreadShell;

  it.each([
    ["Needs you · Studio", "확인 필요 · Studio", running(5, true), 2],
    ["1 item needs you", "확인 필요 1건", running(5), 1],
    ["3 items need you", "확인 필요 3건", null, 3],
    ["Working · Studio", "작업 중 · Studio", running(0.5), 0],
    ["Working 5m · Studio", "5분째 작업 중 · Studio", running(5), 0],
    ["Working 1h · Studio", "1시간째 작업 중 · Studio", running(60), 0],
    ["Working 2h 5m · Studio", "2시간 5분째 작업 중 · Studio", running(125), 0],
  ] as const)("localizes the row and spoken subtitle for %s", (en, koText, shell, ownedAsks) => {
    const input = {
      shell,
      ownedAsks,
      nowMs,
      isMain: false,
      purpose: null,
      machineLabelFor: () => "Studio",
      plainLine: (text: string) => text,
    };
    expect(botStatusLine({ ...input, gt: fallbackTranslate }).subtitle).toBe(en);
    const { subtitle } = botStatusLine({ ...input, gt: korean });
    expect(subtitle).toBe(koText);
    expect(korean("Open {name}. {subtitle}", { name: "봇", subtitle })).toBe(`봇 열기. ${koText}`);
  });
});

describe("useRosterShells", () => {
  it("reads every roster conversation in the first commit and follows a shell change", () => {
    shells.set("env:a", { id: "a" });
    shells.set("env:b", { id: "b" });
    const registry = AtomRegistry.make();
    const seen: Array<ReadonlyArray<unknown>> = [];
    function Probe(props: { readonly refs: ReadonlyArray<Ref> }) {
      seen.push(useRosterShells(props.refs as never, true));
      return null;
    }
    const host = document.createElement("div");
    const root = createRoot(host);
    const refs: ReadonlyArray<Ref> = [
      { environmentId: "env", threadId: "a" },
      null,
      { environmentId: "env", threadId: "b" },
    ];
    act(() => {
      root.render(
        <RegistryContext.Provider value={registry}>
          <Probe refs={refs} />
        </RegistryContext.Provider>,
      );
    });
    expect(seen[0]).toEqual([{ id: "a" }, null, { id: "b" }]);
    const renders = seen.length;
    const rerender = () =>
      act(() => {
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe refs={[...refs]} />
          </RegistryContext.Provider>,
        );
      });
    // Once subscribed, a parent render with equal refs renders once and keeps the same value.
    rerender();
    const settled = seen.length;
    const value = seen.at(-1);
    rerender();
    expect(seen.length).toBe(settled + 1);
    expect(seen.at(-1)).toBe(value);
    expect(value).toEqual([{ id: "a" }, null, { id: "b" }]);
    expect(renders).toBe(1);
    // One conversation changes: one update carries it, the others keep their values.
    const atomA = environmentThreadShells.quietThreadShellAtom({ environmentId: "env", threadId: "a" } as never);
    act(() => registry.set(atomA as Atom.Writable<unknown>, { id: "a", status: "running" }));
    expect(seen.at(-1)).toEqual([{ id: "a", status: "running" }, null, { id: "b" }]);
    act(() => root.unmount());
  });

  it("returns no shells for an empty roster", () => {
    const registry = AtomRegistry.make();
    let value: ReadonlyArray<unknown> | null = null;
    function Probe() {
      value = useRosterShells([], true);
      return null;
    }
    const root = createRoot(document.createElement("div"));
    act(() => {
      root.render(
        <RegistryContext.Provider value={registry}>
          <Probe />
        </RegistryContext.Provider>,
      );
    });
    expect(value).toEqual([]);
    expect(Atom).toBeDefined();
    act(() => root.unmount());
  });
});
