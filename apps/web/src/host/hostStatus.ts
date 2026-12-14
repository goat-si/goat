// Web reads the same owner validation used by the outbox immediately before dispatch.
export { HostStatusFeed, readyPoolOwner, type HostStatus, type HostStatusEvent } from "@goat2/client";
export type { ExpectedPoolOwner as PoolFence, PoolOwner } from "@goat2/contracts-rs";
