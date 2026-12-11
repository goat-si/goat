// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { MessageId } from "@goat2/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

vi.mock("./atom-registry", async () => {
  const { AtomRegistry } = await import("effect/reactivity");
  return { appAtomRegistry: AtomRegistry.make() };
});

import { appAtomRegistry } from "./atom-registry";
import { setQueuedMessageWaitReason, useQueuedMessageWaitReason } from "./threadOutboxWaitReasons";

it("renders only the pending row whose wait reason changed, never a draft row", () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const renders: Record<string, number> = {};
  const reasons: Record<string, unknown> = {};
  // A Threads list row: pending tasks read their message's reason, drafts pass no message id.
  function Row(props: { readonly id: string }) {
    const reason = useQueuedMessageWaitReason(props.id === "draft" ? undefined : MessageId.make(props.id));
    renders[props.id] = (renders[props.id] ?? 0) + 1;
    reasons[props.id] = reason;
    return null;
  }
  const root = createRoot(document.createElement("div"));
  act(() =>
    root.render(
      <RegistryContext.Provider value={appAtomRegistry}>
        <Row id="first" />
        <Row id="second" />
        <Row id="draft" />
      </RegistryContext.Provider>,
    ),
  );
  expect(renders).toEqual({ first: 1, second: 1, draft: 1 });

  act(() => setQueuedMessageWaitReason(MessageId.make("first"), "Waiting for the turn to finish"));
  expect(reasons.first).toBe("Waiting for the turn to finish");
  expect(renders).toEqual({ first: 2, second: 1, draft: 1 });

  act(() => setQueuedMessageWaitReason(MessageId.make("second"), "Plan mode is not enabled"));
  act(() => setQueuedMessageWaitReason(MessageId.make("first"), null));
  expect(reasons).toEqual({ first: undefined, second: "Plan mode is not enabled", draft: undefined });
  expect(renders).toEqual({ first: 3, second: 2, draft: 1 });
  act(() => root.unmount());
});
