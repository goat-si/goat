import { describe, expect, it } from "vitest";
import { attributeAnonymousRejection, type AnonymousRejectionContext } from "./rejectionAttribution.ts";

const empty: AnonymousRejectionContext = {
  code: "bad_frame",
  message: "",
  pendingCount: 0,
  clientSettings: new Map(),
  usageSubscribed: false,
  usageQueries: 0,
  appearance: new Set(),
  fleetUpdates: new Map(),
  forwardReads: new Set(),
};
const ctx = (patch: Partial<AnonymousRejectionContext>): AnonymousRejectionContext => ({ ...empty, ...patch });

describe("attributeAnonymousRejection", () => {
  it("leaves other error codes and an idle client to the rest of the dispatcher", () => {
    expect(attributeAnonymousRejection(ctx({ code: "internal", forwardReads: new Set(["a"]) }))).toEqual({ kind: "none" });
    expect(attributeAnonymousRejection(empty)).toEqual({ kind: "none" });
  });

  it("ties a client settings request to the command the refusal names", () => {
    const clientSettings = new Map([["a", "client_settings_get"], ["b", "client_settings_update"]]);
    expect(attributeAnonymousRejection(ctx({ code: "unknown_frame", message: "not a valid client_settings_update frame", pendingCount: 2, clientSettings }))).toEqual({ kind: "clientSettings", reqId: "b" });
  });

  it("takes the sole pending client settings request for a refusal naming nothing", () => {
    const clientSettings = new Map([["a", "client_settings_get"]]);
    expect(attributeAnonymousRejection(ctx({ message: "bad", pendingCount: 1, clientSettings }))).toEqual({ kind: "clientSettings", reqId: "a" });
  });

  it("drops a refusal naming nothing while requests overlap", () => {
    const clientSettings = new Map([["a", "client_settings_get"]]);
    expect(attributeAnonymousRejection(ctx({ message: "bad", pendingCount: 2, clientSettings, forwardReads: new Set(["f"]) }))).toEqual({ kind: "drop" });
  });

  it("passes a refusal naming another command on past client settings", () => {
    const clientSettings = new Map([["a", "client_settings_get"]]);
    const step = attributeAnonymousRejection(ctx({ message: "unknown variant `read_appearance`", pendingCount: 2, clientSettings, appearance: new Set(["p"]) }));
    expect(step).toEqual({ kind: "unsupported", group: "appearance", reqIds: ["p"] });
  });

  it("ends the usage subscription when the refusal names subscribe_usage", () => {
    expect(attributeAnonymousRejection(ctx({ message: "unknown variant `subscribe_usage`", usageSubscribed: true }))).toEqual({ kind: "usageSubscription" });
  });

  it("answers usage queries for a refusal naming query_usage, or when nothing else waits", () => {
    expect(attributeAnonymousRejection(ctx({ message: "query_usage", usageQueries: 1, appearance: new Set(["p"]) }))).toEqual({ kind: "usageQueries" });
    expect(attributeAnonymousRejection(ctx({ message: "x", usageQueries: 2 }))).toEqual({ kind: "usageQueries" });
    expect(attributeAnonymousRejection(ctx({ message: "x", usageQueries: 2, appearance: new Set(["p"]) }))).toEqual({ kind: "unsupported", group: "appearance", reqIds: ["p"] });
  });

  it("needs a named appearance command while client settings requests wait", () => {
    const clientSettings = new Map([["a", "client_settings_get"]]);
    expect(attributeAnonymousRejection(ctx({ message: "unknown variant `other`", pendingCount: 3, clientSettings, appearance: new Set(["p"]) }))).toEqual({ kind: "none" });
  });

  it("matches fleet updates by the command named, or takes all when no forwarded read waits", () => {
    const fleetUpdates = new Map([["u1", "fleet_update_check"], ["u2", "opencodex_sync"]]);
    expect(attributeAnonymousRejection(ctx({ message: "Unknown variant OPENCODEX_SYNC", fleetUpdates, forwardReads: new Set(["f"]) }))).toEqual({ kind: "unsupported", group: "fleetUpdates", reqIds: ["u2"] });
    expect(attributeAnonymousRejection(ctx({ message: "x", fleetUpdates }))).toEqual({ kind: "unsupported", group: "fleetUpdates", reqIds: ["u1", "u2"] });
    expect(attributeAnonymousRejection(ctx({ message: "x", fleetUpdates, forwardReads: new Set(["f"]) }))).toEqual({ kind: "unsupported", group: "forwardReads", reqIds: ["f"] });
  });

  it("leaves fleet updates and forwarded reads alone on unknown_frame", () => {
    expect(attributeAnonymousRejection(ctx({ code: "unknown_frame", message: "x", fleetUpdates: new Map([["u", "fleet_update_check"]]), forwardReads: new Set(["f"]) }))).toEqual({ kind: "none" });
  });

  it("still answers usage and appearance on unknown_frame", () => {
    expect(attributeAnonymousRejection(ctx({ code: "unknown_frame", message: "subscribe_usage", usageSubscribed: true }))).toEqual({ kind: "usageSubscription" });
    expect(attributeAnonymousRejection(ctx({ code: "unknown_frame", message: "x", usageQueries: 1 }))).toEqual({ kind: "usageQueries" });
    expect(attributeAnonymousRejection(ctx({ code: "unknown_frame", message: "x", appearance: new Set(["p"]) }))).toEqual({ kind: "unsupported", group: "appearance", reqIds: ["p"] });
  });

  it("needs a named forwarded read while client settings requests wait", () => {
    const clientSettings = new Map([["a", "client_settings_get"]]);
    const forwardReads = new Set(["f"]);
    expect(attributeAnonymousRejection(ctx({ message: "not a valid list_desktop_apps frame", pendingCount: 2, clientSettings, forwardReads }))).toEqual({ kind: "unsupported", group: "forwardReads", reqIds: ["f"] });
    expect(attributeAnonymousRejection(ctx({ message: "not a valid other frame", pendingCount: 2, clientSettings, forwardReads }))).toEqual({ kind: "none" });
  });
});
