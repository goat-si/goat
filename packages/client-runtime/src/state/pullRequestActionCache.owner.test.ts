import { expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { actionPatchedQuery, actionReplyPatches } from "./pullRequestActionCache.ts";

it.effect("ignores a retired reader when the new owner edits a shared PR", () => Effect.gen(function* () {
  const registry = AtomRegistry.make();
  const id = EnvironmentId.make("a");
  let source = Atom.make(AsyncResult.success(["shared", "private"]));
  let patched = false;
  const reader = actionPatchedQuery(() => source, {
    label: "test.owner",
    concerns: () => true,
    patch: () => {
      patched = true;
      return ["private"];
    },
  });
  const first = reader({ environmentId: id, input: {} });
  const unmount = registry.mount(first);
  try {
    const patch = actionReplyPatches.get(first);
    expect(patch).toBeDefined();
    source = Atom.make(AsyncResult.success(["shared"]));
    yield* patch!.apply(registry, id, {} as never, {} as never, new Set());
    expect(patched).toBe(false);
  } finally {
    unmount();
    registry.dispose();
  }
}));
