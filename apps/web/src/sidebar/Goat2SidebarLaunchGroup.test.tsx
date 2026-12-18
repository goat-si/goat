import { expect, it } from "vitest";
import { launchDotLegend, type LaunchDotState } from "./Goat2SidebarLaunchGroup.tsx";

it("reuses dot counts for the same immutable child summary", () => {
  let readAllowed = true;
  const states = new Proxy<LaunchDotState[]>(["working", "finished", "finished"], {
    get(target, key, receiver) {
      if (!readAllowed && typeof key === "string" && /^\d+$/.test(key)) throw new Error("rescanned dots");
      return Reflect.get(target, key, receiver);
    },
  });
  const first = launchDotLegend(states);
  readAllowed = false;
  expect(launchDotLegend(states)).toBe(first);
});
