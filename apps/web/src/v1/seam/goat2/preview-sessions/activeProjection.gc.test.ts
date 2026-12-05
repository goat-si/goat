import { expect, it } from "vitest";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";
import { emptyState } from "../../../../host/store.ts";
import { publishCardRevision } from "../../../../host/cardRevisions.ts";
import { thread_card__example } from "../../../../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { createActiveProjection } from "./useComputerUseSessions.ts";

it("does not retain the preceding card map or projection result", async () => {
  setFlagsFromString("--expose_gc");
  const collect = runInNewContext("gc") as () => void;
  function setup() {
    const project = createActiveProjection();
    let state = emptyState();
    state.cards.t = { ...thread_card__example, id: "t", activeRunId: "r", archivedAt: null, fenced: null, machine: null } as never;
    const history: { snapshot: WeakRef<object>; cards: WeakRef<object>; result: WeakRef<object> }[] = [];
    for (let i = 0; i < 30; i++) {
      const cards = { ...state.cards, t: { ...state.cards.t, title: String(i) } } as typeof state.cards;
      publishCardRevision(state.cards, cards, new Set(["t"]));
      state = { ...state, cards };
      const snapshot = { state };
      history.push({ snapshot: new WeakRef(snapshot), cards: new WeakRef(cards), result: new WeakRef(project(snapshot)) });
    }
    return { history, project };
  }
  const { history, project } = setup();
  for (let i = 0; i < 4; i++) {
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
    collect();
  }
  expect(history.slice(0, 25).filter((entry) => entry.cards.deref() || entry.result.deref() || entry.snapshot.deref())).toHaveLength(0);
  expect(project).toBeTypeOf("function");
});
