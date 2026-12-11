import type { KeybindingCommand } from "@goat2/contracts";
import { useGT, useMessages } from "gt-react";
import { extraKeybindingLabel } from "../../seam/goat2/keybindingExtraLabels";
import { commandLabel, scriptKeybindingName } from "./KeybindingsSettings.logic";

export function useKeybindingDisplayLabel() {
  const gt = useGT();
  const m = useMessages();
  return (command: KeybindingCommand) => {
    const localizedExtra = extraKeybindingLabel(command);
    if (localizedExtra !== undefined) return localizedExtra;
    if (command.startsWith("script.")) {
      return gt("Run Script: {name}", { name: scriptKeybindingName(command) });
    }
    if (command.startsWith("thread.jump.")) {
      return gt("Thread: Jump: {number}", { number: command.slice("thread.jump.".length) });
    }
    if (command.startsWith("bot.jump.")) {
      return gt("Bot: Jump: {number}", { number: command.slice("bot.jump.".length) });
    }
    if (command.startsWith("modelPicker.jump.")) {
      return gt("Model Picker: Jump: {number}", {
        number: command.slice("modelPicker.jump.".length),
      });
    }
    return m(commandLabel(command));
  };
}
