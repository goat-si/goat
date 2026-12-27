import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// What a person chose on one card. Without a choice the card follows the run.
struct ThreadWorkflowCardChoice: Equatable {
    var isOpen: Bool?
    var showsAll = false

    func isOpen(_ run: FfiWorkflowRunView) -> Bool { isOpen ?? run.autoOpen }
}

/// One workflow run on a single plane: its state, where it is, and the agents that matter most.
struct ThreadWorkflowCardView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let run: FfiWorkflowRunView
    @Binding var choice: ThreadWorkflowCardChoice
    /// Nil when nothing can be stopped.
    var onStop: (() async throws -> Void)? = nil
    var onOpenAgent: ((FfiWorkflowAgent) -> Void)? = nil
    @State private var isStopping = false
    @State private var stopError: String?

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private var isOpen: Bool { choice.isOpen(run) }
    private var title: String { run.name ?? ThreadWorkflowCopy.workflow(effectiveLocale) }
    private var status: ThreadWorkflowMark { ThreadWorkflowCopy.mark(run.status, effectiveLocale) }
    private var agents: [FfiWorkflowAgent] { choice.showsAll ? run.visibleAgents + run.moreAgents : run.visibleAgents }
    /// Agents of the run that no list names.
    private var unlisted: Int { max(0, Int(run.hiddenCount) - run.moreAgents.count) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
            VStack(alignment: .leading, spacing: 8) {
                if !run.phases.isEmpty { ThreadWorkflowPhaseStrip(phases: run.phases) }
                if isOpen { openDetails } else { failures }
                if let stopError { note(stopError, ink: palette.danger.color) }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 12)
        }
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.card.color))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .padding(.bottom, ThreadWorkLogMetrics.blockBottomMargin)
        .onChange(of: run.isActive) { _, active in if !active { isStopping = false; stopError = nil } }
    }

    private var header: some View {
        HStack(spacing: 0) {
            Button { choice.isOpen = !isOpen } label: {
                HStack(spacing: 10) {
                    Image(systemName: status.symbol)
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(status.ink(palette))
                        .frame(width: 20)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(title)
                            .font(GoatL10n.font(size: 14, weight: .medium, locale: effectiveLocale))
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(2)
                        Text(summary)
                            .goatFont(.workLog)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                    }
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    ThreadDisclosureChevronView(isExpanded: isOpen, direction: .down, size: 12, color: palette.foregroundMuted.color)
                }
                .padding(.leading, 12)
                .padding(.trailing, onStop == nil ? 12 : 4)
                .padding(.vertical, 10)
                .frame(minHeight: 56)
                .contentShape(Rectangle())
            }
            .buttonStyle(ThreadWorkLogRowButtonStyle())
            .accessibilityLabel("\(title), \(summary)")
            .accessibilityValue(ThreadWorkLogCopy.disclosure(isExpanded: isOpen, effectiveLocale))
            if let onStop { stopButton(onStop) }
        }
    }

    private var summary: String {
        var parts = [status.label]
        if run.counts.total > 0 {
            parts.append(ThreadWorkflowCopy.agentsDone(run.counts.completed, run.counts.total, effectiveLocale))
        }
        if run.failureCount > 0 { parts.append(ThreadWorkflowCopy.failed(run.failureCount, effectiveLocale)) }
        return parts.joined(separator: " · ")
    }

    private func stopButton(_ stop: @escaping () async throws -> Void) -> some View {
        Button {
            isStopping = true
            stopError = nil
            Task {
                // A stop that was taken keeps the button off until the run says that it ended.
                do { try await stop() } catch {
                    isStopping = false
                    stopError = GoatCoreError.userFacingMessage(for: error)
                }
            }
        } label: {
            Image(systemName: "stop.fill")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .opacity(isStopping ? 0.4 : 1)
                .goatMinTouchTarget()
        }
        .buttonStyle(.plain)
        .disabled(isStopping)
        .padding(.trailing, 4)
        .accessibilityLabel(ThreadWorkflowCopy.stopNamed(title, effectiveLocale))
    }

    @ViewBuilder
    private var openDetails: some View {
        if choice.showsAll {
            ForEach(run.phases, id: \.index) { ThreadWorkflowPhaseRow(phase: $0) }
        } else if let phase = run.currentPhase {
            ThreadWorkflowPhaseRow(phase: phase)
        }
        if let resets = run.usageLimitResetsAt.flatMap(Self.clock) {
            note(ThreadWorkflowCopy.limitResets(resets, effectiveLocale), ink: palette.foregroundMuted.color)
        }
        if let reason = run.interruptionReason { note(reason, ink: palette.foregroundMuted.color) }
        if !agents.isEmpty {
            VStack(spacing: 0) { ForEach(agents, id: \.index) { agentRow($0) } }
        }
        if !run.moreAgents.isEmpty {
            Button { choice.showsAll.toggle() } label: {
                Text(choice.showsAll
                    ? ThreadWorkflowCopy.showLess(effectiveLocale)
                    : ThreadWorkflowCopy.showMore(run.moreAgents.count, effectiveLocale))
                    .goatFont(.workLog)
                    .fontWeight(.medium)
                    .foregroundStyle(palette.foreground.color)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(ThreadWorkLogRowButtonStyle())
        }
        if unlisted > 0, choice.showsAll || run.moreAgents.isEmpty {
            note(ThreadWorkflowCopy.notListed(unlisted, effectiveLocale), ink: palette.foregroundMuted.color)
        }
    }

    private var failures: some View {
        ForEach(run.inlineFailures, id: \.index) { failure in
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: "exclamationmark.circle").foregroundStyle(palette.danger.color).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(failure.label).foregroundStyle(palette.foreground.color).lineLimit(1)
                    Text(failure.message ?? ThreadWorkflowCopy.noReason(effectiveLocale))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(2)
                }
            }
            .goatFont(.workLog)
            .accessibilityElement(children: .combine)
        }
    }

    private func agentRow(_ agent: FfiWorkflowAgent) -> some View {
        let mark = ThreadWorkflowCopy.mark(agent.state, runIsActive: run.isActive, effectiveLocale)
        let detail = agent.error ?? agent.lastToolSummary ?? agent.lastToolName
        return Button { onOpenAgent?(agent) } label: {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: mark.symbol).foregroundStyle(mark.ink(palette)).frame(width: 18).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(agent.label)
                        .foregroundStyle(palette.foreground.color)
                        .lineSpacing(GoatTypography.hangulLineSpacing(for: agent.label, locale: effectiveLocale))
                        .lineLimit(2)
                    if let detail { Text(detail).foregroundStyle(palette.foregroundMuted.color).lineLimit(1) }
                }
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, alignment: .leading)
                Text(mark.label).foregroundStyle(mark.ink(palette)).fixedSize()
            }
            .goatFont(.workLog)
            .padding(.vertical, 6)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(ThreadWorkLogRowButtonStyle())
        .disabled(onOpenAgent == nil)
        .accessibilityHint(onOpenAgent == nil ? "" : ThreadWorkflowCopy.opensWork(effectiveLocale))
    }

    private func note(_ text: String, ink: Color) -> some View {
        Text(text)
            .goatFont(.workLog)
            .lineSpacing(GoatTypography.hangulLineSpacing(for: text, locale: effectiveLocale))
            .foregroundStyle(ink)
            .fixedSize(horizontal: false, vertical: true)
    }

    private static func clock(_ stamp: String) -> String? {
        LiveThreadRuntimeStore.parseRFC3339(stamp)?.formatted(date: .omitted, time: .shortened)
    }
}
