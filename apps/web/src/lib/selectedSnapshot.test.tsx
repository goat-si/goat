// @vitest-environment jsdom
import { act, StrictMode, useLayoutEffect, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { useShallow } from "zustand/react/shallow";
import { afterEach, describe, expect, it, vi } from "vitest";
import { type SnapshotSource, useSelectedSnapshot } from "./selectedSnapshot";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

interface Snap {
  readonly a: number;
  readonly b: number;
  readonly label: string;
}

function snapshotStore(initial: Snap) {
  let snap = initial;
  const listeners = new Set<() => void>();
  const source: SnapshotSource<Snap> = {
    subscribe: (onChange) => {
      listeners.add(onChange);
      return () => listeners.delete(onChange);
    },
    getSnapshot: () => snap,
  };
  return {
    source,
    listeners,
    emit(next: Partial<Snap>) {
      snap = { ...snap, ...next };
      for (const listener of listeners) listener();
    },
  };
}

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

function mount(node: ReactNode) {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => root?.render(node));
}

describe("useSelectedSnapshot", () => {
  it("re-renders when the selected field changes, not when another field of the snapshot does", () => {
    const store = snapshotStore({ a: 1, b: 1, label: "x" });
    const renders: number[] = [];
    function Reader() {
      const a = useSelectedSnapshot(store.source, (snap) => snap.a);
      renders.push(a);
      return <span>{a}</span>;
    }
    mount(<Reader />);
    act(() => store.emit({ b: 2 }));
    act(() => store.emit({ label: "y" }));
    expect(renders).toEqual([1]);
    act(() => store.emit({ a: 5 }));
    expect(renders).toEqual([1, 5]);
    expect(container?.textContent).toBe("5");
  });

  it("keeps a useShallow object selection while its fields are equal and replaces it when one changes", () => {
    const store = snapshotStore({ a: 1, b: 1, label: "x" });
    const seen: Array<{ readonly a: number; readonly label: string }> = [];
    function Reader() {
      const picked = useSelectedSnapshot(store.source, useShallow((snap: Snap) => ({ a: snap.a, label: snap.label })));
      seen.push(picked);
      return <span>{picked.label}</span>;
    }
    mount(<Reader />);
    act(() => store.emit({ b: 9 }));
    expect(seen).toHaveLength(1);
    act(() => store.emit({ label: "y" }));
    expect(seen).toHaveLength(2);
    expect(seen[1]).toEqual({ a: 1, label: "y" });
    expect(seen[1]).not.toBe(seen[0]);
  });

  it("returns the same selection on repeated reads of one snapshot and warns about nothing in StrictMode", () => {
    const store = snapshotStore({ a: 1, b: 1, label: "x" });
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      function Reader() {
        const picked = useSelectedSnapshot(store.source, useShallow((snap: Snap) => [snap.a, snap.b]));
        return <span>{picked.join(",")}</span>;
      }
      mount(<StrictMode><Reader /></StrictMode>);
      act(() => store.emit({ label: "z" }));
      act(() => store.emit({ a: 2 }));
      expect(container?.textContent).toBe("2,1");
      expect(errors).not.toHaveBeenCalled();
    } finally {
      errors.mockRestore();
    }
  });

  it("re-selects when the selector changes with a prop", () => {
    const store = snapshotStore({ a: 1, b: 7, label: "x" });
    function Reader({ field }: { readonly field: "a" | "b" }) {
      return <span>{useSelectedSnapshot(store.source, (snap) => snap[field])}</span>;
    }
    mount(<Reader field="a" />);
    expect(container?.textContent).toBe("1");
    act(() => root?.render(<Reader field="b" />));
    expect(container?.textContent).toBe("7");
  });

  it("sees a change emitted after render and before it subscribed", () => {
    const store = snapshotStore({ a: 1, b: 1, label: "x" });
    function Reader() {
      return <span>{useSelectedSnapshot(store.source, (snap) => snap.a)}</span>;
    }
    function EmitBeforeSubscribe() {
      useLayoutEffect(() => {
        store.emit({ a: 3 });
      }, []);
      return null;
    }
    mount(<><Reader /><EmitBeforeSubscribe /></>);
    expect(container?.textContent).toBe("3");
  });

  it("reads without subscribing when told not to", () => {
    const store = snapshotStore({ a: 1, b: 1, label: "x" });
    function Reader() {
      return <span>{useSelectedSnapshot(store.source, (snap) => snap.a, false)}</span>;
    }
    mount(<Reader />);
    expect(store.listeners.size).toBe(0);
    expect(container?.textContent).toBe("1");
  });
});
