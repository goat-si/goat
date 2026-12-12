// Lazy English catalog group "stage" (Part 15 P15-4, ../coreCatalog.ts): Stage Mode's strings. Only the stage chunk
// (preview-sessions/StageModeHost.tsx) imports this module, so they are not part of the entry; the header toggle and the
// palette entry use the core stage.json keys.
import { registerWebStrings } from "../index.ts";
import ns_stageMode from "../translations/en/stageMode.json";

registerWebStrings({ ...ns_stageMode });
