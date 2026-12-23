import SwiftUI

/// A computer whose limits the person asked to check again.
public struct UsageLimitsRefreshTarget: Sendable, Equatable, Hashable {
    public let id: String
    public let label: String

    public init(id: String, label: String) {
        self.id = id
        self.label = label
    }
}

public extension UsageServiceProtocol {
    func refreshLimits(on targets: [UsageLimitsRefreshTarget]) async throws -> Set<String> {
        _ = targets
        return []
    }
}

extension ClientUsageService {
    private static let maxConcurrentLimitRefreshes = 4

    /// Asks each computer to check its providers again (RN `refreshEnvironmentLimits`, `usageLimitsRefresh.ts:16-33`) and
    /// returns the ones that could not. The host queues the new `providers` frame before it answers, so a usage read made
    /// afterwards has the new limits.
    public func refreshLimits(on targets: [UsageLimitsRefreshTarget]) async throws -> Set<String> {
        guard !targets.isEmpty else { return [] }
        let live: LiveGoatCoreClient
        do {
            live = try await mobileLiveClient(client)
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            return Set(targets.map(\.id))
        }
        return try await withThrowingTaskGroup(of: String?.self) { group in
            var remaining = targets.makeIterator()
            func enqueue() {
                guard let target = remaining.next() else { return }
                group.addTask {
                    do {
                        try await live.refreshUsageLimits(environmentID: target.id)
                        return nil
                    } catch is CancellationError {
                        throw CancellationError()
                    } catch {
                        GoatCoreLog.warning("Usage limits refresh failed: \((error as NSError).domain) (\((error as NSError).code))")
                        return target.id
                    }
                }
            }
            for _ in 0..<min(Self.maxConcurrentLimitRefreshes, targets.count) { enqueue() }
            var failed: Set<String> = []
            for try await id in group {
                if let id { failed.insert(id) }
                enqueue()
            }
            try Task.checkCancellation()
            return failed
        }
    }
}

extension LiveGoatCoreClient {
    /// Limits only: the provider models are left alone, so this stays quicker than the machine page's refresh.
    func refreshUsageLimits(environmentID: String) async throws {
        _ = try await performCanonicalRPC(
            environmentID: environmentID, method: "refresh_providers",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["refreshModels": false]), clientRequestID: UUID().uuidString
        )
    }
}

/// Names the computers whose limits are old because the last refresh failed there (RN `UsageLimitsPooled.tsx:363-368`).
struct UsageLimitsRefreshNotice: View {
    @Environment(\.goatPalette) private var palette
    let labels: [String]
    let locale: Locale

    static func text(labels: [String], locale: Locale) -> String {
        let machines = labels.joined(separator: ", ")
        return SettingsL10n.pair(
            en: "\(machines) could not refresh limits. Showing the last known values.",
            ko: "\(machines)에서 한도를 새로고침하지 못해 마지막으로 확인된 값을 표시하고 있어요.",
            locale: locale
        )
    }

    var body: some View {
        if !labels.isEmpty {
            Section {
                Text(Self.text(labels: labels, locale: locale))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.warning.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .listRowBackground(palette.card.color)
                    .accessibilityIdentifier("usage-limits-refresh-failed")
            }
        }
    }
}
