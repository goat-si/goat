// Import from stage controls and the palette to keep Stage Mode strings out of the entry bundle.
import { registerWebStrings } from "../index.ts";
import ns_stage from "../translations/en/stage.json";

registerWebStrings({ ...ns_stage });
