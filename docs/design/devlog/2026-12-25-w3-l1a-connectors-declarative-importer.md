# Declarative connectors, the package importer and Microsoft 365 / Miro (W3-L1a)

## Goal

A person can connect a plain HTTP service to GOAT with one `connector.json`: from a built-in template, or from a `.zip`
they were given. Its tools reach agents through the same MCP gateway, bot scopes, approvals and redaction as every other
connector. Outlook, OneNote, Teams and Miro join the starter catalog, and an Outlook mail is only ever sent from a draft
that a person approved, also from a shared mailbox.

Class C4: credentials, outbound requests, an importer for untrusted files, and a permission gate.

Out of scope for this lane: the managed sidecar process (`crates/goat2-host-channels`), every client
(`apps/web`, `apps/desktop`, `apps/mobile-*`), `crates/goat2-host-core`, and `scripts/ratchets.json`.

## Baseline & Audit Evidence

Baseline: `origin/goat2` 68496886168c, 2026-12-24. Read in the code unless another source is named.

- `crates/goat2-host-connectors/src/catalog.rs:348-431`: the three declarative entries (`generic-rest-api-key`,
  `inbound-outbound-webhook`, `home-assistant`) are reserved placeholders. `service_approvals.rs:245` refuses to install them.
- `crates/goat2-host-mcp/src/oauth/gateway.rs:827` (`handle_gateway`): every connector policy (scope, tiers, external-send
  approval, Draft->Send, redaction) runs by connector ID, tool name and upstream URL before `Upstream::prepare` and
  `Upstream::dispatch` (`:1910-1976`). Those two functions are the only place the main path talks to the upstream.
- Four more places send to the upstream: `verify_and_sync_connector_surface` (`:227`), `forward_peer_mcp_call` (`:387`),
  `execute_approved_draft_send` (`:470`) and `resolve_upstream_draft_for_url` (`:1796`).
- `crates/goat2-host-gateway/src/gateway/outbound_webhooks/net_guard.rs`: `NetGuard::strict()` accepts https only, refuses
  every non-global address and pins the resolved addresses. It does not refuse 6to4, Teredo or IPv4-translated addresses.
- `crates/goat2-host-mcp/src/oauth/discovery.rs:250-300`: sign-in needs an exact issuer and an advertised S256.
- Web and phone clients show a sign-in button only when `spec.tierKind` is `mcp` with `oauth_supported`
  (`apps/web/src/settings/connectors/ConnectorsHubSection.tsx:162`, `crates/goat2-client-core/src/domains/connectors/wire.rs:174`).

Observed on 2026-12-24 with unauthenticated requests:

- `https://mcp.miro.com/` answers 401 with RFC 9728 metadata. Its authorization server offers dynamic registration and S256,
  and lists only `client_secret_post` and `client_secret_basic` as token authentication.
- Microsoft's authority (`login.microsoftonline.com/organizations/v2.0`) states the issuer as the template
  `https://login.microsoftonline.com/{tenantid}/v2.0` and does not list S256. GOAT's discovery refuses both.
- Microsoft documents its per-app MCP servers (Mail, Teams) as preview, "Don't use in production environments or new projects",
  documents no OneNote server, and its Mail server acts only on the signed-in mailbox.

## Decisions

1. **Microsoft 365 runs on Microsoft Graph v1.0 through the new engine.** The per-app MCP servers are preview, have no OneNote
   and no shared mailbox. The one general server Microsoft recommends has generic tools that take a path, so a policy that
   reads tool names could not see a send.
2. **No contract change.** A declarative connector is stored as `tier: tier2_declarative` with
   `spec: mcp { transport: "http", url: <base URL> }`. The gateway does serve it as an MCP server, existing clients show its
   sign-in button and Draft->Send badge, and the real base URL keeps every host-based policy working.
3. **Only the last step differs.** All gateway checks run unchanged. `Upstream` gets a second kind of prepared request.
4. **The host knows the HTTP method, so the tool name must agree with it.** Policy reads tool names. A manifest whose name hides
   what the request does (for example `get_report` with POST) is refused, in place of trusting a hint.
5. **Templates are not in the UI snapshot yet.** They need an address, and the current catalog dialog cannot ask for one. They are
   installable over HTTP and listed by `connector.list`. The dialog comes after #7183.

## Plan

### 1. Engine (`crates/goat2-host-connectors/src/declarative/`)

| File | Holds |
|---|---|
| `manifest.rs` | `connector.json` v1 types (`deny_unknown_fields`), limits, static validation |
| `template.rs` | `{{input}}` placeholders for path, query, header and JSON body |
| `jsonpath.rs` | `$`, `.name`, `['name']`, `[n]`, `[*]` only |
| `net.rs` | address checks, pinned client, size and time limits |
| `runtime.rs` | MCP answers (`initialize`, `ping`, `tools/list`, `tools/call`), prepare then dispatch |
| `store.rs` | `<dataDir>/connector-packages/<id>.json`, integrity check against the record |
| `import.rs` | the seven gates |
| `templates.rs`, `microsoft.rs` | built-in definitions |

Manifest rules:

- `auth` is `none`, `bearer`, `header`, `basic` or `hmac`, naming a declared secret slot. `oauth2` with provider `microsoft` is for
  built-in definitions only.
- No expressions, conditions, loops, recursion, regular expressions or scripts. One tool call is one request. The only choice is
  `alternatePath`, used when one named optional input is present.
- A placeholder in a path is one encoded segment. `.`, `..` and empty segments are refused. An input of format `path` may hold
  several segments, each checked the same way. A placeholder can never change the scheme, host or port.
- `effect` is `read`, `write`, `external_send` or `destructive`. `read` needs GET and a name the host accepts as read-only. Any other
  method with a read-only name is refused. DELETE needs `destructive`. A name the host classes as an external send needs
  `external_send`, and the reverse. In an imported package, a name classed as an email send or permanent email deletion is refused.

Request rules: `NetGuard::strict()` plus 6to4, Teredo, IPv4-translated and discard ranges; every resolved address checked; client
pinned to those addresses; no proxy; `redirect::none()` always, so no credential follows a redirect; 10 s to connect, 30 s in total;
request at most 1 MiB, response at most 4 MiB, counted while reading; at most 16 calls in one batch.

`prepare` checks the arguments, secrets and addresses and builds the request. `dispatch` sends it. The gateway spends approval
receipts between the two, as it does today. A 401 under OAuth is handed back as 401, so the gateway's refresh and its rule
against resending writes apply. A 401 under any other sign-in is a tool error.

### 2. Importer: seven gates, stop at the first failure

| Gate | Refuses |
|---|---|
| 1 archive | over 1 MiB, over 4 MiB unpacked (counted while reading), ratio over 100, not starting with a zip header, zip64 |
| 2 entries | over 32 entries, duplicates (also by case), absolute or `..` paths, backslashes, drive letters, links, encryption, any file except `connector.json`, `README.md`, `LICENSE`, `icon.png` |
| 3 manifest | invalid UTF-8 or JSON, unknown fields, any rule above |
| 4 identity | reserved, built-in, installed, corrupt or already configured IDs; a built-in's display name |
| 5 endpoint | any address the request rules refuse, and hosts that have a built-in connector with its own guards |
| 6 secrets | undeclared or unused slots, secret placeholders outside `auth`, credential headers, text the redaction rules read as a secret |
| 7 commit | staged file, sync, rename, then the registry record; a failure removes the package |

The import has two steps. Preview returns what the package can do, the archive's SHA-256 and the gates passed. Install needs that same
SHA-256, and that is the person's consent to the tool surface. The surface hash covers the whole definition, so an edited file on disk no
longer matches and the connector stops.

A reused ID must not inherit anything: secrets are stored under a name that includes the connector's origin, and an install clears the
ID's cached tools and standing grants.

### 3. Catalog

- `miro`: `https://mcp.miro.com/`, dynamic registration. Registration asks for a token authentication method the server lists.
- `microsoft-outlook`: list, search and read mail; create, update and read drafts; reply as a draft; move to trash; `send_draft`.
  Optional `mailbox` for shared mailboxes. There is no direct send and no permanent delete.
- `microsoft-onenote`: notebooks, sections, pages, create a page.
- `microsoft-teams`: teams, channels, chats, chat messages, and sending a message (external send). Reading channel messages needs an
  administrator's consent, so it is left out.
- Sign-in uses the person's own Entra client ID, as Google's does. Microsoft's endpoints are fixed in the code for the tenant, with S256
  always sent. Discovery rules for other servers do not change.
- Draft->Send covers Outlook under any connector name on `graph.microsoft.com`. The approval hash and card name the shared mailbox, and
  the sent request keeps it.

### 4. Wiring

| Surface | Change |
|---|---|
| `goat2-host-mcp` `oauth/declarative.rs` (new), `gateway.rs`, `flow.rs` | the five upstream sites, vault access, Microsoft sign-in |
| `goat2-host-ports` `mcp_oauth.rs` | one port method: verify a declarative connector after an install or a saved secret |
| `goat2-host-ws` `connectors_import_http.rs` (new) | `POST /api/connectors/import` (UI token only, not on the phone or peer router), `GET /api/connectors/templates` |
| `goat2-host-ws` `connectors_http.rs` | install accepts a template `config`; uninstall removes the package; vault save verifies |
| `goat2-host-mcp-dispatch` | `connector.list` includes templates |

An agent cannot import a package or install a declarative connector.

### 5. Order and verification

Tests are written first in each step, and their failure is recorded below.

1. Engine, then importer: `cargo test -p goat2-host-connectors -j 2`
2. Catalog, Draft->Send policy: same command
3. Gateway: `cargo test -p goat2-host-mcp --lib -j 1 oauth`, with a local HTTP server standing in for the service
4. HTTP: `cargo test -p goat2-host-ws --lib -j 1 connectors`
5. `cargo clippy` on the changed crates, `cargo fmt --check`, `python3 scripts/check-layers.py --manifests`, the ratchet check

Negative cases required: private, loopback, link-local, metadata, IPv4-mapped and 6to4 addresses; a name that resolves to a private
address; redirect with a bearer; oversized and slow answers; each gate's refusals; a failed commit; an agent-started install; a draft
changed after approval; a shared mailbox changed after approval; an older record without a package.

### 6. Amendments after audit round 1

These replace the text above where they differ. Numbers are the reviewer's.

1. **Send policy for templates.** Gate 5 runs on every install, templates included. Its host list is explicit: Google
   (`*.googleapis.com`, `*.google.com`), Microsoft (`graph.microsoft.com`, `outlook.office.com`, `outlook.office365.com`,
   `*.svc.cloud.microsoft`, national Graph hosts), and every host of a built-in connector. Inputs of format `path` are only for GET.
   The generic REST template therefore only reads. Writing needs a `connector.json` with fixed paths. Installing a template or
   package sets the tier "needs approval" on each of its tools that is not a read, which the person can change afterwards.
2. **Outlook and Teams on one host.** On `graph.microsoft.com` the Outlook rules apply unless the record's preset is
   `microsoft-teams` or `microsoft-onenote`, so an unknown name fails toward Draft->Send. Every definition is validated so that
   its declared effect equals the host's own class for that name under that preset.
3. **Mail approval card.** The definition maps Graph's nested addresses and body to the flat fields the approval code reads. The
   draft is fetched with its attachments by a host-only tool that agents can neither list nor call. `hasAttachments` without
   verified bytes refuses the send. Tests read the card and the hash.
4. **`resource` is not sent to Microsoft** at authorize, exchange or refresh. The helper is one new file, `oauth/entra.rs`, and
   `flow.rs` gets one-line calls only, because another lane is finishing work in that file.
5. **Decoy targets.** Undeclared arguments are refused. Every declared input must be used in the request. An `external_send` tool
   names its required `target` input, and no other input may use a name the approval policy reads as a target.
6. **Reused IDs.** Secrets are stored under a random installation ID and nothing else, and deleted at uninstall. Install and
   uninstall of a declarative connector clear its tiers, bot read-only allows, grants, receipts, pending approvals, pending
   sends and cached tools. Existing OAuth slot names stay as they are.
7. **Built-in IDs.** `agent_request_install` refuses reserved and declarative IDs. Before a secret or token is read, the package
   must be intact and its base URL must equal both the record's and the settings' URL. Microsoft sign-in needs a definition whose
   base URL is exactly Microsoft Graph.
8. **Existing servers.** The new IDs (`miro`, `microsoft-*`) count as managed only with a registry record. Installing over a
   configured server of that name is refused. Both upgrade cases get a test.
9. **HTML body** is a second body type with escaped placeholders. JSON bodies also get one bounded mapping, `$each` over one array
   input, because Graph takes recipients as objects. It cannot nest.

Also taken over:

- Shared mailbox: `resolve_peer_draft` takes the mailbox, and both send paths keep it. `peer_mcp_proxy.rs` joins the wiring table.
- Commit: the registry gets an insert that refuses an existing ID under its own lock. Opening the service removes packages without a
  record. A record without a settings entry is removed by uninstall, as for other connectors today.
- An edited package is its own error (`connector_package_changed`), never a re-consent. The way out is uninstall and import again.
- At most one call that is not a read in one request.
- Secrets are registered for redaction each time they are read, with their Basic form.
- The raw central directory is counted before the zip reader indexes it.
- The Entra tenant is part of the stored definition: `common`, `organizations` or a tenant ID, set by the install `config`. The
  catalog text says how to register the `http://127.0.0.1` redirect address.
- Registration keeps `none` when a server lists no token authentication methods.
- Tool verification keeps today's request, then falls back to the full MCP handshake when a server asks for it.
- Threads that read Microsoft 365 content are kept out of automatic long-term memory, as Google's are.
- Empty 202 and 204 answers return the status. Notifications get 202. Gateway GET gets 405.

Not taken over: reusing `oauth/net_guard.rs` in the engine. That file is on layer 5 and the engine on layer 3. The extra ranges are
added beside `NetGuard::strict()`.

Added negative tests: the eight cases the reviewer listed as missing.

From audit round 2:

- **Peer path.** `peer_mcp_proxy.rs` never evaluates tiers. It refuses a declarative call whose effective tier is "needs approval",
  "auto review" or "blocked". Tested with an imported POST tool.
- The host list of gate 5 does not apply to compiled-in definitions with a fixed address.
- Host names are compared without a trailing dot and in lower case, in gate 5 and in the Graph rule.
- Approval tiers are written before the registry record.
- Startup cleanup keeps the package of a corrupt record.
- Only declarative connectors answer a gateway GET with 405.
- The import preview lists bots that already hold access under the same ID.
- The `attachments` list must be present in every fetched draft.
- An agent install is also refused for the ID of an installed declarative connector.

### Stop conditions

Done when every row above has a passing test and the review has no open P0 or P1. Blocked only if the work needs a file on the lane's
do-not-touch list. No time or cost limit was given.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `goat/d6380e7f` | this entry | see the pull request |

## Audit and review record

| Round | Reviewer | Verdict | Outcome |
|---|---|---|---|
| Plan 1 | independent, Opus 5.6 high | FAIL, nine P1 | all nine accepted, see section 6 of the plan |
| Plan 2 | same reviewer | PASS WITH FIXES | the open P1 (peer path) and all P2 adopted, listed at the end of section 6 |

## Verification Proofs

Pending.

## Open Gaps

Pending.
