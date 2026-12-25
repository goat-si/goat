// GOAT 2 Native WidgetKit & ActivityKit Live Activity extension bundle.
// Target: `GOAT2NativeWidgets` (`si.goat.goat2.native.widgets`, App Group `group.si.goat.goat2.native`).

#if canImport(WidgetKit) && os(iOS)
import ActivityKit
import SwiftUI
import WidgetKit

@main
struct GOAT2NativeWidgetBundle: WidgetBundle {
    var body: some Widget {
        GoatAgentStatusWidget()
        GoatSubscriptionUsageWidget()
        GoatAgentActivityLiveActivity()
    }
}

// MARK: - Home & Lock Screen Agent Status Widget

private struct GoatAgentStatusEntry: TimelineEntry {
    let date: Date
    let activity: WidgetAgentActivityContent?
}

private struct GoatAgentStatusProvider: TimelineProvider {
    func placeholder(in context: Context) -> GoatAgentStatusEntry {
        GoatAgentStatusEntry(
            date: Date(),
            activity: WidgetAgentActivityContent(
                title: "GOAT",
                subtitle: "Agent work in progress",
                activeCount: 1,
                updatedAt: Date(),
                activities: [
                    WidgetAgentActivityRow(
                        environmentID: "preview",
                        threadID: "preview-1",
                        projectTitle: "goat",
                        threadTitle: "Reviewing build checks",
                        modelTitle: "",
                        phase: .running,
                        status: "Working",
                        updatedAt: Date(),
                        deepLink: "/threads/preview/preview-1"
                    ),
                ]
            )
        )
    }

    func getSnapshot(in context: Context, completion: @escaping (GoatAgentStatusEntry) -> Void) {
        let now = Date()
        let snapshot = WidgetAppGroupSnapshot.loadFromAppGroup(now: now)
        completion(GoatAgentStatusEntry(date: now, activity: snapshot?.activity))
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<GoatAgentStatusEntry>) -> Void) {
        let now = Date()
        let snapshot = WidgetAppGroupSnapshot.loadFromAppGroup(now: now)
        let entry = GoatAgentStatusEntry(date: now, activity: snapshot?.activity)
        let nextRefresh = snapshot?.expiresAt ?? now.addingTimeInterval(900)
        completion(Timeline(entries: [entry], policy: .after(max(now.addingTimeInterval(60), nextRefresh))))
    }
}

private struct GoatAgentStatusWidget: Widget {
    let kind = "GoatAgentStatusWidget"

    var body: some WidgetConfiguration {
        StaticConfiguration(kind: kind, provider: GoatAgentStatusProvider()) { entry in
            GoatAgentStatusWidgetView(entry: entry)
                .containerBackground(.fill.tertiary, for: .widget)
        }
        .configurationDisplayName("GOAT Activity")
        .description("Monitor active agent runs and approvals from your paired computers.")
        .supportedFamilies([.systemSmall, .systemMedium, .accessoryRectangular])
    }
}

private struct GoatAgentStatusWidgetView: View {
    @Environment(\.widgetFamily) private var family
    let entry: GoatAgentStatusEntry

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: "terminal")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(.primary)
                Text(headerTitle)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                Spacer(minLength: 0)
            }
            if let rows = entry.activity?.activities, !rows.isEmpty {
                let limit = family == .systemSmall ? 2 : (family == .accessoryRectangular ? 1 : 3)
                ForEach(rows.prefix(limit)) { row in
                    HStack(spacing: 6) {
                        Image(systemName: row.phase.symbolName)
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(row.phase.color)
                        Text(row.threadTitle)
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                        Spacer(minLength: 4)
                        Text(row.status)
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(row.phase.color)
                            .lineLimit(1)
                    }
                }
            } else {
                Text("Open GOAT to connect")
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
            Spacer(minLength: 0)
        }
        .widgetURL(entry.activity?.resolvedDeepLinkURL())
    }

    private var headerTitle: String {
        guard let activity = entry.activity else { return "GOAT" }
        if !activity.activities.isEmpty && activity.activities.allSatisfy({ $0.phase == .stale }) {
            return "Out of date"
        }
        if activity.activeCount == 0 {
            return "GOAT · Idle"
        }
        return activity.activeCount == 1 ? "1 active agent" : "\(activity.activeCount) active agents"
    }
}

// MARK: - Lock Screen & Dynamic Island Live Activity

private struct GoatAgentActivityLiveActivity: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: GoatAgentActivityAttributes.self) { context in
            let state = context.isStale ? context.state.staleProjection() : context.state
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    Image(systemName: "terminal")
                        .font(.system(size: 13, weight: .semibold))
                    Text(bannerHeadline(for: state, isStale: context.isStale))
                        .font(.system(size: 13, weight: .semibold))
                        .lineLimit(1)
                    Spacer(minLength: 0)
                }
                GoatAgentActivityRows(state: state, maxRows: 4, maxHeight: 108)
            }
            .padding(14)
            .widgetURL(state.resolvedDeepLinkURL())
        } dynamicIsland: { context in
            let state = context.isStale ? context.state.staleProjection() : context.state
            let hero = state.activities.first(where: \.phase.needsAttention)
                ?? state.activities.first(where: { $0.phase == .failed })
                ?? state.activities.first
            return DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    HStack(spacing: 4) {
                        Image(systemName: "terminal")
                            .font(.system(size: 13, weight: .semibold))
                        Text(state.activeCount > 0 ? "\(state.activeCount)" : "Done")
                            .font(.system(size: 13, weight: .semibold))
                    }
                }
                DynamicIslandExpandedRegion(.trailing) {
                    if let hero {
                        Text(hero.status)
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(hero.phase.color)
                    }
                }
                DynamicIslandExpandedRegion(.bottom) {
                    GoatAgentActivityRows(state: state, maxRows: 3, maxHeight: 100)
                    .widgetURL(state.resolvedDeepLinkURL())
                }
            } compactLeading: {
                Image(systemName: "terminal")
                    .font(.system(size: 12, weight: .semibold))
            } compactTrailing: {
                Image(systemName: hero?.phase.symbolName ?? "circle.dashed")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle((hero?.phase ?? .running).color)
            } minimal: {
                Image(systemName: hero?.phase.symbolName ?? "terminal")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle((hero?.phase ?? .running).color)
            }
            .widgetURL(state.resolvedDeepLinkURL())
        }
    }

    private func bannerHeadline(for state: WidgetAgentActivityContent, isStale: Bool) -> String {
        if state.activeCount == 0 {
            return state.activities.contains(where: { $0.phase == .failed })
                ? "Agent work failed"
                : "Agent work completed"
        }
        if isStale {
            return "Agent status out of date"
        }
        return state.activeCount == 1 ? "1 active agent" : "\(state.activeCount) active agents"
    }
}
#endif
