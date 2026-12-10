# Claude native Windows test fixes

Base: 70046526bd4963f730b3769e18935b2ee42d4611. Branch: goat/8b9a930a.

- Discovery fixtures assumed HOME and embedded unescaped Windows paths in JSON. Project-scoped discovery compared canonical and noncanonical Windows paths. Fixes: a68f6870ad, e783e72923. RED `cargo test -p goat2-engine-claude --test skill_discovery --no-fail-fast`: 10 failures; intermediate run 5 failures; GREEN: 10 passed.
- Glob fixture used an invalid Windows asterisk; bracket glob remains: 11daf1ec75. RED combined target run: InvalidFilename 123; GREEN targeted test: 1 passed.
- Skill dispatch expectation used mixed path separators; redaction fixture inserted an unescaped path into JSON: 9a4f62ed4b, c9e235293c. RED combined target run: both failed; GREEN targeted tests: 1 passed each.
- Fake CLI did not close stdin on Windows: 60df57630f. RED combined target run: Accepted; GREEN targeted test: 1 passed.
- Host token probe used a Unix shell script on Windows: c5586ea8d5. RED combined target run: Unknown instead of Authenticated; GREEN targeted test: 1 passed.
- `cargo test -p goat2-engine-claude --no-fail-fast -- --quiet`: exit 0, two existing real-Claude tests ignored; all executed tests passed.
- `cargo clippy -p goat2-engine-claude --all-targets --no-deps -- -D warnings`: exit 0.
- `cargo fmt --check`: failed OS error 206 (command line too long); `cargo fmt -p goat2-engine-claude --check`: exit 0 on final code.
- NOT RUN: real Claude tests (existing ignored tests require a real CLI and a paid signed-in call); load proof; Windows FP preflight (FP_HOME unavailable).
