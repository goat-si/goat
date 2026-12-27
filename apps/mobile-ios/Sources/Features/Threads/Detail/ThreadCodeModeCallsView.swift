import SwiftUI

/// The calls a Code Mode cell made (`apps/web/src/components/chat/CodeModeInnerCallsCard.tsx`): one line each with its
/// status, its error and its time. A line with arguments or a result opens.
struct ThreadCodeModeCallsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let calls: ThreadCodeModeCalls
    @State private var openCalls: Set<Int> = []

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(calls.calls) { call in
                if call.hasDetail {
                    Button {
                        if openCalls.remove(call.id) == nil { openCalls.insert(call.id) }
                    } label: {
                        line(call)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(accessibilityLabel(call))
                    .accessibilityValue(ThreadWorkLogCopy.disclosure(isExpanded: openCalls.contains(call.id), effectiveLocale))
                } else {
                    line(call).accessibilityElement(children: .ignore).accessibilityLabel(accessibilityLabel(call))
                }
                if openCalls.contains(call.id) { detail(call) }
            }
            if calls.total > calls.calls.count {
                Text(GoatL10n.sourceText(
                    "Showing \(calls.calls.count) of \(calls.total) calls", ko: "호출 \(calls.total)개 중 \(calls.calls.count)개 표시", locale: effectiveLocale
                ))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.vertical, 4)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func line(_ call: ThreadCodeModeCall) -> some View {
        HStack(spacing: 8) {
            mark(call.status).frame(width: 8, height: 8).accessibilityHidden(true)
            Text(call.label).font(.footnote).foregroundStyle(palette.foreground.color).lineLimit(1)
            if let note = note(call) {
                Text(note.text).font(.caption).foregroundStyle(note.isFailure ? palette.danger.color : palette.foregroundMuted.color).lineLimit(1)
            }
            Spacer(minLength: 4)
            if let time = Self.duration(call.durationMs) {
                Text(time).font(.caption).monospacedDigit().foregroundStyle(palette.foregroundMuted.color)
            }
            if call.hasDetail {
                ThreadDisclosureChevronView(isExpanded: openCalls.contains(call.id), direction: .down, size: 10, color: palette.foregroundMuted.color)
            }
        }
        .frame(minHeight: ThreadWorkLogMetrics.expandableRowMinHeight)
        .contentShape(Rectangle())
    }

    @ViewBuilder
    private func mark(_ status: ThreadCodeModeCall.Status) -> some View {
        switch status {
        case .running: Circle().fill(palette.focus.color)
        case .failed: Circle().fill(palette.danger.color)
        case .needsHuman: Circle().strokeBorder(palette.warning.color, lineWidth: 1.5)
        case .stopped: RoundedRectangle(cornerRadius: 2).fill(palette.foregroundMuted.color)
        case .completed: Circle().fill(palette.border.color)
        }
    }

    private func note(_ call: ThreadCodeModeCall) -> (text: String, isFailure: Bool)? {
        switch call.status {
        case .failed: (call.errorCode ?? GoatL10n.sourceText("Failed", ko: "실패", locale: effectiveLocale), true)
        case .needsHuman: (GoatL10n.sourceText("Waiting for you", ko: "응답 대기", locale: effectiveLocale), false)
        case .running: (GoatL10n.sourceText("Running", ko: "실행 중", locale: effectiveLocale), false)
        case .stopped: (GoatL10n.sourceText("Stopped", ko: "중지됨", locale: effectiveLocale), false)
        case .completed: nil
        }
    }

    private func detail(_ call: ThreadCodeModeCall) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if let arguments = call.arguments {
                block(GoatL10n.sourceText("Arguments", ko: "인수", locale: effectiveLocale), arguments, font: .caption.monospaced())
            }
            if let summary = call.summary { block(GoatL10n.sourceText("Result", ko: "결과", locale: effectiveLocale), summary, font: .caption) }
            if let code = call.errorCode { block(GoatL10n.sourceText("Error", ko: "오류", locale: effectiveLocale), code, font: .caption.monospaced()) }
        }
        .padding(.leading, 16)
        .padding(.bottom, 8)
    }

    private func block(_ title: String, _ text: String, font: Font) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            Text(text).font(font).foregroundStyle(palette.foreground.color).textSelection(.enabled)
        }
    }

    private func accessibilityLabel(_ call: ThreadCodeModeCall) -> String {
        [call.label, note(call)?.text, Self.duration(call.durationMs)].compactMap { $0 }.joined(separator: ", ")
    }

    static func duration(_ milliseconds: Double?) -> String? {
        guard let milliseconds, milliseconds >= 0 else { return nil }
        return milliseconds < 1_000 ? ThreadWorkLogL10n.milliseconds(Int(milliseconds.rounded())) : ThreadWorkLogText.formatDuration(milliseconds: milliseconds)
    }
}

/// How a run ended: "Run interrupted" and the host's reason under it.
struct ThreadRunEndRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let activity: ThreadFeedActivity
    let onCopy: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: ThreadWorkLogMetrics.iconGap) {
            Image(systemName: "stop.circle")
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(width: ThreadWorkLogMetrics.iconSlot)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(activity.displayLabel).font(ThreadWorkLogMetrics.labelFont).foregroundStyle(palette.foreground.color)
                if let reason = activity.detail {
                    Text(reason).font(.footnote).foregroundStyle(palette.foregroundMuted.color).textSelection(.enabled)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.vertical, 6)
        .modifier(ThreadWorkLogPressable(onTap: nil, onLongPress: onCopy))
        .accessibilityElement(children: .combine)
        .accessibilityAction(named: Text(GoatL10n.sourceText("Copy", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))) { onCopy() }
    }
}
