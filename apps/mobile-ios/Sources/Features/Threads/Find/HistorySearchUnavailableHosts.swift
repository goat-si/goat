import SwiftUI

/// A computer that did not answer a search (`UnavailableSearchHost`, `crates/goat2-contracts/src/thread_search.rs`).
public struct HistorySearchUnavailableHost: Sendable, Equatable, Hashable, Identifiable {
    public var host: String
    public var name: String
    public var timedOut: Bool
    public var id: String { host }

    public init(host: String, name: String, timedOut: Bool) {
        self.host = host
        self.name = name
        self.timedOut = timedOut
    }

    public func line(locale: Locale = GoatL10n.activeLocale) -> String {
        if timedOut {
            return FindL10n.isKorean(locale)
                ? "\(name)이(가) 제때 응답하지 않아 결과가 빠졌을 수 있습니다." : "\(name) did not answer in time. Its results may be missing."
        }
        return FindL10n.isKorean(locale)
            ? "\(name)이(가) 오프라인이라 결과가 빠졌습니다." : "\(name) is offline. Its results are missing."
    }

    static func list(fromRawJSON raw: String?) -> [Self] {
        guard let raw, let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return [] }
        return list(from: LiveDevSurfacesCodec.unwrapObject(raw, keys: ["searchThreads"]) ?? root)
    }

    static func list(from body: [String: Any]) -> [Self] {
        var seen = Set<String>()
        return (body["unavailableHosts"] as? [[String: Any]] ?? []).compactMap { row in
            guard let host = (row["host"] as? String)?.trimmedNonEmpty, seen.insert(host).inserted else { return nil }
            return Self(host: host, name: (row["name"] as? String)?.trimmedNonEmpty ?? host, timedOut: row["reason"] as? String == "timed_out")
        }
    }
}

struct HistorySearchUnavailableHostsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let hosts: [HistorySearchUnavailableHost]

    var body: some View {
        if !hosts.isEmpty {
            VStack(alignment: .leading, spacing: 4) {
                ForEach(hosts) { host in
                    Text(host.line(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        .font(.system(size: 14))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// The computers missing from the last Threads search for a query.
protocol ThreadSearchGapsReading: Sendable {
    func searchUnavailableHosts(query: String) -> [HistorySearchUnavailableHost]
}

extension LiveGoatCoreClient: ThreadSearchGapsReading {
    func searchUnavailableHosts(query: String) -> [HistorySearchUnavailableHost] {
        frames.threadList.searchGaps(query: query.trimmingCharacters(in: .whitespacesAndNewlines))
    }
}

extension CutoverGatedGoatCoreClient: ThreadSearchGapsReading {
    func searchUnavailableHosts(query: String) -> [HistorySearchUnavailableHost] {
        (readyForwardingTarget as? any ThreadSearchGapsReading)?.searchUnavailableHosts(query: query) ?? []
    }
}

extension DeferredLiveGoatCoreClient: ThreadSearchGapsReading {
    func searchUnavailableHosts(query: String) -> [HistorySearchUnavailableHost] {
        (resolvedClientIfReady() as? any ThreadSearchGapsReading)?.searchUnavailableHosts(query: query) ?? []
    }
}
