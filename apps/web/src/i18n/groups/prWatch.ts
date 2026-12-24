// Lazy English catalog group "prWatch" (../coreCatalog.ts): the strings of a pull request watch's row in the timeline
// (components/chat/PrWatchEventRow.tsx, their only user), so they load with the timeline and never with the entry.
import { registerWebStrings } from "../index.ts";
import ns_prWatch from "../translations/en/prWatch.json";

registerWebStrings({ ...ns_prWatch });
