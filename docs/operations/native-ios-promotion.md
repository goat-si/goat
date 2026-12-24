# Promoting a native iOS build

`.github/workflows/native-ios-promote.yml` adds one TestFlight build that is already uploaded to one tester group. It does
not archive, upload or submit a build for Beta App Review.

## One-time setup (owner)

Until all of this exists, a real run is refused and a dry run checks only the tag, the commit and the native iOS job.

1. Create the environment `goat2-ios-promote`. Under deployment branches and tags, add exactly one rule, the tag pattern
   `goat2-ios-v*`. Add at least one required reviewer.
2. Add a tag ruleset for `goat2-ios-v*` so that only maintainers can create, move or delete these tags.
3. Create an App Store Connect API key with the App Manager role. Store it as the secrets `ASC_KEY_ID`, `ASC_ISSUER_ID` and
   `ASC_PRIVATE_KEY` (the `.p8` text) in that environment only, never as repository secrets.
4. Set the repository variable `GOAT2_IOS_PROMOTE` to `true`. Any other value turns promotion off.

The environment rules are what protects the key. Anyone who can push a branch can edit a copy of the workflow, and GitHub
gives that copy no secrets because its ref does not match the tag rule.

## Promote a build

1. Wait until the build is processed in App Store Connect. For an external group it must already be approved for testing.
2. Tag the `goat2` commit that declares this version and build in `apps/mobile-ios/project.yml`, for example
   `goat2-ios-v1.0.0-b31`, and push the tag.
3. Run `native-ios.yml` on the tag. Its full build and test job must pass on that commit.
4. Run the promotion on the tag as a dry run: `gh workflow run native-ios-promote.yml --ref goat2-ios-v1.0.0-b31 -f beta_group="<group>"`.
   The summary shows the build, its upload time, the audience and whether testers are notified.
5. Compare the build id and upload time with the archive you mean. App Store Connect does not record the commit, so the tag
   proves only the version and build number.
6. Run it again with `-f dry_run=false` and approve the deployment.

Running it twice is safe. A build that is already in the group is reported and nothing is sent.
