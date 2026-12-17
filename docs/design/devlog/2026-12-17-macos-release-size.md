# macOS release size on Apple silicon

At `c4cd423907fc5979bfb01af3fe264875222c1eaf`, the arm64 app built a universal Computer Use helper. Selecting the existing arm64 build saves 65,159,168 bytes in a local ad-hoc build.

## Helper measurements

The macOS workflow requires arm64 at `.github/workflows/goat2-release.yml:573–579`. The call at `scripts/build-dev-app.sh:961` omitted the architecture. The existing builder at `scripts/build-computer-use-helper.sh:262–270,286–315,462–480` keys its cache by architecture, thins the two pinned executables before signing and compiles the matching Swift launcher. The standalone default stays universal. GOAT 1 also selected the artifact architecture at `scripts/desktop-artifact-computer-use.ts:315–329` on `bd37d35b333b`. No code was copied.

Observed regular file sizes in bytes from two isolated runs of `scripts/build-computer-use-helper.sh --ad-hoc --cua-driver <extracted-driver> --arch <arch>`. Both used the same archive verified against `crates/goat2-host-cua/src/cua/pin.rs:29–32`. The Dev signature and plist differ from a notarized Nightly.

| File | Universal | arm64 |
| --- | ---: | ---: |
| cua-driver | 118,026,608 | 57,176,432 |
| cua-cursor-theme | 5,461,824 | 2,578,240 |
| Swift launcher | 2,760,896 | 1,335,488 |
| Icon, notices, plist and signature resources | 184,666 | 184,666 |
| Entire helper | 126,433,994 | 61,274,826 |

Both passed `codesign --verify --strict --deep`, nested binary verification, `lipo -archs`, driver version `0.73.1-goat.15` and byte comparisons for both notices. The app script's `cu_helper_check` passed after stamping and sealing a scratch outer app for each build. No change to entitlements, team requirements, attestation or TCC identity.
