// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import * as Cause from "effect/Cause";
import * as Option from "effect/Option";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vite-plus/test";
import { useEnvironmentQuery } from "./query";

it("retains previous data through a network error but hides it on a denied read", async () => {
  const registry = AtomRegistry.make();
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const previousSuccess = Option.some(AsyncResult.success("private"));
  const result = Atom.make(
    AsyncResult.failure(Cause.fail({ _tag: "ConnectionTransientError" }), { previousSuccess }),
  );
  const host = document.createElement("div");
  const root = createRoot(host);
  function View() {
    return <span>{useEnvironmentQuery(result).data}</span>;
  }
  await act(async () =>
    root.render(
      <RegistryContext value={registry}>
        <View />
      </RegistryContext>,
    ),
  );
  try {
    expect(host.textContent).toBe("private");
    await act(async () =>
      registry.set(
        result,
        AsyncResult.failure(Cause.fail({ _tag: "EnvironmentAuthorizationError" }), {
          previousSuccess,
        }),
      ),
    );
    expect(host.textContent).toBe("");
    await act(async () =>
      registry.set(
        result,
        AsyncResult.failure(
          Cause.fail({
            _tag: "PullRequestOperationError",
            cause: { code: "permission_denied" },
          }),
          { previousSuccess },
        ),
      ),
    );
    expect(host.textContent).toBe("");
    await act(async () => registry.set(result, AsyncResult.failure(Cause.fail({
      _tag: "PullRequestUnavailableError", reason: "cli-unauthenticated",
    }), { previousSuccess })));
    expect(host.textContent).toBe("");
  } finally {
    act(() => root.unmount());
    registry.dispose();
  }
});
