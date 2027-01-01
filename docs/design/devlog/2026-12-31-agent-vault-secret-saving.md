# Agents save and rotate Vault secrets without approval

## Goal

An agent or a bot that made or received a password, API key or token saves it in the Vault, or rotates a saved one, without an
approval card. No tool returns a saved value.

## Baseline & Audit Evidence

Base `c848569e7c`, read on 2026-12-31. `goat2` at `3e27e091ce` (#8054 and #8076 included) was merged in later that day, and `29d3ebe39d` on 2027-01-01.

- Only a person's client could write to the Vault, through `create_secret`, `rotate_secret` and `revoke_secret`
  (`crates/goat2-host-core/src/core/commands/secrets.rs`).
- `ManagedSecretsVault::revoke` checks no kind, and the kind in the list on disk can be missing after an older build rewrote it.
- `secret.fetch` refuses a secret without a site.
- A `goat_run` cell records the start of the arguments of each inner call in the thread's log, and its code can appear on an
  approval card.

## Decisions

- JUN, 2026-12-31: agents and bots save and rotate without approval. Reading a saved value back stays impossible.
- `secret.set` creates or rotates, `secret.create` refuses a used name, `secret.rotate` refuses an unknown one. A save checks that the
  run is live, the thread is not archived or in Plan mode, and the thread has personal vaults access.
- `secret.delete` uses the `settings.write` gate: direct in full access, one approval card elsewhere.
- A site is taken only for a new secret, and the site of a saved one never changes. `agentAccess` and `allowedHosts` are not accepted.
- The lookup by name, sealed policy/kind/site verification, and mutation (create/rotate or delete) execute atomically under a
  single Vault lock (`ManagedSecretsVault::save_for_agent` and `ManagedSecretsVault::delete_for_agent` in
  `crates/goat2-host-secrets/src/vault/for_agent.rs`), checking the authoritative sealed record (`open_entry_sealed`) and
  generation policy marks (`rule_that_counts`) rather than trusting the lossy display index (`managed-secrets.json`), and failing
  closed if the sealed record is missing or unreadable.
- `secret.delete` deletes atomically under that single lock without an intermediate `rotate("deleted")` write.
- The thread's run fence (`OwnedMutexGuard<()>`) stays held across the blocking Vault mutation (`in_vault_fenced`), and a
  synchronous `before_commit` check (`verify_live_write_fenced` + `personal_vaults`) re-verifies run liveness, archive status,
  and Plan mode inside the Vault lock right before committing.
- The tool texts of `secret.fetch` and `workflow.run` follow the gates of #8076: a person's full-access run goes directly, unless the
  owner's rule for the secret asks.
- JUN, 2026-12-31: agents may not rotate or delete an item that is never shared (`secret_never_shared`). They may do it with the keys of
  media and speech providers, as with any other key.
- While a person has the Vault locked, a save and a deletion answer `vault_locked` and change nothing. When the index update after
  record removal fails, the answer is `partly_deleted`. The call's id stays used, because a repeat could delete a value that a person
  saved under the name since.
- Decode errors are fixed text. The key store and the reservation map get a digest of the value. The value is also a live redaction
  value until the run ends.
- The three saving tools are refused inside `goat_run`, and their arguments leave no summary.

## Verification Proofs

Commands and results are in the pull request.

## Open Gaps

- The engine drivers, the re-read of a tool call, `call_pipeline.rs`, and `code_run.rs:279-295, 544-560` (`ephemeral_scripts`
  redaction via `goat2_contracts::redact_vault_call_text` / `is_vault_call` covering `secret[._](?:set|save|create|rotate|delete|revoke)`)
  are closed by W1-E PR 3a (#8145, Batch #26). This PR does not touch `code_run.rs` to stay conflict-free with #8145 and must land after it.
- Values under 8 bytes are not registered for live redaction, because they would be cut out of unrelated text.
- The approval card of `secret.delete` has the general settings text and does not name the secret.
- Copies of the arguments in the router's JSON are not wiped from memory. The engine's own transcript keeps what the model wrote.
