// Subscription usage widget (RN `apps/mobile/src/widgets/SubscriptionUsage.tsx`).
// Reads the snapshot `UsageWidgetSnapshot` writes to the App Group in GoatMobileiOSCore.

#if canImport(WidgetKit) && os(iOS)
import AppIntents
import SwiftUI
import WidgetKit

struct WidgetSubscriptionUsageSnapshot: Codable, Hashable, Sendable {
    struct Window: Codable, Hashable, Sendable {
        var kind: String?
        var label: String
        var remaining: Int
        var resetsAt: Date?
    }

    struct Provider: Codable, Hashable, Sendable {
        var id: String
        var name: String
        var accountCount: Int
        var windows: [Window]
        var totalWindows: Int
        var expiresAt: Date?

        /// `<` only. `Date <=` and `>=` can be missing from the Foundation of an iOS 27.2 beta.
        func isStale(at date: Date) -> Bool {
            guard let expiresAt else { return true }
            return !(date < expiresAt)
        }
    }

    var version: Int
    var checkedAt: Date?
    var providers: [Provider]

    static let supportedVersion = 1
    static let fileName = "subscription-usage-widget.json"

    static func loadFromAppGroup() -> WidgetSubscriptionUsageSnapshot? {
        guard let container = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: WidgetExtensionConstants.appGroupID
        ), let data = try? Data(contentsOf: container.appendingPathComponent(fileName)) else { return nil }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        guard let snapshot = try? decoder.decode(WidgetSubscriptionUsageSnapshot.self, from: data),
              snapshot.version == supportedVersion else { return nil }
        return snapshot
    }

    static var deepLink: URL? {
        URL(string: "\(WidgetExtensionConstants.urlScheme)://settings/usage?tab=limits")
    }

    static let placeholder: WidgetSubscriptionUsageSnapshot = {
        let now = Date()
        func provider(_ id: String, _ name: String, _ session: Int, _ weekly: Int) -> Provider {
            Provider(
                id: id, name: name, accountCount: 1,
                windows: [
                    Window(kind: "session", label: "Session", remaining: session, resetsAt: now.addingTimeInterval(7_200)),
                    Window(kind: "weekly", label: "Weekly", remaining: weekly, resetsAt: now.addingTimeInterval(259_200)),
                ],
                totalWindows: 2, expiresAt: now.addingTimeInterval(900)
            )
        }
        return WidgetSubscriptionUsageSnapshot(
            version: supportedVersion, checkedAt: now,
            providers: [provider("codex", "Codex", 72, 54), provider("claude", "Claude", 88, 61)]
        )
    }()
}

enum SubscriptionUsagePeriod: String, AppEnum {
    case both
    case session
    case weekly

    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Limits"
    static let caseDisplayRepresentations: [SubscriptionUsagePeriod: DisplayRepresentation] = [
        .both: "Both", .session: "Session", .weekly: "Weekly",
    ]
}

struct SubscriptionUsageConfiguration: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Subscription usage"
    static let description = IntentDescription(
        "Both shows Session and Weekly when available. The Lock Screen shows the tightest selected limit."
    )

    @Parameter(title: "Codex limits", default: .both)
    var codexPeriod: SubscriptionUsagePeriod

    @Parameter(title: "Claude limits", default: .both)
    var claudePeriod: SubscriptionUsagePeriod

    func period(for providerID: String) -> SubscriptionUsagePeriod {
        providerID == "claude" ? claudePeriod : codexPeriod
    }
}

struct SubscriptionUsageEntry: TimelineEntry {
    let date: Date
    let snapshot: WidgetSubscriptionUsageSnapshot?
    let configuration: SubscriptionUsageConfiguration
}

struct SubscriptionUsageProvider: AppIntentTimelineProvider {
    func placeholder(in context: Context) -> SubscriptionUsageEntry {
        SubscriptionUsageEntry(date: Date(), snapshot: .placeholder, configuration: SubscriptionUsageConfiguration())
    }

    func snapshot(for configuration: SubscriptionUsageConfiguration, in context: Context) async -> SubscriptionUsageEntry {
        let stored = WidgetSubscriptionUsageSnapshot.loadFromAppGroup()
        return SubscriptionUsageEntry(date: Date(), snapshot: context.isPreview ? stored ?? .placeholder : stored, configuration: configuration)
    }

    /// One entry now and one at each time a provider's reading expires. The app asks for a new timeline when it writes.
    func timeline(for configuration: SubscriptionUsageConfiguration, in context: Context) async -> Timeline<SubscriptionUsageEntry> {
        let now = Date()
        let snapshot = WidgetSubscriptionUsageSnapshot.loadFromAppGroup()
        let deadlines = Set((snapshot?.providers ?? []).compactMap(\.expiresAt)).filter { now < $0 }.sorted()
        let entries = ([now] + deadlines).map { SubscriptionUsageEntry(date: $0, snapshot: snapshot, configuration: configuration) }
        return Timeline(entries: entries, policy: .never)
    }
}

struct GoatSubscriptionUsageWidget: Widget {
    static let kind = "GoatSubscriptionUsageWidget"

    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: Self.kind, intent: SubscriptionUsageConfiguration.self, provider: SubscriptionUsageProvider()) { entry in
            SubscriptionUsageWidgetView(entry: entry)
                .containerBackground(.fill.tertiary, for: .widget)
                .widgetURL(WidgetSubscriptionUsageSnapshot.deepLink)
        }
        .configurationDisplayName("Subscription usage")
        .description("Subscription quotas from your connected GOAT computers.")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge, .systemExtraLarge, .accessoryRectangular])
    }
}

private struct SubscriptionUsageWidgetView: View {
    @Environment(\.widgetFamily) private var family
    let entry: SubscriptionUsageEntry

    private var isAccessory: Bool { family == .accessoryRectangular }
    private var isCompact: Bool { isAccessory || family == .systemSmall }
    private var windowLimit: Int {
        switch family {
        case .accessoryRectangular: return 1
        case .systemLarge: return 4
        case .systemExtraLarge: return 6
        default: return 2
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: isCompact ? 4 : 8) {
            if let snapshot = entry.snapshot, !snapshot.providers.isEmpty {
                if isCompact {
                    ForEach(snapshot.providers, id: \.id) { column($0) }
                } else {
                    HStack(alignment: .top, spacing: 16) {
                        ForEach(snapshot.providers, id: \.id) { column($0) }
                    }
                }
            } else {
                Text("Open GOAT to connect")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if !isAccessory {
                Spacer(minLength: 0)
                if let checkedAt = entry.snapshot?.checkedAt {
                    Text("As of \(checkedAt, format: .dateTime.month(.abbreviated).day().hour().minute())")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }

    private func column(_ provider: WidgetSubscriptionUsageSnapshot.Provider) -> some View {
        let stale = provider.isStale(at: entry.date)
        let period = entry.configuration.period(for: provider.id)
        let matching = stale ? [] : provider.windows.filter { period == .both || $0.kind == period.rawValue }
        let shown = shownWindows(matching, period: period)
        let hidden = (period == .both ? provider.totalWindows : matching.count) - shown.count
        return VStack(alignment: .leading, spacing: 2) {
            Text(provider.name)
                .font(isCompact ? .caption.bold() : .headline)
                .lineLimit(1)
            if shown.isEmpty {
                Text(stale || provider.windows.isEmpty ? "Open GOAT to refresh" : "No \(period.rawValue) limit reported")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            } else if !isCompact, provider.accountCount > 1 {
                Text("\(provider.accountCount) accounts · pooled")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            ForEach(shown, id: \.self) { row($0, provider: provider) }
            if family == .systemLarge || family == .systemExtraLarge, hidden > 0, !stale {
                Text("\(hidden) more in GOAT")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// The Lock Screen shows the tightest limit. Elsewhere Session and Weekly come first, then the tightest of the rest.
    private func shownWindows(
        _ windows: [WidgetSubscriptionUsageSnapshot.Window], period: SubscriptionUsagePeriod
    ) -> [WidgetSubscriptionUsageSnapshot.Window] {
        let tightestFirst = windows.sorted { $0.remaining < $1.remaining }
        guard !isAccessory, period == .both else { return Array(tightestFirst.prefix(windowLimit)) }
        let named = ["session", "weekly"].compactMap { kind in windows.first { $0.kind == kind } }
        return Array((named + tightestFirst.filter { !named.contains($0) }).prefix(windowLimit))
    }

    private func row(_ window: WidgetSubscriptionUsageSnapshot.Window, provider: WidgetSubscriptionUsageSnapshot.Provider) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            HStack(spacing: 4) {
                Text(window.label)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                Spacer(minLength: 4)
                Text("\(window.remaining)% left")
                    .fontWeight(.semibold)
                    .monospacedDigit()
                    .foregroundStyle(window.remaining <= 10 ? AnyShapeStyle(.red) : AnyShapeStyle(.primary))
                    .layoutPriority(1)
            }
            .font(.caption2)
            ProgressView(value: Double(window.remaining), total: 100)
                .progressViewStyle(.linear)
                .tint(.primary)
            if family == .systemLarge || family == .systemExtraLarge, let resetsAt = window.resetsAt {
                Text("\(entry.date < resetsAt ? "Next reset" : "Reset") \(resetsAt, format: .dateTime.month(.abbreviated).day().hour().minute())")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(provider.name), \(window.label), \(window.remaining) percent remaining")
    }
}
#endif
