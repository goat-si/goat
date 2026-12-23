#!/usr/bin/env bash
# Compiles the thread feed's pure Swift core (model, policies, Markdown) with its fixture checks and runs them on this
# Mac. Needs only the Command Line Tools' swiftc. The UIKit views are covered by GoatMobileKitTests.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
core="$here/../../Packages/GoatMobileKit/Sources/GoatThreadFeedCore"
build="$(mktemp -d)"
trap 'rm -rf "$build"' EXIT

# FeedLinkTarget is pure Swift inside a UIKit file, so only that type is compiled.
{ echo "import Foundation"; sed -n '/^enum FeedLinkTarget/,/^}/p' "$core/FeedMarkdownView.swift"; } >"$build/FeedLinkTarget.swift"

swiftc -D GOAT_FEED_TEST -parse-as-library -swift-version 5 \
  "$core/FeedModel.swift" "$core/FeedPolicies.swift" "$core/FeedMarkdown.swift" "$build/FeedLinkTarget.swift" \
  "$here/FeedCoreTests.swift" "$here/TestFeedReducerBackend.swift" "$here/Runner.swift" \
  -o "$build/feed-tests"
"$build/feed-tests" "$here/fixtures"
