// @ts-check
// goat2/no-raw-host-wire-bypass: feature code reaches the host through HostClient / commandDispatch only.
//
// Under apps/web/src/features/ and apps/mobile/src/features/ (the feature units of the frontend lattice) a feature
// must not open its own socket to a host (new WebSocket(...)) or import the command-channel transport under the host
// client: the ws package, the client-runtime RPC session and protocol, the GOAT 2 and Pen wire codecs, the Pen socket
// transports, the web host transport and the phone's Pen socket. Those paths skip the host client's reconnect,
// ordering, fencing and tracing. HTTP helpers are a separate data plane and stay allowed: the client-runtime RPC
// barrel is checked by imported name, so its HTTP exports (rpc/http.ts) pass and its session API does not. Type-only
// imports are fine. forbiddenImports lists regular expressions over the import specifier (forward slashes); an entry
// { module, allowNames } forbids every value import of the module except the listed names.

import { findVariable, memberPropertyName, staticString, unwrap } from "../lib/ast.js";
import { isUnderPrefix, lintedPath, ruleOptions, skipsTests, STRING_LIST, toPosixPath } from "../lib/files.js";

/** @typedef {import("../lib/ast.js").AstNode} AstNode */
/** @typedef {string | { module: string, allowNames?: string[] }} ForbiddenImport */

/** The HTTP helpers the client-runtime RPC barrel re-exports from rpc/http.ts. */
const RPC_HTTP_EXPORTS = [
  "RemoteEnvironmentAuthFetchError",
  "RemoteEnvironmentAuthTimeoutError",
  "RemoteEnvironmentAuthUndeclaredStatusError",
  "executeEnvironmentHttpRequest",
  "layerRemoteHttpClient",
  "makeEnvironmentHttpApiClient",
  "makeEnvironmentHttpApiGroupClient",
  "makeEnvironmentHttpApiUrlBuilder",
];

const DEFAULTS = {
  paths: ["apps/web/src/features/", "apps/mobile/src/features/"],
  forbiddenImports: /** @type {ForbiddenImport[]} */ ([
    "^(?:ws|isomorphic-ws)$",
    { module: "^@goat2/client-runtime/rpc$", allowNames: RPC_HTTP_EXPORTS },
    "^@goat2/client-runtime/rpc/",
    "^@goat2/client-runtime/goat2/wire(?:\\.[cm]?[jt]s)?$",
    "^@goat2/pen-protocol/wire$",
    "^@goat2/pen-protocol/client/(?:websocket|pen-websocket|tunnel-client|relay-client|stream|race)$",
    { module: "(?:^|/)packages/client-runtime/src/rpc(?:/index(?:\\.[cm]?[jt]s)?)?$", allowNames: RPC_HTTP_EXPORTS },
    "(?:^|/)packages/client-runtime/src/(?:rpc/(?:client|session|protocol)|goat2/wire)(?:\\.[cm]?[jt]s)?$",
    "(?:^|/)host/(?:transport|wire|switchableTransport)(?:\\.[cm]?[jt]sx?)?$",
    "(?:^|/)connection/penSocket(?:\\.[cm]?[jt]sx?)?$",
  ]),
  checkTests: false,
};

const GLOBAL_OBJECTS = new Set(["globalThis", "window", "self", "global"]);

/** @type {import("@oxlint/plugins").Rule} */
const rule = {
  meta: {
    type: "problem",
    docs: {
      description:
        "Feature code must not open raw WebSockets or import host command-channel transport internals; it goes through HostClient / commandDispatch.",
    },
    messages: {
      rawSocket:
        "Feature code opens its own `{{what}}` to the host. Go through `HostClient` / `commandDispatch` so reconnects, ordering and tracing apply; add the call to the host client layer if it is missing.",
      rawImport:
        "Feature code imports the host wire transport `{{module}}`. Go through `HostClient` / `commandDispatch`; add the call to the host client layer if it is missing.",
    },
    schema: [
      {
        type: "object",
        properties: {
          paths: STRING_LIST,
          forbiddenImports: {
            type: "array",
            items: {
              anyOf: [
                { type: "string" },
                {
                  type: "object",
                  properties: { module: { type: "string" }, allowNames: STRING_LIST },
                  required: ["module"],
                  additionalProperties: false,
                },
              ],
            },
          },
          checkTests: { type: "boolean" },
        },
        additionalProperties: false,
      },
    ],
  },
  create(context) {
    const options = ruleOptions(context, DEFAULTS);
    const path = lintedPath(context);
    if (skipsTests(path, options) || !isUnderPrefix(path, options.paths)) return {};
    const forbidden = options.forbiddenImports.map((entry) =>
      typeof entry === "string"
        ? { pattern: new RegExp(entry, "u"), allow: null }
        : { pattern: new RegExp(entry.module, "u"), allow: new Set(entry.allowNames ?? []) },
    );

    /**
     * @param {AstNode} source
     * @param {string[] | null} names the value names imported, or null when the whole module is reached (default or
     *   namespace import, export *, import(), require)
     */
    const checkSource = (source, names) => {
      const specifier = staticString(source);
      if (specifier === null) return;
      const normalized = toPosixPath(specifier);
      for (const { pattern, allow } of forbidden) {
        if (!pattern.test(normalized)) continue;
        if (allow !== null && names !== null && names.every((name) => allow.has(name))) continue;
        context.report({ node: source, messageId: "rawImport", data: { module: specifier } });
        return;
      }
    };

    /** @param {AstNode} name */
    const isGlobal = (name) => findVariable(context, name, name.name) === null;

    return {
      ImportDeclaration(node) {
        if (node.importKind === "type") return;
        if (node.specifiers.length === 0) {
          checkSource(node.source, null);
          return;
        }
        /** @type {string[]} */
        const names = [];
        for (const specifier of node.specifiers) {
          if (specifier.type !== "ImportSpecifier") {
            checkSource(node.source, null);
            return;
          }
          if (specifier.importKind !== "type") names.push(moduleName(specifier.imported));
        }
        if (names.length === 0) return;
        checkSource(node.source, names);
      },
      ExportNamedDeclaration(node) {
        if (!node.source || node.exportKind === "type") return;
        const names = node.specifiers
          .filter((/** @type {AstNode} */ specifier) => specifier.exportKind !== "type")
          .map((/** @type {AstNode} */ specifier) => moduleName(specifier.local));
        if (names.length > 0) checkSource(node.source, names);
      },
      ExportAllDeclaration(node) {
        if (node.exportKind !== "type") checkSource(node.source, null);
      },
      ImportExpression(node) {
        checkSource(node.source, null);
      },
      CallExpression(node) {
        const callee = unwrap(node.callee);
        if (callee?.type === "Identifier" && callee.name === "require" && isGlobal(callee)) checkSource(node.arguments[0], null);
      },
      NewExpression(node) {
        const callee = unwrap(node.callee);
        if (callee?.type === "Identifier" && callee.name === "WebSocket" && isGlobal(callee)) {
          context.report({ node, messageId: "rawSocket", data: { what: "new WebSocket(…)" } });
          return;
        }
        if (callee?.type !== "MemberExpression" || memberPropertyName(callee) !== "WebSocket") return;
        const owner = unwrap(callee.object);
        if (owner?.type === "Identifier" && GLOBAL_OBJECTS.has(owner.name) && isGlobal(owner)) {
          context.report({ node, messageId: "rawSocket", data: { what: "new " + owner.name + ".WebSocket(…)" } });
        }
      },
    };
  },
};

/** The name an import or export specifier refers to in the source module (an identifier or a string name). @param {AstNode} node */
function moduleName(node) {
  return node.type === "Identifier" ? node.name : String(node.value);
}

export default rule;
