// Fleet > Routing for another machine of the fleet: the Remote MCP store's HTTP calls (/api/fleet/remote-mcp/*) become one
// fleet_routing frame each, answered by that machine's host over Pen 2 (host_status remoteFleetRouting). A new client token
// comes back once, for the person to copy into their MCP client.
import type { FleetRoutingRequest, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";

const PREFIX = "/api/fleet/remote-mcp/";

function requestFor(path: string, body: Record<string, unknown>): FleetRoutingRequest | null {
  switch (path) {
    case "status":
      return { kind: "remoteMcpStatus" };
    case "settings":
      return {
        kind: "remoteMcpSettings",
        ...(typeof body.enabled === "boolean" ? { enabled: body.enabled } : {}),
        ...(typeof body.defaultScope === "string" ? { defaultScope: body.defaultScope } : {}),
      };
    case "grants":
      return {
        kind: "remoteMcpGrant",
        label: String(body.label ?? ""),
        scope: String(body.scope ?? ""),
        ttlDays: Number(body.ttlDays ?? 0),
        ...(typeof body.confirmAutonomous === "boolean" ? { confirmAutonomous: body.confirmAutonomous } : {}),
      };
    case "revoke":
      return { kind: "remoteMcpRevoke", grantId: String(body.grantId ?? "") };
    case "revoke-all":
      return { kind: "remoteMcpRevokeAll" };
    default:
      return null;
  }
}

const json = (status: number, value: unknown) =>
  new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });

/** A fetch for the Remote MCP store that answers from `machine` through this host. */
export function machineRemoteMcpFetch(client: HostClient, machine: MachineRef): typeof fetch {
  return (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    const at = url.indexOf(PREFIX);
    let body: Record<string, unknown> = {};
    if (typeof init?.body === "string" && init.body.length > 0) {
      try {
        const parsed: unknown = JSON.parse(init.body);
        if (parsed && typeof parsed === "object") body = parsed as Record<string, unknown>;
      } catch {
        // A body the routes would refuse: the request below is refused the same way.
      }
    }
    const request = at < 0 ? null : requestFor(url.slice(at + PREFIX.length), body);
    if (!request) return json(404, { code: "not_found", message: "Not found." });
    const result = await client.command({ type: "fleet_routing", request, machine });
    if (result.ok) return json(200, result.value?.fleetRouting ?? {});
    return json(result.error?.reason === "remote_outdated" ? 409 : 502, {
      code: result.error?.reason ?? "failed",
      message: result.error?.message ?? "",
    });
  }) as typeof fetch;
}
