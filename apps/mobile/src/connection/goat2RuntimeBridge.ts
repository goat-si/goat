// The one place the phone reaches into the GOAT 2 session runtime (@goat2/client-runtime/goat2/*).
//
// Everything else the phone reads of the GOAT 2 client (method names, request and result shapes, folds, capability
// flags, the phone_hello read) comes from @goat2/client. What stays here is Effect runtime glue that cannot live in
// that package, which imports nothing beyond @goat2/contracts-rs (ratchet goat2-client-impure-imports):
// - Goat2MachineIdentity: the Effect service the phone provides to the session layer (platform.ts, goat2Session.ts).
// - Goat2MemoryClient, Goat2HistorySearchClient: the session's goat2.memory.* and goat2.history.search methods as
//   Effect-returning calls, so the screens keep the typed wire errors (Goat2CommandError and its reason).
// - searchGoat2Memory: the session's memory_search command, which the Memory screen test drives end to end.
export { Goat2MachineIdentity } from "@goat2/client-runtime/goat2/machine-identity";
export { searchGoat2Memory, type Goat2MemoryClient, type Goat2SessionClient } from "@goat2/client-runtime/goat2/memory";
export type { Goat2HistorySearchClient } from "@goat2/client-runtime/goat2/history-search";
