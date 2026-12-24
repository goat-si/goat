// Lazy English catalog group "cloudAgents" (../coreCatalog.ts): the strings of src/cloud-agents. Every module there that names one of
// these keys imports this file, so they load with the first cloud surface and never with the entry.
import { registerWebStrings } from "../index.ts";
import ns_cloudAgents from "../translations/en/cloudAgents.json";

registerWebStrings({ ...ns_cloudAgents });
