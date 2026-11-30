import type { ThreadCard } from "@goat2/contracts-rs";

/** Per-wire state shared by method handlers of one GOAT 2 session (keyed by the wire, dropped with it). */
const engines = new WeakMap<object, Map<string, ThreadCard["engine"]["modelSelection"]>>();
/** Each thread's current model as the cards stream last said (shellMethod writes, commandMethod reads). */
export function threadModels(wire: object): Map<string, ThreadCard["engine"]["modelSelection"]> {
  let map = engines.get(wire);
  if (!map) { map = new Map(); engines.set(wire, map); }
  return map;
}
