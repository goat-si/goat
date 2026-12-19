import SwiftUI

/// Compact fleet health summary card using tabular numerals.
public struct FleetSummaryMetricsCard: View {
    @Environment(\.goatPalette) private var palette
    public let snapshot: FleetControlSnapshot

    public init(snapshot: FleetControlSnapshot) {
        self.snapshot = snapshot
    }

    public var body: some View {
        HStack(spacing: 12) {
            metricColumn(label: "Running", count: snapshot.runningAgentCount, tint: palette.statusOnline.color)
            Divider().frame(height: 30).overlay(palette.border.color)
            metricColumn(label: "Paused", count: snapshot.pausedAgentCount, tint: palette.warning.color)
            Divider().frame(height: 30).overlay(palette.border.color)
            metricColumn(label: "Active Schedules", count: snapshot.activeRoutineCount, tint: palette.foreground.color)
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity)
        .goatCardStyle(palette)
    }

    private func metricColumn(label: String, count: Int, tint: Color) -> some View {
        VStack(spacing: 2) {
            Text("\(count)")
                .font(GoatTokens.Typography.headerTitle)
                .foregroundStyle(tint)
                .goatTabularDigits()
            Text(label)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .frame(maxWidth: .infinity)
    }
}

/// Interactive agent row card with status badge and Pause/Resume reverse toggle.
public struct FleetAgentCardView: View {
    @Environment(\.goatPalette) private var palette
    public let agent: FleetAgentItem
    public let isBusy: Bool
    public let onTogglePause: () -> Void

    public init(agent: FleetAgentItem, isBusy: Bool, onTogglePause: @escaping () -> Void) {
        self.agent = agent
        self.isBusy = isBusy
        self.onTogglePause = onTogglePause
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 10) {
                Circle()
                    .fill(statusColor)
                    .frame(width: 9, height: 9)
                    .padding(.top, 6)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(agent.name)
                            .font(GoatTokens.Typography.rowTitle)
                            .foregroundStyle(palette.foreground.color)
                        Text(agent.isMyAgent ? "Mine" : agent.ownerLabel)
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(palette.groupedCard.color)
                            .clipShape(Capsule())
                    }
                    Text(agent.roleSummary)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(2)
                }
                Spacer(minLength: 6)
                Text(agent.status.rawValue)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(statusColor)
            }

            HStack {
                Text("\(agent.machineName) · \(agent.modelLabel) · \(agent.activeRunsCount) runs")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                    .lineLimit(1)
                Spacer(minLength: 8)
                GoatSecondaryButton(
                    agent.isPaused ? "Resume" : "Pause",
                    systemImage: agent.isPaused ? "play.fill" : "pause.fill",
                    isDisabled: isBusy,
                    action: onTogglePause
                )
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private var statusColor: Color {
        switch agent.status {
        case .running:
            return palette.statusOnline.color
        case .paused, .needsAttention:
            return palette.warning.color
        case .idle, .offline:
            return palette.iconMuted.color
        }
    }
}

/// Scheduled routine card with cadence, next run, last outcome, Pause/Resume, and Run Now.
public struct FleetRoutineCardView: View {
    @Environment(\.goatPalette) private var palette
    public let routine: ScheduledRoutineItem
    public let isBusy: Bool
    public let onTogglePause: () -> Void
    public let onTriggerNow: () -> Void

    public init(
        routine: ScheduledRoutineItem,
        isBusy: Bool,
        onTogglePause: @escaping () -> Void,
        onTriggerNow: @escaping () -> Void
    ) {
        self.routine = routine
        self.isBusy = isBusy
        self.onTogglePause = onTogglePause
        self.onTriggerNow = onTriggerNow
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(routine.name)
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Text(routine.status.rawValue)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(routineStatusColor)
            }

            Text("\(routine.botName) on \(routine.machineName) · \(routine.cadenceLabel)")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()

            HStack {
                Text("Next: \(routine.nextRunLabel) · Last: \(routine.lastOutcomeLabel)")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                    .lineLimit(1)
                Spacer()
            }

            HStack(spacing: 8) {
                GoatSecondaryButton(
                    routine.isPaused ? "Resume" : "Pause",
                    systemImage: routine.isPaused ? "play.fill" : "pause.fill",
                    isDisabled: isBusy,
                    action: onTogglePause
                )
                GoatPrimaryButton(
                    "Run Now",
                    systemImage: "bolt.fill",
                    isDisabled: isBusy || routine.isPaused,
                    action: onTriggerNow
                )
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private var routineStatusColor: Color {
        switch routine.status {
        case .active:
            return palette.statusOnline.color
        case .paused:
            return palette.warning.color
        case .failed:
            return palette.danger.color
        }
    }
}
