import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 23 lane L5: the two bugs live QA found on an iPhone (Build 22).
@MainActor
extension Build23ThreadDetailSteerSyncTests {
    // MARK: LiveQA #4, a steer stays where it was sent

    final class Log: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [[String: Any]]
        init(_ lines: [[String: Any]]) { stored = lines }
        var lines: [[String: Any]] { lock.withLock { stored } }
        func append(_ line: [String: Any]) { lock.withLock { stored.append(line) } }
    }
}
