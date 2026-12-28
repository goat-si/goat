import { isNodeId } from "./identity.ts";
import type { Env } from "./limits.ts";
import { runStandbyCheck, standbyRefusal } from "./standbyGate.ts";

export { Room } from "./room.ts";

const ROUTE = /^\/v1\/(node|client)\/([^/]*)$/;

export default {
  async fetch(request, env): Promise<Response> {
    const url = new URL(request.url);
    if (url.pathname === "/healthz") {
      return Response.json(
        { ok: true, version: "pen-relay/1.0" },
        { headers: { "cache-control": "no-store" } },
      );
    }
    if (/^\/v[12]\//.test(url.pathname)) {
      const refusal = await standbyRefusal(env);
      if (refusal) return refusal;
    }
    // /v2 stays 404: a Room speaks /v1 only but answers ping, which a node would take for tunnel support.
    const match = ROUTE.exec(url.pathname);
    const nodeId = match?.[2];
    if (nodeId === undefined) return new Response("not found", { status: 404 });
    if (!isNodeId(nodeId)) return new Response("bad node id", { status: 400 });
    if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
      return new Response("websocket upgrade required", { status: 426 });
    }
    return env.ROOM.get(env.ROOM.idFromName(nodeId)).fetch(request);
  },
  async scheduled(_controller, env): Promise<void> {
    await runStandbyCheck(env);
  },
} satisfies ExportedHandler<Env>;
