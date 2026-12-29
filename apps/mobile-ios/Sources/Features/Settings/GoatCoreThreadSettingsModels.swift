import Foundation

/// The thread settings of one computer that Settings > Threads shows (ServerSettings autoResumeLimitedThreads,
/// snoozeLimitedThreads, sidebarAutoSettleOnMerge, sidebarAutoSettleAfterDays; RN SettingsThreadsRouteScreen.tsx).
public struct SettingsThreadServerSettings: Equatable, Sendable {
    public var autoResumeLimitedThreads: Bool
    public var snoozeLimitedThreads: Bool
    public var autoSettleOnMerge: Bool
    /// Nil: inactive threads are not auto-settled.
    public var autoSettleAfterDays: Int?
    /// The phone holds settings:write on this computer.
    public var canWrite: Bool

    public init(autoResumeLimitedThreads: Bool, snoozeLimitedThreads: Bool, autoSettleOnMerge: Bool,
                autoSettleAfterDays: Int?, canWrite: Bool) {
        self.autoResumeLimitedThreads = autoResumeLimitedThreads
        self.snoozeLimitedThreads = snoozeLimitedThreads
        self.autoSettleOnMerge = autoSettleOnMerge
        self.autoSettleAfterDays = autoSettleAfterDays
        self.canWrite = canWrite
    }
}

/// Only the fields that changed (RN planMobileScopedSettingsPatch). autoSettleAfterDays .some(nil) turns it off.
public struct SettingsThreadServerSettingsPatch: Equatable, Sendable {
    public var autoResumeLimitedThreads: Bool?
    public var snoozeLimitedThreads: Bool?
    public var autoSettleOnMerge: Bool?
    public var autoSettleAfterDays: Int??

    public init(autoResumeLimitedThreads: Bool? = nil, snoozeLimitedThreads: Bool? = nil, autoSettleOnMerge: Bool? = nil,
                autoSettleAfterDays: Int?? = nil) {
        self.autoResumeLimitedThreads = autoResumeLimitedThreads
        self.snoozeLimitedThreads = snoozeLimitedThreads
        self.autoSettleOnMerge = autoSettleOnMerge
        self.autoSettleAfterDays = autoSettleAfterDays
    }

    public var isEmpty: Bool {
        autoResumeLimitedThreads == nil && snoozeLimitedThreads == nil && autoSettleOnMerge == nil && autoSettleAfterDays == nil
    }

    public func applied(to settings: SettingsThreadServerSettings) -> SettingsThreadServerSettings {
        var next = settings
        if let autoResumeLimitedThreads { next.autoResumeLimitedThreads = autoResumeLimitedThreads }
        if let snoozeLimitedThreads { next.snoozeLimitedThreads = snoozeLimitedThreads }
        if let autoSettleOnMerge { next.autoSettleOnMerge = autoSettleOnMerge }
        if let autoSettleAfterDays { next.autoSettleAfterDays = autoSettleAfterDays }
        return next
    }
}

/// Unattached clients fail honestly; Settings > Threads then shows no computer sections, as RN does without a
/// reference target (SettingsThreadsRouteScreen.tsx:93-95).
public extension GoatCoreClientProtocol {
    func loadThreadServerSettings(environmentID: String) async throws -> SettingsThreadServerSettings {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadThreadServerSettings")
    }
    func updateThreadServerSettings(environmentID: String, patch: SettingsThreadServerSettingsPatch) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateThreadServerSettings")
    }
}
