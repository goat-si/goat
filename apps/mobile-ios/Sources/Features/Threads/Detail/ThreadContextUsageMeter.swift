import Foundation
import Observation

struct ThreadContextUsage: Sendable, Equatable {
    static let preCompactForkThreshold = 0.65

    let usedTokens: UInt64
    let maxTokens: UInt64?
    let pressureTokens: UInt64
    let pressureMaxTokens: UInt64?
    let updatedAt: Date?

    var fraction: Double? { nil }
    var recommendsFork: Bool { false }

    static func resolve(lines: [[String: Any]], live: HostThreadUsageEvent?) -> ThreadContextUsage? { nil }
}

@Observable
@MainActor
final class ThreadContextUsageState {
    var usage: ThreadContextUsage?
    var isForking = false
}

@MainActor
extension ThreadDetailViewModel {
    private static let usageStates = NSMapTable<ThreadDetailViewModel, ThreadContextUsageState>.weakToStrongObjects()

    var contextUsageState: ThreadContextUsageState {
        if let existing = Self.usageStates.object(forKey: self) { return existing }
        let created = ThreadContextUsageState()
        Self.usageStates.setObject(created, forKey: self)
        return created
    }

    var canPreCompactFork: Bool { false }

    func refreshContextUsage() async {}

    @discardableResult
    func preCompactFork() async -> Bool { false }
}

enum ThreadContextUsageL10n {
    static func percent(_ usage: ThreadContextUsage, locale: Locale) -> String { "" }
    static func tokens(_ usage: ThreadContextUsage, locale: Locale) -> String { "" }
    static func fork(busy: Bool, locale: Locale) -> String { "" }
}
