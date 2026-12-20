# iOS parity pass 11: draft files

- Base: `29237a2825` on `origin/goat2_native_ios_trunk`.
- P11N-12: draft file browsing uses the selected worktree path, falling back to the project root. Red commit `e8721017aa` failed `testFilesContextBuiltFromActiveDraftAndNilWithoutProject`: project root was returned instead of `/workspace/branch`. Fix `cc17c729e9` passed the same test.
- `swift build --build-tests -Xswiftc -warnings-as-errors`: passed. `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings before this devlog.
- NOT RUN: remaining parity rows and full final-head gates.
