import SwiftUI

/// Takes the composer's place in a provider's own subagent, which cannot take messages (RN ProviderSubagentBar.tsx).
struct ProviderSubagentBar: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let modelLabel: String
    let run: ThreadFeedRun?
    let onOpenWork: (() -> Void)?
    let onOpenParent: (() -> Void)?

    static func status(_ run: ThreadFeedRun?, now: Date, isKorean: Bool) -> String {
        guard let run else { return isKorean ? "시작하는 중" : "Starting" }
        let label = switch run.status {
        case .running: isKorean ? "작업 중" : "Working"
        case .completed: isKorean ? "완료" : "Completed"
        case .failed: isKorean ? "실패" : "Failed"
        default: isKorean ? "중지됨" : "Stopped"
        }
        guard run.status == .running || run.status == .completed, let start = run.startedAt,
              let end = run.status == .running ? now : run.completedAt else { return label }
        let elapsed = Duration.seconds(max(1, end.timeIntervalSince(start).rounded(.down)))
            .formatted(.units(allowed: [.hours, .minutes, .seconds], width: .narrow))
        return run.status == .running || isKorean ? "\(label) \(elapsed)" : "\(label) in \(elapsed)"
    }

    var body: some View {
        let isKorean = GoatL10n.isKoreanLocale(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        HStack(spacing: 14) {
            TimelineView(.periodic(from: .now, by: run?.status == .running ? 1 : 3_600)) { context in
                let status = Self.status(run, now: context.date, isKorean: isKorean)
                VStack(alignment: .leading, spacing: 2) {
                    Text(modelLabel)
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text("\(status) · \(isKorean ? "스스로 실행됩니다" : "Runs on its own")")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                .lineLimit(1)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(isKorean
                    ? "\(modelLabel) 서브에이전트, \(status). 스스로 실행되며 메시지를 받을 수 없습니다."
                    : "\(modelLabel) subagent, \(status). It runs on its own and cannot take messages.")
            }
            Spacer(minLength: 0)
            if let onOpenWork { button(isKorean ? "작업" : "Work", action: onOpenWork) }
            if let onOpenParent { button(isKorean ? "상위 스레드 열기" : "Open parent", action: onOpenParent) }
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
