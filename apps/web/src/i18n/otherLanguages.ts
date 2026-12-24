// Loads with the first catalog that is not English (index.ts): see englishReaders.ts.
import { deviceErrorKey } from "../device/deviceErrorReader.ts";
import { readFixedMessage } from "../settings/fixedMessageReader.ts";
import { readComputerUseNote, readComputerUseSummary, readComputerUseTarget } from "../timeline/computerUseTextReader.ts";
import { registerEnglishReaders } from "./englishReaders.ts";
import { readGoatStep } from "./goatStepReader.ts";
import { readWorkLabel } from "./workLabelReader.ts";

registerEnglishReaders({
  workLabel: readWorkLabel,
  goatStep: readGoatStep,
  computerUseSummary: readComputerUseSummary,
  computerUseTarget: readComputerUseTarget,
  computerUseNote: readComputerUseNote,
  fixedMessage: readFixedMessage,
  deviceErrorKey,
});
