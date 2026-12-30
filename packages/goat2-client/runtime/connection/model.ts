import { EnvironmentId } from "@goat2/contracts";
import * as Schema from "effect/Schema";

const ConnectionTargetBase = {
  environmentId: EnvironmentId,
  label: Schema.String,
};

export class PrimaryConnectionTarget extends Schema.TaggedClass<PrimaryConnectionTarget>()(
  "PrimaryConnectionTarget",
  {
    ...ConnectionTargetBase,
    httpBaseUrl: Schema.String,
    wsBaseUrl: Schema.String,
  },
) {}

export class BearerConnectionTarget extends Schema.TaggedClass<BearerConnectionTarget>()(
  "BearerConnectionTarget",
  {
    ...ConnectionTargetBase,
    connectionId: Schema.String,
  },
) {}

export class RelayConnectionTarget extends Schema.TaggedClass<RelayConnectionTarget>()(
  "RelayConnectionTarget",
  {
    ...ConnectionTargetBase,
  },
) {}

export class SshConnectionTarget extends Schema.TaggedClass<SshConnectionTarget>()(
  "SshConnectionTarget",
  {
    ...ConnectionTargetBase,
    connectionId: Schema.String,
  },
) {}

export class HubProxyConnectionTarget extends Schema.TaggedClass<HubProxyConnectionTarget>()(
  "HubProxyConnectionTarget",
  { ...ConnectionTargetBase, connectionId: Schema.String },
) {}

export class Goat2PenConnectionTarget extends Schema.TaggedClass<Goat2PenConnectionTarget>()(
  "Goat2PenConnectionTarget",
  {
    ...ConnectionTargetBase,
    connectionId: Schema.String,
    nodeId: Schema.String,
    noisePub: Schema.String,
    relays: Schema.Array(Schema.String),
    /** A pairing QR v2's direct addresses (CONTRACT v1.7); absent for a machine paired from a v1 QR. */
    direct: Schema.optionalKey(Schema.Array(Schema.String)),
    phoneKeyRef: Schema.String,
  },
) {}

export const ConnectionTarget = Schema.Union([
  PrimaryConnectionTarget,
  BearerConnectionTarget,
  RelayConnectionTarget,
  SshConnectionTarget,
  HubProxyConnectionTarget,
  Goat2PenConnectionTarget,
]);
export type ConnectionTarget = typeof ConnectionTarget.Type;
