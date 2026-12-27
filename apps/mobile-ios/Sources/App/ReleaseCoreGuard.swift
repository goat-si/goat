// The Rust core in Vendor/ is not in git. Package.swift leaves it out when it is missing, so that swift test and Debug builds work
// without it, and every place that uses it has a stand-in. A Release app of that kind opens and never reaches a computer
// (GoatAppBootstrap logs "GoatClientCore UniFFI module not linked"), so a Release build for iOS stops here.
#if os(iOS) && !DEBUG && !canImport(GoatClientCore)
#error("Release build without the Rust core. Run native/goat-pen-rs/scripts/build-goat-pen-rs.sh ios, then apps/mobile-ios/scripts/sync-goat-client-core.sh, and generate the project again.")
#endif
