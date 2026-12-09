# Pen: tell "GOAT not registered" apart from "phone not listed"

## Goal
A phone tells GOAT on its machine quitting, crashing, updating or restarting apart from the machine removing it, and
shows "pair again" only for the second (backlog `docs/backlog/P2.md` "Pen: answer no GOAT registration with a code
other than 4401", coordinator decision 2026-12-05).

## Baseline & Audit Evidence
Baseline `origin/goat2` `1eb73575367`.

- Inferred from code: `admitClient` refused a `goat2` dial with no live registration through the same plain 4401 as an
  unlisted key under an unvouched list (`pen/internal/daemon/clients.go:160-163` at `1eb73575367`); only v1.8's
  `unlisted` was ever explained.
- Inferred from code: mobile identity recovery marked a machine refused ("Removed on machine · scan QR to pair again")
  on any `ERR_PEN_REFUSED` (`apps/mobile/src/connection/penPairing.ts:305` at `1eb73575367`), so a GOAT restart
  during a lost-200 recovery parked the machine until a new pairing.
- Inferred from code: `DirectAddrCache.ObserveDial` forgot a node's cached direct addresses and refreshed relays on any
  4401 at dial (`pen/mobile/direct_addrs.go:335` at `1eb73575367`), restart included.

## Decisions
- Reuse v1.8's explained refusal with a second reason, `unregistered` (contract v1.15), sent only for the `goat2`
  name, only when no live registration exists, and only to a key that is neither a member nor a revoked member. A
  registration without its list or with an unvouched list stays the plain 4401. Close code stays 4401, so older phones
  read it as before and older nodes never send it.
- Disclosure: a caller that knows the node's `noisePub` learns whether a `goat2` registration exists; v1.8 already
  disclosed whether a vouched list exists, so this adds no key-level information.
- Live sessions a registration end closes keep their plain 4401; the client redials 3 s later and the explained dial
  answer settles the cause (no new close code).
- Client: `unregistered` is a transient "GOAT restarting" state with a 5 s recheck; `unlisted` stays the only
  blocked "pair again"; a plain 4401 at dial (older node) keeps GOAT 1 #3584's both-causes text and 30 s recheck.
- Mobile: only `ERR_PEN_UNLISTED` marks a machine removed; `unregistered` keeps cached direct addresses.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile_pen_4401_vs_not_listed` | mobile Pen 4401 lane | this change | see PR |

## Verification
- Failing first, observed: `go test ./internal/daemon/ -run Unregistered` failed with "got closed 4401 (explained \"\")"
  on both new tests before the `admitClient` change; the two new `penPairing.test.ts` cases failed with
  `penPairing.ts` reverted.
- Results for the final head are in the PR description.

## Open
- A live session still ends with a plain 4401 when its registration ends.
- Nodes older than v1.15 keep the plain 4401 until they update.
