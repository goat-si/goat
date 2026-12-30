// @ts-check
// @goat2/oxlint-plugin: GOAT 2's oxlint JS plugin. Rules are named goat2/<rule> in .oxlintrc.json.

import imeEnterGuard from "./rules/ime-enter-guard.js";
import noAmbiguousReactKeys from "./rules/no-ambiguous-react-keys.js";
import noHermesUnsupportedApis from "./rules/no-hermes-unsupported-apis.js";
import noInlineSchemaCompile from "./rules/no-inline-schema-compile.js";
import noQuadraticBufferConcat from "./rules/no-quadratic-buffer-concat.js";
import noRawHostWireBypass from "./rules/no-raw-host-wire-bypass.js";
import noUnregisteredMcpTool from "./rules/no-unregistered-mcp-tool.js";
import storeSelectorHygiene from "./rules/store-selector-hygiene.js";

/** @type {import("@oxlint/plugins").Plugin} */
const plugin = {
  meta: { name: "goat2" },
  rules: {
    "store-selector-hygiene": storeSelectorHygiene,
    "ime-enter-guard": imeEnterGuard,
    "no-quadratic-buffer-concat": noQuadraticBufferConcat,
    "no-inline-schema-compile": noInlineSchemaCompile,
    "no-raw-host-wire-bypass": noRawHostWireBypass,
    "no-unregistered-mcp-tool": noUnregisteredMcpTool,
    "no-hermes-unsupported-apis": noHermesUnsupportedApis,
    "no-ambiguous-react-keys": noAmbiguousReactKeys,
  },
};

export default plugin;
