import SwiftUI

enum ThreadComputerUseL10n {
    private static func pick(_ en: GoatL10nSourceText, _ ko: String, _ locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    static func historyTitle(_ l: Locale) -> String { pick("Computer use history", "컴퓨터 조작 기록", l) }
    static func empty(_ l: Locale) -> String { pick("The agent has not used the computer in this thread.", "이 스레드에서 에이전트가 컴퓨터를 조작한 적이 없습니다.", l) }
    static func emptySoFar(_ l: Locale) -> String { pick("No computer use in the newest part of this thread.", "이 스레드의 최근 부분에는 컴퓨터 조작이 없습니다.", l) }
    static func failed(_ l: Locale) -> String { pick("Could not load the history.", "기록을 불러오지 못했습니다.", l) }
    static func retry(_ l: Locale) -> String { pick("Try again", "다시 시도", l) }
    static func more(_ l: Locale) -> String { pick("Load more", "더 보기", l) }
    static func done(_ l: Locale) -> String { pick("Done", "완료", l) }

    static func verdict(_ verdict: ThreadComputerUseHistoryEntry.Verdict, _ l: Locale) -> String {
        switch verdict {
        case .sent: GoatL10n.sourceTextInContext("computer-use-verdict", "Done", locale: l)
        case .refused: pick("Refused", "거부됨", l)
        case .unknown: pick("Result unknown", "결과 알 수 없음", l)
        }
    }

    static func controlling(_ target: String?, _ l: Locale) -> String {
        guard let target else { return pick("Computer use active", "컴퓨터 조작 중", l) }
        return pick("Controlling \(target)", "\(target) 조작 중", l)
    }
    static func emergencyStop(_ l: Locale) -> String { pick("Emergency stop", "긴급 중지", l) }
    static func stopping(_ l: Locale) -> String { pick("Stopping…", "중지하는 중…", l) }
    static func stopped(_ l: Locale) -> String { pick("Computer use stopped", "컴퓨터 조작이 중지됨", l) }
    static func resumeOnDesktop(_ l: Locale) -> String { pick("Resume on desktop", "데스크톱에서 재개", l) }
    static func stopFailed(_ l: Locale) -> String { pick("Could not stop computer use.", "컴퓨터 조작을 중지하지 못했습니다.", l) }
}

/// What the agent did on the computer in this thread (RN `ThreadComputerUseHistoryView.tsx`).
struct ThreadComputerUseHistorySheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    @Environment(\.dismiss) private var dismiss
    let model: ThreadComputerUseHistoryModel

    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }

    var body: some View {
        NavigationStack {
            List {
                ForEach(model.entries) { row($0) }
                footer
            }
            .navigationTitle(ThreadComputerUseL10n.historyTitle(locale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(ThreadComputerUseL10n.done(locale)) { dismiss() }
                }
            }
        }
        .task { if !model.hasLoaded { await model.loadNext() } }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }

    private func row(_ entry: ThreadComputerUseHistoryEntry) -> some View {
        let time = entry.recordedAt?.formatted(Date.FormatStyle(date: .abbreviated, time: .shortened, locale: locale))
        return VStack(alignment: .leading, spacing: 2) {
            Text([time, entry.target].compactMap { $0 }.joined(separator: " · "))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            Text([entry.method, entry.label].compactMap { $0 }.joined(separator: " · "))
                .font(.system(.footnote, design: .monospaced))
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
            Text([ThreadComputerUseL10n.verdict(entry.verdict, locale), entry.refusal].compactMap { $0 }.joined(separator: " · "))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder
    private var footer: some View {
        if model.isLoading {
            ProgressView().frame(maxWidth: .infinity)
        } else if model.failed {
            Text(ThreadComputerUseL10n.failed(locale)).foregroundStyle(palette.danger.color)
            Button(ThreadComputerUseL10n.retry(locale)) { Task { await model.loadNext() } }
        } else {
            if model.hasLoaded, model.entries.isEmpty {
                Text(model.canLoadMore ? ThreadComputerUseL10n.emptySoFar(locale) : ThreadComputerUseL10n.empty(locale))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if model.canLoadMore {
                Button(ThreadComputerUseL10n.more(locale)) { Task { await model.loadNext() } }
            }
        }
    }
}
