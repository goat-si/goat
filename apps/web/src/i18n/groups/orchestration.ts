// Lazy English catalog group "orchestration" (P15-6, ../coreCatalog.ts): the sidebar's thread group sections, their row
// menu and the Live Orchestration Board. Importing this module registers them for t(); catalogGroups.test.ts proves every
// module that names one of these keys loads only after it.
import { registerWebStrings } from "../index.ts";
import ns_orchestration from "../translations/en/orchestration.json";

registerWebStrings({ ...ns_orchestration });
