// A page scoped to another machine runs on a proxy of the window's client (machineScopedClient, remoteBotsClient).
// Anything kept per host session asks here for the client behind the proxy, so it is not lost with the page's scope.
import type { HostClient } from "./client.ts";

const bases = new WeakMap<object, HostClient>();

export function scopedFrom(base: HostClient, scoped: HostClient): HostClient {
  bases.set(scoped, baseClient(base));
  return scoped;
}

export function baseClient(client: HostClient): HostClient {
  return bases.get(client) ?? client;
}
