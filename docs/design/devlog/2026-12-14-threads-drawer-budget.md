# Restore the first-frame budget for Threads with a terminal drawer

On `344f96a0a0f`, the web build passed and `node apps/web/scripts/check-entry-bundle.mjs`
failed at 2,960,860 B gzip. On `29cf0c8ff4b` the same check passed at 2,949,930 B,
saving 10,930 B and leaving 10,070 B below the unchanged ceiling.

The base bundle report counted the entry, ThreadMode and PersistentThreadTerminals
with their static imports. SettingsMode included the connector redirect. ToolsCard,
connectorsStore, the settings catalog and webglRenderer were already outside that set.
At `29cf0c8ff4b`, `apps/web/src/terminal/ghostty/surface.ts:262-274` loads the core,
renderer, link helpers and predictive echo through the existing presentation import.
The input mounts before that await. Grid measurement still precedes core creation,
as in GOAT 1 `916b5ccc1b2` at `apps/web/src/terminal/ghostty/surface.ts:490-498`.

The isolation regression first failed on the direct surface-to-core import.
The requested web tests passed (256), including both ends of a wrapped OSC 8 link.
All 31 Ghostty browser tests passed on both revisions. Terminal and predictive echo
captures matched byte for byte in light and dark. Recursive typecheck, ratchets,
i18n and discipline passed. Local Opus C review found no issues.

Additional checks reproduced two base failures. The Playwright terminal-drawer spec
had the same 11 failures and one pass on each revision. The web flat check and
its test flagged the same missing Tailwind classes in three connector files
(ConnectorApprovalCard, ConnectorsHubSection, StarterCatalogDialog). These paths
and the manifest are unchanged.

NOT RUN: Release suite and packaged desktop smoke. This change affects web chunk loading.
