import { assert, it } from "@effect/vitest";
import {
  DEFAULT_SERVER_SETTINGS,
  ProjectId,
  ProviderDriverKind,
  ServerProvider,
} from "@goat/contracts";
import * as Schema from "effect/Schema";
import { roomProviders } from "./roomProviders.ts";

const decodeProvider = Schema.decodeSync(ServerProvider);

it("suggests only project-enabled accounts with a usable model and honors their defaults", () => {
  const project = ProjectId.make("p");
  const snapshot = (id: string, displayName: string) =>
    decodeProvider({
      instanceId: id,
      driver: "codex",
      displayName,
      enabled: true,
      installed: true,
      status: "ready",
      auth: { status: "authenticated" },
      version: "1",
      checkedAt: "2026-04-10T00:00:00.000Z",
      models: ["hidden", "general", "review"].map((slug) => ({
        slug,
        name: slug,
        isCustom: false,
        isDefault: slug === "hidden",
        capabilities: null,
      })),
    });
  const work = snapshot("work", "Work account"),
    personal = snapshot("codex", "Personal account");
  const off = snapshot("off", "Disabled");
  const result = roomProviders(
    project,
    null,
    {
      ...DEFAULT_SERVER_SETTINGS,
      defaultModelSelection: { instanceId: personal.instanceId, model: "review" },
      providerInstances: {
        [work.instanceId]: { driver: work.driver, enabled: true },
        [off.instanceId]: { driver: off.driver, enabled: true },
      },
      providerModelPreferences: { [work.instanceId]: { hiddenModels: ["hidden"], modelOrder: [] } },
      projectSettingsOverrides: {
        [project]: { providerInstances: { [off.instanceId]: { enabled: false } } },
      },
    },
    [
      snapshot("devReplay", "Ready replay account"),
      work,
      personal,
      off,
      { ...work, installed: false },
    ],
  );
  const [acp] = roomProviders(
    project,
    null,
    {
      ...DEFAULT_SERVER_SETTINGS,
      defaultModelSelection: { instanceId: personal.instanceId, model: "review" },
    },
    [{ ...personal, driver: ProviderDriverKind.make("acpRegistry") }],
  );
  assert.equal(acp?.selectionSource, "client");
  assert.equal(acp?.modelSelection.model, "hidden");
  assert.deepEqual(
    result.map((p) => [p.handle, p.label, p.modelSelection.model, p.selectionSource]),
    [
      ["work", "Work account", "general", "manual"],
      ["codex", "Personal account", "review", "project"],
    ],
  );
});
