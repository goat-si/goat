// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { Atom, AtomRegistry } from "effect/reactivity";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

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

const { useRosterShells } = await import("./BotsTabScreen.rosterStatus");
const { environmentThreadShells } = await import("../../state/threads");
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

type Ref = { readonly environmentId: string; readonly threadId: string } | null;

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
