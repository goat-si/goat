# GOAT Artifacts: sharing by link

Status: built (2026-12-25). A person at the owning machine shares one version of an artifact by a read-only link and ends
it. Reading one's own artifacts on the hosted web is a different path
([artifacts-p1d.md](./artifacts-p1d.md) section 6).

The first version of this design (2026-12-08) put copies in cloud object storage behind a separate sandbox domain. The
owning machine serves them now, from a listener of its own: nothing is uploaded, and ending a link needs no other
service. The cost is that a link opens only while that machine is online. Section 6 lists what stays open.

## 1. What a link is

- **A copy, not a mirror.** A link opens a copy of the text of version N, made when the person creates the link. Later
  versions never change it, and version retention does not touch it.
- **`g2s2` in the fragment.** The link is `<address>/share/artifact#g2s2.<claims>.<signature>`. No request carries a
  fragment, so it reaches neither the server's address log nor a `Referer`. The guest page sends it once, in an
  `Authorization` header to its own origin. The signature covers the snapshot and its expiry
  (`gateway/artifact_links.rs`). `g2s1` stays the token of thread links, and neither opens the other.
- **It ends.** After 1, 7, 30 or 90 days, when the person ends it, or when the artifact is deleted. Every later read of
  it answers the same 404 as a link that never existed. A machine keeps at most 200 live links.

## 2. What a guest reads

The guest listener (`gateway/artifact_shares/listener.rs`) serves three GET routes and answers 404 to everything else.
No route of the host is on it, so an owner can put it behind a public address.

| Route | Answer |
|---|---|
| `/share/artifact` | the page, the same for every link |
| `/api/artifacts/shared/open` | title, kind, times, and the text or a frame ticket |
| `/api/artifacts/shared/view/{ticket}` | the document of an HTML or SVG copy, for five minutes |

No answer has an artifact, version or snapshot id, a hash, a path or a machine name in it. The frame has the policy of the
host's render route (no network, opaque origin, powerful features denied) and may be framed by its own origin only.
`window.goat.storage` keeps values for as long as the page is open, and `window.goat.ai` refuses. Every read checks the
signature, the revocation list, the expiry, the copy's hash and that the artifact still exists, and fails closed.

## 3. Where the listener is

| Setting | Effect |
|---|---|
| neither | a loopback port the host keeps while a link is live: links open on this machine only |
| `GOAT2_ARTIFACTS_PUBLISH_ENDPOINT` | the owner's `https` address in front of the listener; links name it |
| `GOAT2_ARTIFACT_SHARE_LISTEN_ADDR` | `ip:port` the listener uses instead, for the owner's own proxy or network; every interface (`0.0.0.0`) only together with the public address |

The listener starts with the first link and at host start while one is live. When another program holds the kept port,
sharing answers `share_address_in_use` and keeps the port, because existing links name it. The listener starts as soon as
the port is free (tried every 15 seconds and whenever the links are listed), and until then the dialog says that the links
do not open. The listener is bound before a
copy is kept, so a failed bind leaves no copy behind. It serves 64 connections at
a time, each for at most a minute. The dialog says who can open a link: this machine, its network, or anyone.

## 4. Review before a link exists

The host scans the title and text with the approved secrets, the shared secret rules (`goat2-secret-redaction`) and a
home folder rule. The dialog shows each line that changes. `create` names the review it approves by a hash over the
source, the findings, the published title and the published text, and is refused with `redaction_review_required` when any
of them changed. An artifact that declares `ai` cannot be shared.

`create` and `revoke` run in the host's artifact write order, so a delete cannot fall between reading an artifact and
keeping a copy of it.

## 5. Who can share

Only a person in a window of the owning machine. `artifact_share` names no machine, is `LocalUiOnly` for phones and the
hosted web, and has no peer or MCP path. `host_status.artifactShares` is set for that window alone, and the viewer shows
the control only then. The control in the viewer's header carries the number of live links, and its dialog creates,
copies and ends them.

## 6. Open

- Copies served while the machine is offline (object storage and a sandbox domain) need the owner's decisions on the
  domain, quotas and private links.
- The public address has no setting in the app yet, only the environment variable.
- Agents cannot ask whether an artifact is shared.
