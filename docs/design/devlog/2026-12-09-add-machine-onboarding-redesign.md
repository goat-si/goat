# Add Machine Onboarding Redesign (Scroll, Pen 2 Pairing, Tailscale Deduplication & Connect)

## Goal

Fix three user-visible defects in **Settings > Machines > + Add a machine** (and shared entry points in Fleet and first-run onboarding) while bringing the modal up to GOAT 2's **Recessed Precision / Layered Neutral** design specification (`DESIGN.md`):

1. **Rock-solid modal scrolling & viewport discipline**: The modal never clips at the top or bottom at `1280x720`, `1280x800`, `1440x900`, or narrow widths, even with 20+ tailnet peers or expanded SSH/pairing panels. Sticky header + segmented method switcher + scrollable body (`min-height: 0; overflow-y: auto`) + contextual sticky footer, styled via semantic GOAT 2 CSS tokens and CSS classes (zero raw hex/rgba literals in view code).
2. **First-class Pen 2 Desktop-to-Desktop pairing**: Promote Pen 2 pairing out of a single stray listening banner into the primary onboarding path with both working sides wired end-to-end through `goat2-host-mesh`, `goat2-contracts`, `goat2-host-ws`, `@goat2/client`, and `apps/web`:
   - **Invite another computer** (generate a single-use Pen 2 invite code via `op: "invite"` with copyable token, expiry, and macOS/Linux + Windows PowerShell install-and-join commands, plus an honest listening status bar driven by `LanConnectionsStatus.{enabled, mode, relayOnly}`, not merely `lease` success).
   - **Join another computer** (for standalone machines `machines <= 1`): paste an invite code `goat2pen1_...` / `goat2devpen1_...` via `op: "join"` (works whether anonymous or account-bound as long as `members <= 1`; multi-member nodes keep Pen's refusal and never leave the mesh automatically). On **anonymous solo** machines (`machines <= 1 && account === "anonymous"`), also accept a LAN/Tailscale IP or MagicDNS `<host>.ts.net:<port>` for 6-digit SAS code join via `code_join_start` / `code_join_finish` (never routed on account-bound nodes, which `pen/internal/daemon/codejoin.go:475` refuses).
3. **Accurate Tailscale fleet deduplication & easy 1-click Tailscale/Pen 2 onboarding**:
   - Recognize already-connected fleet machines accurately even in `DirectMode::Off` (where Pen `ls` `addrs` is empty) and even when a machine's Pen alias differs from its localized OS `HostName`, using a **fail-closed 1:1** 4-tier matcher on the host.
   - Separate **Ready to connect (`N`)** from a collapsible **Already in your fleet (`N`)** disclosure (with inline search when `>= 6` peers).
   - Clicking `Connect` on an unlinked Tailscale peer drives the cleanest path for that peer:
     - **Anonymous solo machine (`machines <= 1 && account === "anonymous"`) + `peer.goat`**: 1-click 6-digit SAS code join (`code_join_start` -> `code_join_finish`), with SSH/invite fallback on failure.
     - **Account-bound OR multi-member machine + (`peer.goat` OR `peer.os === "windows"`)**: inline **Connect `<peer.name>` with Pen 2** panel that mints a single-use Pen 2 invite code + OS-matched copyable command (PowerShell for Windows, shell for macOS/Linux) with 1-click **"Connect over SSH instead"** fallback.
     - **Headless macOS/Linux (`!peer.goat`)**: 1-click SSH install/join (preserving existing 1-click workflow), with a direct **"Pair with Pen 2 instead"** recovery action on SSH failure (which opens the Pen 2 tab: Invite on account-bound/multi-member machines, Invite or anonymous solo code join otherwise).
4. **Progressive disclosure for raw SSH**: Keep the full `~/.ssh/config` host picker, username/port options, key-only note, trust review, and `Saved in GOAT` forget flow intact inside a dedicated **SSH** tab. Adding a second route to an already-joined machine (a GOAT 1 capability) is explicitly out of scope here because GOAT 2 models membership via Pen mesh + `addrs`.

---

## Baseline & Audit Evidence

- **Baseline commit**: `fa78adffd97` (`origin/goat2`, 2026-12-09)
- **Work class**: C3 (shared wire contracts, host mesh RPCs, peer status schema extension, `@goat2/client`, multi-locale Web UI)

### 1. Broken Scroll & Top/Bottom Clipping (inferred from code + observed screenshot)
- `apps/web/src/fleet/AddMachineDialog.tsx:269-296`: Backdrop uses `position: fixed; inset: 0; display: flex; align-items: center; justify-content: center; padding: 20` above `body { overflow: hidden }` (`apps/web/src/app.css:244`). The `[data-add-machine-dialog]` container has **no `maxHeight`**, **no `overflowY`**, and **no `minHeight: 0` scrollable inner body**. Unbounded `[data-add-machine-tailnet]` (`:350-397`) and `[data-add-machine-saved]` (`:408-427`) lists push both the top and bottom of the centered dialog past the viewport edges with zero scrollability.
- `apps/web/src/settings/MachinesSettingsPage.tsx:704`: `{addMachine.dialog}` renders inside `<nav data-settings-ld-list="">`, which is hidden by `display: none !important` below `900px` when detail is open (`apps/web/src/app.css:1015-1024`). Moving `{addMachine.dialog}` to `MachinesSettingsMain` (sibling of `<SettingsListDetail>`) fixes narrow-viewport disappearance without breaking test queries.
- `apps/web/src/onboarding/CodeJoinGate.tsx:191-203` & `apps/web/src/onboarding/onboardingStyles.ts:30-43`: `cardSurfaceStyle` also lacks `maxHeight` and `overflowY: "auto"` under a centered fixed overlay; fix alongside `AddMachineDialog`.

### 2. Pen 2 Desktop-to-Desktop Pairing Gaps (inferred from code)
- Pen 2 daemon (`pen/internal/daemon/control.go:294-298, 616-690`; `pen/internal/daemon/ops.go:190-232`) already implements **both**:
  - Single-use relay invite tokens (`op: "invite"` returning `{token, relay, expiresAt, command, windowsCommand}`, and `op: "join"` taking `{token, name?}` to replace a solo mesh over relay — works across networks and on Windows without inbound firewall rules or OpenSSH Server).
  - 6-digit SAS code join (`op: "join.code"`, `join.code.watch`, `join.code.answer`, `join.code.relay` Option C).
- Host/Client/UI gaps:
  - `op: "invite"` is called only privately inside SSH bootstrap (`crates/goat2-host-core/src/ssh_connect.rs:70-107`) and never exposed as a Host WS RPC or `@goat2/client` method.
  - `op: "join"` is CLI-only (`crates/goat2-host-cli/src/connect/mesh.rs:54-230`) and has no Host WS RPC, `@goat2/client` method, or Web UI.
  - `AddMachineDialog.tsx:302-306` displays only `fleet.add.lanLease` when `lan_lease` succeeds — which also succeeds on Windows (`crates/goat2-host-core/src/core/commands/execute_11_13.rs:514-538`) even though Windows `LanSwitch` is `relay_only` and opens no LAN listener (`crates/goat2-host-kit/src/lan_switch.rs:200-206`).
  - `CodeJoinGate.tsx:205-216` is first-run-only, permanently dismissible via `localStorage`, never wires `onSubmitInviteCode`, and puts `!peer.goat` peers into `unreachable` without offering `code_join_start` (leaving Option C relay rendezvous unreachable in UI).

### 3. Tailscale Discovery, Fleet Deduplication & `Connect` Gaps (inferred from code)
- `crates/goat2-fleet/src/naming.rs:151-161, 284-312`: `TailnetDevice` parses only `HostName`, `TailscaleIPs`, `Online`, and `OS`, discarding `Peer.<k>.DNSName` (MagicDNS FQDN).
- `crates/goat2-host-mesh/src/tailnet.rs:94-112, 161-166`: Host-side filtering checks only Pen `ls` `members[].addrs`. Under `DirectMode::Off` (the GOAT 2 default), `pen/internal/daemon/addrs.go:81-85` withdraws `addrs` completely, so all already-connected fleet members leak through `tailnet_peers_list`.
- `crates/goat2-host-peer/src/peer.rs:667-723`: `PeerHostStatus` (polled every 15s over Pen 2) carries no `tailscale_ipv4` or `tailscale_dns_name`, even though each host reads its own Tailscale status via `naming::read_tailscale()`.
- `apps/web/src/fleet/AddMachineDialog.tsx:82-97`: `linkedMember()` matches solely by normalized `peer.name === fleetMachine.name`, failing whenever a machine's Pen alias differs from its localized OS ComputerName.
- `apps/web/src/fleet/AddMachineDialog.tsx:242-245`: Clicking `Connect` on an unmatched Tailscale peer unconditionally invokes `ssh_connect(peer.address)` with local OS username and port 22 — failing on Windows (no `sshd`, Entra ID / admin key ACL traps), macOS with Remote Login off, or hosts with a different username, and never offering Pen 2 pairing first.

---

## 4-Layer Vertical Wiring Plan

| Layer | Files / Modules | Concrete Changes |
|---|---|---|
| **1. Core Logic** | `crates/goat2-fleet/src/naming.rs`, `crates/goat2-host-peer/src/peer.rs`, `crates/goat2-host-service/src/ssh/config_hosts.rs`, `crates/goat2-host-mesh/src/machine_invite.rs` *(new)*, `crates/goat2-host-mesh/src/tailnet.rs` | 1) Parse `Peer.<k>.DNSName` into `TailnetDevice.dns_name` and add non-blocking process cache `cached_self_tailscale()` in `goat2-fleet/src/naming.rs` (never on `host_core::Inner`, never spawns `tailscale status` on 15s peer polls). 2) Add `#[serde(default, skip_serializing_if = "Option::is_none")]` `tailscale_ipv4` / `tailscale_dns_name` to `PeerHostStatus` (preserving old-payload decode). 3) Add read-only `ssh_config_host_targets(home)` helper resolving literal `Host` alias -> `HostName` inside host process (never exposed on `SshHostEntry` or `TailnetPeer`). 4) Move `pen_invite` + `pen_refusal` from `crates/goat2-host-core/src/ssh_connect.rs` into `goat2-host-mesh/src/machine_invite.rs`, adding `create_invite()` (`op: "invite"`) and `join_invite()` (`op: "join"`), scrubbing both `redact_text` and any `goat2pen1_`/`goat2devpen1_` token literals from error strings and never logging `token`/`command`/`windows_command`. 5) Add fail-closed 1:1 4-tier fleet matching over **remote fleet members only (strictly excluding this machine / self)** (`IP` -> `MagicDNS first label` -> `SSH config alias->HostName` -> `unambiguous normalized HostName`; clear on tier disagreement or 2-to-1 peer collision) in `tailnet::list_with_fleet`, tagging matched peers with `fleet_node_id` and skipping wasted `/healthz` probes only on confirmed 1:1 matches. |
| **2. Contracts & Host** | `crates/goat2-contracts/src/{machine_invite.rs, tailnet.rs, subscribe/*}`, `crates/goat2-host-ports/src/{api.rs, ws/peer.rs, core/command_lock.rs}`, `crates/goat2-host-core/src/{ssh_connect.rs, core/commands/*}`, `crates/goat2-host-ws/src/ws/{feeds_status.rs, phone.rs}`, `packages/contracts-rs/` | 1) Add `MachineInvite`, `MachineJoinResult`, `ClientFrame::{MachineInviteCreate, MachineJoinInvite}` (`LocalUiOnly`, wired in `client_frame_impl.rs::client_request_id()`, outside command lock, and following `CreatePhoneInvite`'s non-replay/no-secret-cache pattern in `commands.rs`), `CommandValue::{machine_invite, machine_join}`, and `HostStatus.machine_invite: bool` (`#[serde(default, skip_serializing_if = "std::ops::Not::not")]`, matching `code_join`). 2) Add `#[serde(default, skip_serializing_if = "Option::is_none")] #[ts(optional)]` `dns_name` and `fleet_node_id` to `TailnetPeer` (`deny_unknown_fields` safe). 3) Populate `PeerHostStatus.{tailscale_ipv4, tailscale_dns_name}` from `cached_self_tailscale()` (zero new fields/locks on `host_core::Inner`; net negative `host-core-src-lines`). 4) Bless `packages/contracts-rs` via `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`. |
| **3. Client & UI** | `packages/goat2-client/src/{computerUsePermissions.ts, hostClient/{settings.ts, watches.ts, settingsCommands.ts}}`, `apps/web/src/host/fake-host/*`, `apps/web/src/fleet/{useAddMachine.tsx, AddMachineDialog.tsx, addMachine/*}`, `apps/web/src/settings/MachinesSettingsPage.tsx`, `apps/web/src/onboarding/{CodeJoinGate.tsx, onboardingStyles.ts}`, `apps/web/src/app.css`, `apps/web/src/i18n/translations/<9 locales>/fleet.json` | 1) Add `machineInviteCreate`, `machineJoinInvite`, and `watchMachineInviteCapability` (plus `HostCapabilityField` in `computerUsePermissions.ts`) strictly in `@goat2/client` (0 lines added to `apps/web/src/host/client/` so `host-client-lines` stays `<= 178`). 2) Mount `{addMachine.dialog}` as a sibling of `<SettingsListDetail>` in `MachinesSettingsMain` so narrow `<900px` viewports never hide the dialog. 3) Rebuild `AddMachineDialog` using semantic GOAT 2 CSS tokens & CSS classes in `app.css` (zero raw hex/rgba literals in view code), top-anchored 3-zone scrollable `L3-Overlay`, sticky header + monochrome 3-tab switcher (`Pen 2` | `Tailscale` | `SSH`), `min-h-0 overflow-y-auto` body, sticky contextual footer. 4) Wire `AddMachinePenTab`, `AddMachineTailscaleTab`, `AddMachineSshTab`, keeping `CodeJoinGate` filtering out `peer.fleetNodeId != null`. 5) Add all new i18n keys across all 9 web locales (`en, de, es, fr, ja, ko, pt-BR, ru, zh`). |
| **4. Defaults, Tests & Dogfooding** | `crates/goat2-host-mesh/src/{machine_invite_tests.rs, tailnet_tests.rs}`, `crates/goat2-host/tests/machine_invite_ws.rs`, `apps/web/src/fleet/{AddMachineDialog.test.tsx, addSecondMac.test.tsx}`, `apps/web/e2e/add-machine.spec.ts` | 1) Red-first unit & WS tests for invite create/join, local-only enforcement, and 4-tier tailnet fleet matching. 2) Red-first Vitest tests for 3-tab IA, Pen 2 invite/join flows, Tailscale deduplication + 1-click connect, and SSH flow. 3) Playwright E2E at `1280x720`, `1280x800`, and `1440x900` with 22 tailnet peers verifying zero clipping, full scrollability, tab switching, and Light/Dark visual captures. |

---

## Decisions

- **3-tab IA (`Pen 2` | `Tailscale` | `SSH`) with smart default tab**: When opened with `initialTarget` (e.g. SSH handoff from `CodeJoinGate`), default to `SSH`. When opened normally on a host advertising `machineInvite` or `codeJoin`, default to `Pen 2` so desktop-to-desktop pairing is primary rather than buried beneath SSH. On legacy test ports exposing only SSH, default to `SSH`.
- **Top-anchored modal (`align-items: flex-start`) + 3-zone flex scroll**: Prevents vertical jumping when switching tabs, filtering peers, or toggling disclosures, and ensures `scroll-padding-block` keeps focused controls visible (WCAG 2.2 SC 2.4.11).
- **Keep `member_addresses(&ls)` exclusion in `tailnet::list` AND add `fleet_node_id` tagging**: Preserves existing `tailnet_tests.rs` / `tailnet_peers_ws.rs` expectations for `DirectMode::Tailnet/Lan`, while accurately tagging `DirectMode::Off` fleet members via 4-tier matching so zero already-connected machines appear as unlinked `Connect` buttons.
- **Windows honesty & zero-OpenSSH-first path**: On Windows, `AddMachineDialog` never claims a direct LAN socket is listening (uses `lanConnections.mode` / `lanConnections.enabled` to show accurate relay-listening copy), and clicking `Connect` on a Windows Tailscale peer leads with the Pen 2 invite token + PowerShell command while keeping SSH as an explicit fallback.
- **Ratchet protection**: Moving `pen_invite`/`pen_refusal` out of `crates/goat2-host-core/src/ssh_connect.rs` into `crates/goat2-host-mesh/src/machine_invite.rs` keeps `host-core-src-lines` net negative; adding client methods in `packages/goat2-client/` keeps `host-client-lines` unchanged; splitting UI into `apps/web/src/fleet/addMachine/*` keeps every file well below 1000 lines with 0 React Compiler bailouts and 0 new `useMemo`/`useCallback`.

---

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_add-machine-onboarding-redesign` | local Neon lane | Add Machine scroll, Pen 2 desktop pairing, Tailscale dedup & 1-click connect | `92da3a806bd` on base `fa78adffd97` (2026-12-09) |

---

## Verification Proofs

All commands run from the lane worktree against commit `92da3a806bd` (after C-Gate Round 1 fixes):

- **Rust contracts & unit/integration tests** (via `cargo-slot.sh`, `.dSYM` count verified `0`):
  - `cargo test -p goat2-contracts --test generated --test tailnet_contract` -> **11 passed, 0 failed** (6 generated + 5 tailnet/machine_invite contract)
  - `cargo test -p goat2-fleet naming` -> **9 passed, 0 failed**
  - `cargo test -p goat2-host-peer` -> **58 passed, 0 failed** (including old-payload decode without `tailscaleIpv4`/`tailscaleDnsName`)
  - `cargo test -p goat2-host-mesh machine_invite` -> **4 passed, 0 failed**
  - `cargo test -p goat2-host-mesh tailnet` -> **7 passed, 0 failed** (including self-exclusion, 2-to-1 collision, tier disagreement, and distinct-MagicDNS non-match)
  - `cargo test -p goat2-host-service config_hosts` -> **5 passed, 0 failed**
  - `cargo test -p goat2-host-core ssh_connect` -> **9 passed, 0 failed**
  - `cargo test -p goat2-host --test code_join_magicdns_ws --test machine_invite_ws --test tailnet_peers_ws` -> **8 passed, 0 failed** (3 + 2 + 3)
- **Web typecheck, ratchets, i18n, v1-lift, discipline**:
  - `pnpm -r typecheck` / `pnpm --filter @goat2/web typecheck` -> **PASS** (exit 0)
  - `pnpm check:ratchets` -> **PASS** (`react-compiler-bailouts: 0/0`, `host-core-src-lines: 165306/165331`, `host-client-lines: 178/178`, `crate-layer-violations: 0/0`)
  - `pnpm check:i18n` -> **PASS** (9 languages, 8108 keys, 0 missing, 0 hardcoded, 0 problems)
  - `python3 scripts/v1-lift.py --check` -> **PASS** (0 problems)
  - `node scripts/check-discipline.ts fa78adffd97 HEAD` -> **PASS** (0 findings)
- **Web unit & browser E2E tests**:
  - `pnpm --filter @goat2/web exec vitest run src/onboarding/machineSlug.test.ts src/onboarding/WelcomeMachines.test.tsx src/fleet/addSecondMac.test.tsx src/onboarding/codeJoin.test.tsx src/fleet/AddMachineDialog.test.tsx src/onboarding/FirstRunIdentity.test.tsx src/settings/MachinesSettingsPage.test.tsx` -> **7 files, 74 passed, 0 failed**
  - `pnpm --filter @goat2/web exec playwright test e2e/add-machine.spec.ts` -> **2 passed, 0 failed** (Light & Dark at `1280x720`, `1280x800`, `1440x900` with 22 tailnet peers)
  - Live interactive browser verification at `1280x720` in Light & Dark modes -> **5/5 checks passed, 0 console/page errors**
- `NOT RUN:` Full `cargo test --workspace` and cross-platform CI (covered by GitHub Actions on PR head; targeted unit/WS tests above cover every modified crate).

---

## A-Gate Review Log

- **Round 1 (`xai/grok-4.7` xhigh, 2026-12-09)**: `REVISE` — 5 P1 findings (account-bound code-join refusal, serde `default`/skip/`bool` pinning, `client_request_id()` wildcard + `CreatePhoneInvite`-style non-replay secret safety, `goat2pen1_`/`goat2devpen1_` token redaction, fail-closed 1:1 fleet matching + `CodeJoinGate` filter) + 4 P2 notes (`HostCapabilityField`, cache off `Inner`, `MachinesSettingsMain` dialog sibling mount, `DESIGN.md` zero raw literals). All incorporated.
- **Round 2 (`xai/grok-4.7` xhigh, `continueFrom`, 2026-12-09)**: All 5 Round 1 P1s and 4 P2s confirmed closed; 1 new P1 caught — host fleet matcher must strictly exclude this machine (self) from candidate fleet members so a tailnet peer sharing self's name is never falsely tagged as already joined. Also noted `std::ops::Not::not` on `HostStatus.machine_invite` and anonymous-gate wording on headless recovery. Incorporated and verified with dedicated self-exclusion test.

## C-Gate Review Log

- **Round 1 (`xai/grok-4.7` xhigh, 2026-12-09, commit `5ae24d5d50c`)**: `REVISE` — 3 P1s (`CodeJoinGate` + loading-state `canUseCodeJoin` could issue `op: "join.code"` for account-bound/loading solo machines; client `linkedMember` could re-match host-cleared 2-to-1 collisions; Tier 2 `pen_name` arm ran even when member had its own distinct `tailscale_dns_name`) + 3 P2s (`closed_machine_join_invite` name grammar check, hide join form while identity loading, remove raw `rgb`/`rgba` backdrop fallbacks) + 2 P3s (explicit old-payload `PeerHostStatus` decode assertion, cleanroom test fixture). All fixed in `92da3a806bd`.
- **Round 2 (`xai/grok-4.7` xhigh, `continueFrom`, 2026-12-09, commit `92da3a806bd`)**: **`PASS`** — all 3 Round 1 P1s and all P2/P3 items verified closed with zero new P0/P1 regressions.

## Open Gaps

1. Adding a second route to an already-joined machine remains out of scope (GOAT 2 models membership via Pen mesh + `addrs`).
2. `CodeJoins::start` in `crates/goat2-host-mesh/src/code_join.rs` still delegates the account-bound refusal to Pen daemon (`pen/internal/daemon/codejoin.go:469-475`); no UI path reaches it for account-bound or loading identities (non-blocking note from C-Gate Round 2).
