import { expect, it, vi } from "vite-plus/test";

import { EnvironmentId, ProviderInstanceId } from "@goat2/contracts";

import { goatBotModelPillMenu } from "./goatBotModelPillMenu";

const main = {
  label: "gpt-6-luna",
  accessibilityLabel: "GOAT Bot model: gpt-6-luna",
  provider: null,
  next: null,
  items: [],
  disabled: false,
  saving: false,
  select: vi.fn(),
  selectSelection: vi.fn(),
  environmentId: EnvironmentId.make("env"),
  selection: { instanceId: ProviderInstanceId.make("codex"), model: "luna" },
};

it("never offers the main bot's model in a member's chat whose own model is not known yet", () => {
  // A member on a server whose config has not loaded has no menu of its own; choosing from the
  // main bot's menu there would change the main bot's model.
  expect(goatBotModelPillMenu(null, main, true)).toBeNull();
  expect(goatBotModelPillMenu(null, main, false)).toMatchObject({
    label: "gpt-6-luna",
    opens: true,
  });
});

it("names the main bot's next model in a member chat on the main bot's model", () => {
  const mainNext = {
    selection: { instanceId: ProviderInstanceId.make("claudeAgent"), model: "sonnet" },
    providerLabel: "Claude",
  };
  const member = {
    label: "Sonnet",
    accessibilityLabel: "Scout model: Sonnet (same as GOAT Bot)",
    provider: null,
    title: "Scout's model",
    canChange: true,
    saving: false,
    items: [],
    select: vi.fn(),
    selectSelection: vi.fn(),
    environmentId: EnvironmentId.make("env"),
    selection: null,
    followsMain: true,
    next: null,
  };
  expect(goatBotModelPillMenu(member, { ...main, next: mainNext }, true)?.next).toEqual(mainNext);
  const own = {
    selection: { instanceId: ProviderInstanceId.make("codex"), model: "astra" },
    providerLabel: "Codex",
  };
  expect(
    goatBotModelPillMenu(
      { ...member, followsMain: false, next: own },
      { ...main, next: mainNext },
      true,
    )?.next,
  ).toEqual(own);
});
