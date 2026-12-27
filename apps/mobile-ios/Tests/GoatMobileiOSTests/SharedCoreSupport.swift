import XCTest

extension XCTestCase {
    /// Ends a test whose remaining assertions check rules that only the Rust core has. swift test on a Mac does not link the core.
    /// An iOS build never skips here: without the core its assertions fail.
    func requireSharedCore() throws {
        #if os(macOS) && !canImport(GoatClientCore)
        throw XCTSkip("Needs the shared core: run this on an iOS Simulator")
        #endif
    }
}
