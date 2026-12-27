# Android Gradle cache size (P2)

Superseded the same day: Android builds moved to lidge with a local disk cache and left the Actions cache
([Fast Rust checks under 10 minutes](./2026-12-27-ci-fast-rust-under-10m.md), "Native app runners").

## Goal

The Android Gradle entry stops filling the repository's 10 GB Actions cache, so the entries other workflows need survive.
From the [CI speed research](./2026-12-27-ci-speed-research.md). Work class C2.

## Evidence

Save sizes in the logs of the goat2 push runs of native-android.yml (measured):

| Run | Started from | Saved |
|---|---|---:|
| 51139136984 (12-22) | nothing | 1.15 GB |
| 51188265829 | the entry above | 1.43 GB |
| 51224091378 to 51831669344, 11 saves | the entry before | 1.72 GB up to 4.99 GB |
| 51913381323 (12-26) | the entry before | 5.33 GB |

- Each of the 13 later saves restored the last entry through restore-keys, added 0.27 to 0.35 GB and saved everything.
- Each had a new key because the key hashed app/build.gradle.kts, which lists test classes and FFI exports. The version
  catalog and the wrapper did not change in that time.
- Starting from nothing cost no visible time. "Build and test" and the setup took about 41 minutes in 51139136984 and 47 and 42 in the next two.
- On 12-26 two entries held 10.3 of 14.8 GB. GitHub has evicted the older one since.

## Decisions

- Key: gradle/libs.versions.toml and the wrapper properties. The push trigger follows the key.
- Runs that save restore an exact key or nothing. Pull requests keep the fallback to an older entry, because they never save.
- New prefix v2, so nothing starts from the 5.33 GB entry.
- A dispatch on goat2 may save too. With a stable key an evicted entry would otherwise stay missing.

## Verification

- The new test in scripts/check-ci-cache-policy.test.ts passes and fails on the old workflow. actionlint 1.7.12 passes.
- The first push failed Fast Rust check (job 160880822471): scripts/ci-select-rust-crates.test.py still listed *.gradle.kts as a push path.
  The list follows the new key now. Its rule that every cache-key file is a push path is unchanged.

NOT RUN: a save with the new key. 1.15 GB is what a save from nothing took on 12-22.

## Open gaps

- goat2 pushes that only change *.gradle.kts no longer run the hour-long Android build. It was there for the cache, but it was also a
  test of goat2: two of its last 15 runs failed. ci:mobile on the pull request covers that now.
