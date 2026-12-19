import { describe, expect, it } from "@effect/vitest";
import { WS_METHODS } from "@goat2/contracts";
import { isGoat2PhoneLocalOnlyRpcMethod } from "./phonePolicy.ts";

describe("phone branch policy", () => {
  it("allows scoped branch creation and checkout while keeping worktree creation local", () => {
    expect(isGoat2PhoneLocalOnlyRpcMethod(WS_METHODS.vcsCreateRef)).toBe(false);
    expect(isGoat2PhoneLocalOnlyRpcMethod(WS_METHODS.vcsSwitchRef)).toBe(false);
    expect(isGoat2PhoneLocalOnlyRpcMethod(WS_METHODS.vcsCreateWorktree)).toBe(true);
  });
});

it("keeps app event commands local to the desktop", () => {
  for (const method of [
    WS_METHODS.scheduledTasksListAppEventCatalog,
    WS_METHODS.scheduledTasksListAppEventAttempts,
    WS_METHODS.scheduledTasksTestAppEvent,
  ]) {
    expect(isGoat2PhoneLocalOnlyRpcMethod(method)).toBe(true);
  }
});
