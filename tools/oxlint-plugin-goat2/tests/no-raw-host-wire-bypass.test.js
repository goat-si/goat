// @ts-check
import rule from "../src/rules/no-raw-host-wire-bypass.js";
import { code, ruleTester } from "./helpers.js";

const liveFeature = "apps/web/src/features/live/liveSocket.ts";
const webFeature = "apps/web/src/features/chat/live.ts";
const rawImport = (/** @type {string} */ module) => ({ messageId: "rawImport", data: { module } });
const rawSocket = (/** @type {string} */ what) => ({ messageId: "rawSocket", data: { what } });

ruleTester().run("no-raw-host-wire-bypass", rule, {
  valid: [
    { name: "outside the feature folders", filename: "apps/web/src/connection/penSocket.ts", code: "const ws = new WebSocket(url);" },
    { filename: liveFeature, code: "import type { RpcSession } from \"@goat2/client-runtime/rpc\";" },
    { filename: liveFeature, code: "import { type WsRpcProtocolClient } from \"@goat2/client-runtime/rpc\";" },
    { filename: liveFeature, code: "export type { RpcSession } from \"@goat2/client-runtime/rpc\";" },
    { filename: webFeature, code: "import { HostClient } from \"../../host/client/hostClient\";" },
    { filename: liveFeature, code: "import { useRuntime } from \"@goat2/client-runtime/state/runtime\";" },
    {
      name: "HTTP helpers from the RPC barrel are a separate data plane",
      filename: liveFeature,
      code: "import { layerRemoteHttpClient, makeEnvironmentHttpApiClient } from \"@goat2/client-runtime/rpc\";",
    },
    { filename: liveFeature, code: "import { type RpcSession, layerRemoteHttpClient } from \"@goat2/client-runtime/rpc\";" },
    { filename: liveFeature, code: "import { executeEnvironmentHttpRequest } from \"../../../../../packages/client-runtime/src/rpc/http.ts\";" },
    { filename: liveFeature, code: code("import { WebSocket } from \"./testSocket\";", "const ws = new WebSocket(url);") },
    { filename: "apps/web/src/features/live/liveSocket.test.ts", code: "const ws = new WebSocket(url);" },
    { filename: "apps/web/src/featuresList/live.ts", code: "const ws = new WebSocket(url);" },
  ],
  invalid: [
    { filename: webFeature, code: "const ws = new WebSocket(url);", errors: [rawSocket("new WebSocket(…)")] },
    { filename: liveFeature, code: "const ws = new globalThis.WebSocket(url);", errors: [rawSocket("new globalThis.WebSocket(…)")] },
    { filename: liveFeature, code: "import WebSocket from \"ws\";", errors: [rawImport("ws")] },
    {
      name: "the RPC session API from the barrel",
      filename: liveFeature,
      code: "import { requestInSession } from \"@goat2/client-runtime/rpc\";",
      errors: [rawImport("@goat2/client-runtime/rpc")],
    },
    {
      name: "a barrel import mixing an HTTP helper with the session API",
      filename: liveFeature,
      code: "import { layerRemoteHttpClient, subscribe } from \"@goat2/client-runtime/rpc\";",
      errors: [rawImport("@goat2/client-runtime/rpc")],
    },
    { filename: liveFeature, code: "import * as Rpc from \"@goat2/client-runtime/rpc\";", errors: [rawImport("@goat2/client-runtime/rpc")] },
    { filename: liveFeature, code: "import \"@goat2/client-runtime/rpc\";", errors: [rawImport("@goat2/client-runtime/rpc")] },
    { filename: webFeature, code: "export { subscribe } from \"@goat2/client-runtime/rpc\";", errors: [rawImport("@goat2/client-runtime/rpc")] },
    { filename: liveFeature, code: "import { decodeFrame } from \"@goat2/pen-protocol/wire\";", errors: [rawImport("@goat2/pen-protocol/wire")] },
    {
      filename: liveFeature,
      code: "import { makeGoat2Wire } from \"@goat2/client-runtime/goat2/wire\";",
      errors: [rawImport("@goat2/client-runtime/goat2/wire")],
    },
    {
      filename: liveFeature,
      code: "import { makeGoat2Wire } from \"../../../../../packages/client-runtime/src/goat2/wire.ts\";",
      errors: [rawImport("../../../../../packages/client-runtime/src/goat2/wire.ts")],
    },
    { filename: liveFeature, code: "import { PenSocket } from \"../../connection/penSocket\";", errors: [rawImport("../../connection/penSocket")] },
    { filename: webFeature, code: "const transport = await import(\"../../host/transport\");", errors: [rawImport("../../host/transport")] },
    { filename: webFeature, code: "export * from \"@goat2/client-runtime/rpc/session\";", errors: [rawImport("@goat2/client-runtime/rpc/session")] },
    { filename: webFeature, code: "const ws = require(\"ws\");", errors: [rawImport("ws")] },
    {
      filename: liveFeature,
      code: "import { penWebSocket } from \"@goat2/pen-protocol/client/pen-websocket\";",
      errors: [rawImport("@goat2/pen-protocol/client/pen-websocket")],
    },
    {
      name: "a Windows relative path",
      filename: "apps\\web\\src\\features\\live\\liveSocket.ts",
      code: "const ws = new WebSocket(url);",
      errors: [rawSocket("new WebSocket(…)")],
    },
    {
      name: "a Windows absolute path outside the lint directory",
      filename: "C:\\work\\goat\\apps\\web\\src\\features\\chat\\live.ts",
      code: "const ws = new WebSocket(url);",
      errors: [rawSocket("new WebSocket(…)")],
    },
    {
      name: "a backslash import specifier",
      filename: liveFeature,
      code: "import { PenSocket } from \"..\\\\..\\\\connection\\\\penSocket\";",
      errors: [rawImport("..\\..\\connection\\penSocket")],
    },
    {
      name: "extra forbidden modules from options",
      filename: liveFeature,
      code: "import { penAwareFetch } from \"../../connection/penHttpTunnel\";",
      options: [{ forbiddenImports: ["(?:^|/)connection/penHttpTunnel$"] }],
      errors: [rawImport("../../connection/penHttpTunnel")],
    },
  ],
});
