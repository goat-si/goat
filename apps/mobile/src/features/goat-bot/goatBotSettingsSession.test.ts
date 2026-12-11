import { EnvironmentId, ProviderInstanceId } from "@goat2/contracts";
import { createModelCapabilities } from "@goat2/shared/model";
import { expect, it, vi } from "vite-plus/test";

import { createGoatBotSettingsSession } from "./goatBotSettingsSession";

it("connects the sheet's effort and model controls to the bot selection", () => {
  const save = vi.fn();
  const inherit = vi.fn();
  const changeMode = vi.fn();
  const selection = { instanceId: ProviderInstanceId.make("codex"), model: "luna" };
  const option = {
    key: "codex:luna", label: "Luna", subtitle: "", providerKey: "codex", providerLabel: "Codex",
    providerDriver: "codex", isDefault: true, isLegacy: false, selection,
    capabilities: createModelCapabilities({ optionDescriptors: [{ id: "reasoningEffort", label: "Effort", type: "select", options: [{ id: "high", label: "High" }, { id: "low", label: "Low" }] }] }),
  } as const;
  const session = createGoatBotSettingsSession({ ownerId: "bot", environmentId: EnvironmentId.make("env"), selection, options: [option], runtimeMode: "full-access", onUpdateRuntimeMode: changeMode, prompt: "", onPromptChange: vi.fn(), select: save, inheritedModelChoice: { label: "Same as GOAT Bot", selected: false, select: inherit } });
  expect(session.optionDescriptors.map((d) => d.id)).toContain("reasoningEffort");
  session.onUpdateRuntimeMode?.("approval-required");
  expect(changeMode).toHaveBeenCalledWith("approval-required");
  session.onUpdateOptionSelections([{ id: "reasoningEffort", value: "high" }]);
  expect(save).toHaveBeenCalledWith({ ...selection, options: [{ id: "reasoningEffort", value: "high" }] });
  const other = { ...option, selection: { instanceId: selection.instanceId, model: "astra" } };
  session.onSelectModel(other);
  expect(save).toHaveBeenLastCalledWith(other.selection);
  session.inheritedModelChoice?.select();
  expect(inherit).toHaveBeenCalledOnce();
});
