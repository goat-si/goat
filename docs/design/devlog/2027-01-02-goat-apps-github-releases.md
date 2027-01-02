# GOAT Apps from GitHub releases

## Goal

A person, or an agent of theirs, installs a GOAT app from the zip file of a GitHub release, and updates it from release to
release. The code that runs is exactly the code that was previewed. Apps from a commit or a folder work as before.

## Baseline & Audit Evidence

Baseline `4dff6d40091` (2027-01-02). GOAT 1 has no apps, so there is no v1 behaviour to compare.

- Inferred from code: `GoatAppOrigin` is untagged, so a row with `owner`, `repo` and `commitSha` is read as a commit
  whatever else it holds. The release variant therefore comes first.
- Inferred from code: `ZipArchive` of `zip` 9.9.0 keeps its entries by name and drops all but one of several entries with
  the same name. `has_duplicate_names` is the only way to see that it happened.
- Inferred from code: `goat2-host-mcp-dispatch/src/goat_apps.rs` releases the run of the agent during
  `install_github` and `update_sha` only.

## Decisions

| Decision | Why |
|---|---|
| The SHA-256 of the file is the pin, and the tag is only its name | An author can move a tag and replace a file |
| `SCHEMA_VERSION` stays 1 | The source is JSON in a column that is already there. An older GOAT reads a release with a commit as that commit, and leaves out a release without one until GOAT is updated |
| The digest comes from `SHA256SUMS`, or from GitHub's own digest. When the sums are there they must name the file exactly once, and both must agree | A sums file that leaves the app out is a mistake of the release, and hiding it would weaken the check |
| `target` and `commitSha` are what the release names as its target | Nothing proves that a file was built from a commit, so neither is used in a check |
| No `assetName`: the one file `<id>-<tag>.zip`, and its manifest must have that id | Guessing between two apps could install the wrong one |
| An update between versions of which one is not SemVer counts as a downgrade | They cannot be compared, so the person says `allowDowngrade` |
| Public releases are read without an account, from the address a browser uses. The account of this machine is asked when GitHub shows nobody such a release, or takes no more requests without an account | A token is sent to the API only when it is needed, never to where the files are. A public download costs no request of the API |
| `AppSource` has default methods that refuse releases | Sources without releases, as in tests, stay as they are |

## Interfaces for the window

`POST /api/apps/rpc/{op}` with the UI token, and `goat_apps.<op>` for agents:

- `preview_release {repoUrl, tag?, assetName?}` gives `{preview}` with `source`, `manifest`, `bundleId`, `bundleBytes`,
  `files`, `skippedFiles`, `releaseTag`, `assetName`, `assetSha256` and, if known, `commitSha`. When the app is installed from
  the same repository there is also `updateDiff` with `fromVersion`, `toVersion`, `fromBundleId`, `isDowngrade`,
  `hasOwnChanges`, and the added, changed and removed files and tools and `addedPermissions`.
- `install_release {repoUrl, tag, assetName, assetSha256, bundleId}`, every field required.
- `update_release {appId, tag, assetName, assetSha256, bundleId, allowDowngrade?}`.

HTTP 409 has the codes `asset_digest_mismatch`, `bundle_changed`, `asset_checksum_missing`, `asset_checksums_disagree`,
`remix_active`, `version_downgrade` and `already_installed`.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/goat-apps-github-release-distribution` | this entry | see the branch, not merged |

## Verification Proofs

See the pull request for the commands and their results on its head.

## Open Gaps

- An agent's other calls in the same run wait while `install_release` or `update_release` downloads. The list in
  `goat2-host-mcp-dispatch/src/goat_apps.rs` (`for_owner`) has to name both, as it does `install_github`.
- The window does not offer releases yet.
