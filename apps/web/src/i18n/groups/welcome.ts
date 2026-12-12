// Lazy English catalog group "welcome" (P14-4b, ../coreCatalog.ts): the first run welcome's strings and the model
// defaults it explains. Importing this module registers them for t(); catalogGroups.test.ts proves every module that
// names one of these keys loads only after it.
import { registerWebStrings } from "../index.ts";
import ns_welcome from "../translations/en/welcome.json";

registerWebStrings({ ...ns_welcome });
