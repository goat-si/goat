// Lazy English catalog group "help" (P14-4b, ../coreCatalog.ts): the Help and Report a problem dialogs' strings and the
// global instructions card's. Importing this module registers them for t(); catalogGroups.test.ts proves every module
// that names one of these keys loads only after it.
import { registerWebStrings } from "../index.ts";
import ns_help from "../translations/en/help.json";

registerWebStrings({ ...ns_help });
