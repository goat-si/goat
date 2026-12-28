import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The background work whose end started a turn (`input.accepted.trigger`).
struct ThreadWakeTrigger: Sendable, Equatable, Hashable {
    let workflowName: String?
    let status: FfiWorkflowRunStatus
    let completedAgents: UInt32?
    let failedAgents: UInt32?

    init?(line: [String: Any]) {
        guard line["type"] as? String == "input.accepted", let trigger = line["trigger"] as? [String: Any] else { return nil }
        workflowName = (trigger["workflowName"] as? String)?.feedTrimmedNonEmpty
        completedAgents = (trigger["completedAgents"] as? NSNumber)?.uint32Value
        failedAgents = (trigger["failedAgents"] as? NSNumber)?.uint32Value
        status = switch trigger["status"] as? String {
        case "queued": .queued
        case "running": .running
        case "completed": .completed
        case "failed": .failed
        case "interrupted": .interrupted
        case "cancelled": .cancelled
        default: .unknown
        }
    }

    func label(_ locale: Locale) -> String {
        var parts = [ThreadWorkflowCopy.continuedAfter(workflowName ?? ThreadWorkflowCopy.backgroundWork(locale), locale)]
        parts.append(ThreadWorkflowCopy.mark(status, locale).label)
        if let failedAgents, failedAgents > 0 { parts.append(ThreadWorkflowCopy.failed(failedAgents, locale)) }
        // A line that wraps keeps the dot at its end.
        return parts.joined(separator: "\u{00A0}· ")
    }
}

extension ThreadMessageItem {
    func woken(by line: [String: Any]?) -> ThreadMessageItem {
        guard let line, let trigger = ThreadWakeTrigger(line: line) else { return self }
        var copy = self
        copy.wake = trigger
        return copy
    }
}

/// Says why a turn began that nobody asked for. The input itself is written for the model.
struct ThreadWakeDividerView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let trigger: ThreadWakeTrigger

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        HStack(spacing: 12) {
            line
            Label(trigger.label(effectiveLocale), systemImage: ThreadWorkflowCopy.mark(trigger.status, effectiveLocale).symbol)
                .goatFont(.workLog)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(2)
                .multilineTextAlignment(.center)
                .layoutPriority(1)
            line
        }
        .padding(.vertical, 10)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(trigger.label(effectiveLocale))
    }

    private var line: some View {
        palette.border.color.frame(minWidth: 16, maxWidth: .infinity).frame(height: GoatTokens.Layout.hairlineWidth)
    }
}
