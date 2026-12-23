import Foundation
#if canImport(WidgetKit) && os(iOS)
import WidgetKit
#endif

/// What the Subscription usage widget shows, written to the App Group by the app. Wire-compatible with
/// `WidgetSubscriptionUsageSnapshot` in `Extensions/Widget`. It holds no account names, only how many are pooled.
/// Port of `apps/mobile/src/widgets/subscriptionUsageSnapshot.ts`.
public struct UsageWidgetSnapshot: Codable, Equatable, Sendable {
    public struct Window: Codable, Equatable, Sendable {
        /// `session`, `weekly` or another host kind.
        public var kind: String?
        public var label: String
        /// Percent left, averaged over the pooled accounts.
        public var remaining: Int
        public var resetsAt: Date?
    }

    public struct Provider: Codable, Equatable, Sendable {
        public var id: String
        public var name: String
        public var accountCount: Int
        public var windows: [Window]
        /// All windows the provider reports, which can be more than `windows` holds.
        public var totalWindows: Int
        /// When the reading stops being shown. Nil while there is no dated reading.
        public var expiresAt: Date?
    }

    public static let currentVersion = 1
    static let maxAge: TimeInterval = 15 * 60
    static let maxWindows = 6

    public var version: Int = currentVersion
    public var checkedAt: Date?
    public var providers: [Provider]

    /// Nil when no Codex or Claude account is known, so a read that found nothing never replaces a good one.
    public static func make(environments: [UsageEnvironmentRecord], now: Date) -> UsageWidgetSnapshot? {
        let accounts = pooledUsageAccounts(environments, now: now)
        let providers = [UsageProviderKind.codex, .claude].compactMap { kind -> (Provider, Date?)? in
            let known = accounts.filter { $0.provider == kind }
            guard !known.isEmpty else { return nil }
            return provider(kind, accounts: known.filter { $0.status != .paused && $0.status != .reauth }, now: now)
        }
        guard !providers.isEmpty else { return nil }
        return UsageWidgetSnapshot(checkedAt: providers.compactMap(\.1).min(), providers: providers.map(\.0))
    }

    private static func provider(_ kind: UsageProviderKind, accounts: [UsageLimitAccount], now: Date) -> (Provider, Date?) {
        var result = Provider(
            id: kind.rawValue, name: kind == .claude ? "Claude" : kind.label,
            accountCount: accounts.count, windows: [], totalWindows: 0, expiresAt: nil
        )
        // One undated account leaves the pool's age unknown, and an unknown age is never shown as fresh.
        let observed = accounts.map { $0.checkedAt ?? $0.windows.compactMap(\.observedAt).min() }
        guard !observed.isEmpty, observed.allSatisfy({ $0 != nil }), let checkedAt = observed.compactMap({ $0 }).min() else {
            return (result, nil)
        }
        var pools: [(key: String, windows: [UsageLimitWindow])] = []
        for window in accounts.flatMap(\.windows) {
            let key = [window.kind ?? "", window.label].joined(separator: "|")
            if let index = pools.firstIndex(where: { $0.key == key }) { pools[index].windows.append(window) } else { pools.append((key, [window])) }
        }
        let resets = accounts.flatMap(\.windows).compactMap(\.resetsAt).filter { checkedAt < $0 }
        let expiresAt = ([checkedAt.addingTimeInterval(maxAge)] + resets).min() ?? checkedAt
        guard now < expiresAt else { return (result, checkedAt) }
        let windows = pools.map { pool -> Window in
            let left = pool.windows.map { min(100, max(0, 100 - $0.usedPercent)) }
            return Window(
                kind: pool.windows[0].kind, label: pool.windows[0].label,
                remaining: Int((left.reduce(0, +) / Double(left.count)).rounded()),
                resetsAt: pool.windows.compactMap(\.resetsAt).min()
            )
        }.sorted { $0.remaining < $1.remaining }
        // Session and Weekly always make the cut, then the tightest of the rest.
        let named = ["session", "weekly"].compactMap { kind in windows.first { $0.kind == kind } }
        let picked = (named + windows.filter { !named.contains($0) }).prefix(maxWindows)
        result.windows = picked.sorted { $0.remaining < $1.remaining }
        result.totalWindows = windows.count
        result.expiresAt = expiresAt
        return (result, checkedAt)
    }

    func encoded() throws -> Data {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        encoder.outputFormatting = [.sortedKeys]
        return try encoder.encode(self)
    }
}

public protocol UsageWidgetPublishing: Sendable {
    func publish(environments: [UsageEnvironmentRecord], now: Date)
    func clear()
}

/// Writes the snapshot into the App Group container and asks WidgetKit to redraw when it changed.
public struct AppGroupUsageWidgetPublisher: UsageWidgetPublishing {
    static let widgetKind = "GoatSubscriptionUsageWidget"

    let directory: URL
    let reload: @Sendable () -> Void

    init(directory: URL, reload: @escaping @Sendable () -> Void) {
        self.directory = directory
        self.reload = reload
    }

    /// Nil outside the iOS app, and in a build that is not provisioned for the App Group.
    public static let live: AppGroupUsageWidgetPublisher? = {
        #if canImport(WidgetKit) && os(iOS)
        guard Bundle.main.bundleURL.pathExtension == "app",
              let container = FileManager.default.containerURL(
                  forSecurityApplicationGroupIdentifier: GoatAppIdentity.current().appGroupIdentifier
              ) else { return nil }
        return AppGroupUsageWidgetPublisher(directory: container) {
            WidgetCenter.shared.reloadTimelines(ofKind: widgetKind)
        }
        #else
        return nil
        #endif
    }()

    private var fileURL: URL { directory.appendingPathComponent(GoatNativeExtensionIdentity.usageWidgetSnapshotFileName) }

    public func publish(environments: [UsageEnvironmentRecord], now: Date) {
        guard let snapshot = UsageWidgetSnapshot.make(environments: environments, now: now) else { return }
        do {
            let data = try snapshot.encoded()
            if (try? Data(contentsOf: fileURL)) == data { return }
            #if os(iOS)
            // The Lock Screen widget reads it while the phone is locked.
            try data.write(to: fileURL, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
            #else
            try data.write(to: fileURL, options: .atomic)
            #endif
            reload()
        } catch {
            GoatCoreLog.warning("Usage widget snapshot was not written: \((error as NSError).domain) (\((error as NSError).code))")
        }
    }

    public func clear() {
        guard FileManager.default.fileExists(atPath: fileURL.path) else { return }
        try? FileManager.default.removeItem(at: fileURL)
        reload()
    }
}

extension LiveGoatCoreClient {
    /// The limits the paired computers last pushed, without asking them again.
    func lastKnownUsageLimitRecords() -> [UsageEnvironmentRecord] {
        pairedEnvironmentIDsSnapshot().sorted().map { id in
            UsageEnvironmentRecord(
                id: id, label: id, enabled: true, connected: true, totals: .zero,
                limits: frames.providerAccountsStore.usageLimits(for: id, machineLabel: id)
            )
        }
    }
}
