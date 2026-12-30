import { describe, expect, it } from "vite-plus/test";
import * as Schema from "effect/Schema";

import {
  HubNode,
  HubNodeAddedBy,
  HubNodeRoute,
  HubNodeRouteTarget,
  HubNodesImportInput,
  HubNodesSnapshot,
} from "./hubNodes.ts";

const decodeNode = Schema.decodeUnknownExit(HubNode);
const decodeTarget = Schema.decodeUnknownSync(HubNodeRouteTarget);
const encodeTarget = Schema.encodeSync(HubNodeRouteTarget);
const decodeImport = Schema.decodeUnknownExit(HubNodesImportInput);
const decodeSnapshot = Schema.decodeUnknownSync(HubNodesSnapshot);
const { pen: _pen, ...olderRouteFields } = HubNodeRoute.fields;
const decodeOlderRoute = Schema.decodeUnknownSync(Schema.Struct(olderRouteFields));
const decodeOlderAddedBy = Schema.decodeUnknownSync(
  Schema.Struct({ kind: Schema.Literals(["user", "agent", "import"]), at: Schema.String }),
);
const decodeAddedBy = Schema.decodeUnknownExit(HubNodeAddedBy);
const decodeRoute = Schema.decodeUnknownSync(HubNodeRoute);

const route = {
  routeId: "ssh:epyc",
  source: "registered",
  target: { kind: "ssh", alias: "epyc", hostname: null, username: null, port: null },
  status: "unknown",
  checkedAt: null,
  lastSeenAt: null,
  lastError: null,
};

describe("HubNode security, bounds, and wire compatibility", () => {
  it("keeps Pen bindings backward-compatible, rejects malformed bindings, and strips tokens from linked targets", () => {
    const pen = { meshId: "m".repeat(26), nodeId: "a".repeat(26), noisePub: "A".repeat(43) };
    const addedBy = { kind: "import", at: "2026-11-13T00:00:00.000Z", pen };
    expect(decodeOlderAddedBy(addedBy)).toEqual({ kind: "import", at: addedBy.at });
    expect(decodeOlderRoute({ ...route, pen })).toEqual(route);
    expect(decodeRoute({ ...route, pen }).pen).toEqual(pen);
    for (const bad of [{ ...pen, nodeId: "short" }, { ...pen, noisePub: "x" }, { meshId: pen.meshId }])
      expect(decodeAddedBy({ ...addedBy, pen: bad })._tag).toBe("Failure");

    const decoded = decodeTarget({
      kind: "linked",
      name: "studio",
      baseUrl: "https://studio.example.ts.net",
      access: "full-access",
      expiresAt: "2026-11-18T00:00:00.000Z",
      token: "must-not-survive",
    });
    expect(decoded).not.toHaveProperty("token");
    expect(encodeTarget(decoded)).not.toHaveProperty("token");
  });

  it("drops unknown future routes/notices in snapshots and caps desktop-catalog import profiles at 500", () => {
    const node = (routes: ReadonlyArray<unknown>) => ({
      nodeId: "env-1",
      environmentId: "env-1",
      label: "epyc",
      kind: "ssh",
      status: "unknown",
      lastSeenAt: null,
      addedBy: null,
      routes,
    });
    expect(decodeNode(node([]))._tag).toBe("Failure");
    const futureRoute = { ...route, routeId: "relay:x", target: { kind: "relay", id: "x" } };
    const decoded = decodeSnapshot({
      hubEnvironmentId: "env-hub",
      nodes: [node([route]), node([route, futureRoute])],
      notices: [
        { id: "desktop-import-locked", at: "2026-10-19T00:00:00.000Z" },
        { id: "something-new", at: "2026-10-19T00:00:00.000Z" },
      ],
    });
    expect(decoded.nodes).toHaveLength(1);
    expect(decoded.notices.map((notice) => notice.id)).toEqual(["desktop-import-locked"]);

    const profile = {
      environmentId: "env-2",
      label: "laptop",
      ssh: { alias: "laptop", hostname: null, username: null, port: null },
    };
    expect(
      decodeImport({
        source: "desktop-catalog",
        catalog: { state: "readable", profiles: Array.from({ length: 501 }, () => profile) },
      })._tag,
    ).toBe("Failure");
  });
});
