// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { Cause, Option } from "effect";
import { AsyncResult, Atom } from "effect/reactivity";
import { expect, it } from "vitest";
import { useEnvironmentQuery } from "./query";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it("keeps previous success on transient failure only and accepts a live empty list", () => {
  const previousSuccess = Option.some(AsyncResult.success(["prior"], { timestamp: 123 }));
  const failed = (tag: string) => AsyncResult.failure(Cause.fail({ _tag: tag }), { previousSuccess });
  const host = document.createElement("div");
  const root = createRoot(host);
  function Probe({ result }: { result: AsyncResult.AsyncResult<string[], { _tag: string }> | null }) {
    const view = useEnvironmentQuery(result && Atom.make(result));
    return <span>{JSON.stringify([view.data, view.dataUpdatedAt])}</span>;
  }
  const render = (result: AsyncResult.AsyncResult<string[], { _tag: string }> | null) => {
    act(() => root.render(<Probe result={result} />));
    return host.textContent;
  };
  try {
    expect(render(failed("Disconnected"))).toBe('[["prior"],123]');
    expect(render(null)).toBe("[null,0]");
    expect(render(AsyncResult.success<string[]>([], { timestamp: 456 }))).toBe("[[],456]");
    expect(render(failed("EnvironmentAuthorizationError"))).toBe("[null,0]");
    expect(render(failed("Disconnected"))).toBe("[null,0]");
  } finally {
    act(() => root.unmount());
  }
});
