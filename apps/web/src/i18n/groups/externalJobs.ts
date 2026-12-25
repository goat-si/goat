// Lazy English catalog group "externalJobs" (../coreCatalog.ts): the strings of src/external-jobs. Every module there that names one of
// these keys imports this file, so they load with the thread sidebar and never with the entry.
import { registerWebStrings } from "../index.ts";
import ns_externalJobs from "../translations/en/externalJobs.json";

registerWebStrings({ ...ns_externalJobs });
