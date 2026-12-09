// @vitest-environment jsdom
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { transformSync } from "oxc-transform-react";
import { afterEach, describe, expect, it } from "vitest";
import { useRenderPhase } from "./renderPhase.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const here = NodePath.dirname(fileURLToPath(import.meta.url));

describe("useRenderPhase", () => {
  // The helper works only while React Compiler leaves it as written: compiled, it would cache run() on the closure.
  it("stays uncompiled under the compiler settings the app ships", () => {
    const file = NodePath.join(here, "renderPhase.ts");
    const out = transformSync(file, NodeFS.readFileSync(file, "utf8"), { jsx: { runtime: "automatic" }, reactCompiler: { reportDiagnostics: true } });
    expect(out.errors).toEqual([]);
    expect(out.code).not.toContain("react/compiler-runtime");
    expect(out.code).toMatch(/function useRenderPhase\(run\) \{\s*return run\(\);\s*\}/u);
  });

  it("relies on the compiler's default compilation mode, which the app keeps", () => {
    const config = NodeFS.readFileSync(NodePath.join(here, "../../vite.config.ts"), "utf8");
    expect(config).toContain("react({ compiler: true })");
    // "all" would compile useRenderPhase itself; revisit renderPhase.ts before changing the mode.
    expect(config).not.toMatch(/compilationMode/u);
  });
});

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  if (root) act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
});

const outside = { value: "first" };

// Under the unit-compiled project this component is compiled: the label below derives from a read React does not
// track, and must still follow it on a render that changes nothing React knows about.
function OutsideLabel({ prefix }: { prefix: string }) {
  const [, setTick] = useState(0);
  const value = useRenderPhase(() => outside.value);
  const label = [prefix, value].join(":");
  return <button type="button" onClick={() => setTick((tick) => tick + 1)}>{label}</button>;
}

describe("useRenderPhase in a component", () => {
  it("reads state outside React on every render", () => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    act(() => root?.render(<OutsideLabel prefix="p" />));
    expect(container.textContent).toBe("p:first");
    outside.value = "second";
    act(() => container?.querySelector("button")?.click());
    expect(container.textContent).toBe("p:second");
  });
});
