import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26 lane I8: AP-12, D3-NEW-03, D3-NEW-06, TH-11, TH-12, DM-05 and PL-03. AP-07 is in `CutoverTargetsIdentityTests`.
@MainActor
final class Build26ShellA11yIpadTests: XCTestCase {
}

// MARK: - Fixtures

final class Build26CallLog: @unchecked Sendable {
    private let lock = NSLock()
    private var calls: [(method: String, params: String)] = []
    func append(_ method: String, _ params: String) { lock.withLock { calls.append((method, params)) } }
    func reset() { lock.withLock { calls.removeAll() } }
    var methods: [String] { lock.withLock { calls.map(\.method) } }
}
