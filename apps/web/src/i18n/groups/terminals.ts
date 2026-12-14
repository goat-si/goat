// Lazy English catalog group "terminals" (lane T2, ../coreCatalog.ts): the Terminals workspace's strings. Only the
// lazy Terminals mode (apps/web/src/terminals) imports it, so none of its English is part of the entry.
import { registerWebStrings } from "../index.ts";
import ns_terminals from "../translations/en/terminals.json";

registerWebStrings({ ...ns_terminals });
