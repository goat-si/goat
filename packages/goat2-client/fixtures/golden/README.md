# Golden wire and policy vectors

Language-neutral JSON vectors that every runtime reading the same rule must agree on. Each file is
`{ "schema": "goat2-golden/1", "domain": "<file name>", "description": "...", "vectors": [{ "name": "...", ... }] }`
and is registered in `scripts/surface-parity.json` (`golden.sets`) with the tests that read it; `pnpm check:parity`
fails when a file is unregistered, a listed test stops reading it, two vectors share a name, or a copy drifts.

| File | Rule | Read by |
|---|---|---|
| `pen-node-id.json` | A Pen node id (a phone's listed client id): 26 characters of lowercase base32 | Rust `crates/goat2-contracts/tests/golden_fixtures.rs` and `crates/goat2-pen-proto/tests/proto_protocol_vectors.rs`, TypeScript `packages/goat2-client/src/goldenFixtures.test.ts` |
| `phone-hello.json` | The first frame of a phone stream: what the host's serde rules and the phone's `decodePhoneHello` both accept, and what both read back | Rust `crates/goat2-contracts/tests/golden_fixtures.rs`, TypeScript `packages/goat2-client/src/goldenFixtures.test.ts` |

To change a rule, change it in every runtime and add the vector here in the same change (the `phone-wire-rules`
paired domain counts a new vector as the counterpart of a decoder change).

A vector belongs here only when every runtime that reads it agrees. A deliberate difference stays out and is written
down next to the code: the phone reads `protocolVersion` 0 (so it can tell the person to update the host) where the
host refuses it, and it drops a malformed `push` target where the host refuses the frame.
