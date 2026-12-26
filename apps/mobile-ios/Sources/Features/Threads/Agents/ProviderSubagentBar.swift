import SwiftUI

/// Takes the composer's place in a provider's own subagent, which cannot take messages (RN ProviderSubagentBar.tsx).
struct ProviderSubagentBar: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let modelLabel: String
    let run: ThreadFeedRun?
    let onOpenWork: (() -> Void)?
    let onOpenParent: (() -> Void)?

    static func status(_ run: ThreadFeedRun?, now: Date, locale: Locale) -> String {
        guard let run else { return GoatL10n.sourceText("Starting", locale: locale) }
        let label = switch run.status {
        case .running: GoatL10n.sourceText("Working", locale: locale)
        case .completed: GoatL10n.sourceText("Completed", locale: locale)
        case .failed: GoatL10n.sourceText("Failed", locale: locale)
        default: GoatL10n.sourceText("Stopped", locale: locale)
        }
        guard run.status == .running || run.status == .completed, let start = run.startedAt,
              let end = run.status == .running ? now : run.completedAt else { return label }
        let elapsed = Duration.seconds(max(1, end.timeIntervalSince(start).rounded(.down)))
            .formatted(.units(allowed: [.hours, .minutes, .seconds], width: .narrow).locale(locale))
        return run.status == .running ? "\(label) \(elapsed)" : GoatL10n.sourceText("Completed in \(elapsed)", locale: locale)
    }

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        HStack(spacing: 14) {
            ThreadSecondTicker(isRunning: run?.status == .running) { now in
                let status = Self.status(run, now: now, locale: language)
                VStack(alignment: .leading, spacing: 2) {
                    Text(modelLabel)
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text("\(status) · \(GoatL10n.sourceText("Runs on its own", locale: language))")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                .lineLimit(1)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(GoatL10n.sourceText(
                    "\(modelLabel) subagent, \(status). It runs on its own and cannot take messages.", locale: language))
            }
            Spacer(minLength: 0)
            if let onOpenWork { button(GoatL10n.sourceTextInContext("agent", "Work", locale: language), action: onOpenWork) }
            if let onOpenParent { button(GoatL10n.sourceText("Open parent", locale: language), action: onOpenParent) }
        }
        .padding(.leading, 16)
        .padding(.trailing, 14)
        .padding(.vertical, 6)
        .background(RoundedRectangle(cornerRadius: 20, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
    }

    private func button(_ title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
