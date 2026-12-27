import SwiftUI

/// The notices above the composer about the thread's workspace, its provider and the next send. The goal has its place in the
/// status line (`ThreadStatusLine`)
/// (RN ThreadDetailScreen.tsx, ComposerNotices.tsx, ComposerStatusBanners.tsx, CompactBeforeSendNotice.tsx).
struct ThreadTurnNoticesView: View {
    @Bindable var viewModel: ThreadDetailViewModel
    @Environment(\.locale) private var locale

    var body: some View {
        let state = viewModel.turnControl
        let isKorean = GoatL10n.isKoreanLocale(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        ThreadLinkedPromptNoticeView(viewModel: viewModel, isKorean: isKorean)
        ThreadWorkspaceRecoveryBanner(viewModel: viewModel)
        if let held = state.heldModel {
            let words = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            ThreadTurnNoticeCard(title: ThreadDetailCopy.modelHeld(held.modelLabel, words), actions: [
                .init(title: ThreadDetailCopy.switchModelNow(words)) { Task { await viewModel.switchToHeldModel() } },
                .init(title: GoatL10n.string(.actionCancel, locale: words)) { state.heldModel = nil },
            ])
        }
        if let wait = viewModel.visibleProviderWait {
            let words = ThreadProviderWaitWords(wait, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
            ThreadTurnNoticeCard(
                title: words.title, detail: words.detail, isError: wait.state == .exhausted,
                actions: wait.state != .exhausted ? [] : [
                    .init(title: GoatL10n.sourceText("Retry", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), isBusy: state.busyAction == .retryProvider) {
                        Task { await viewModel.perform(.retryProvider) }
                    },
                    .init(title: GoatL10n.sourceText("Change model", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) { viewModel.isModelPickerPresented = true },
                ]
            )
        }
        if let error = state.actionError {
            ThreadTurnNoticeCard(title: error, isError: true, actions: [
                .init(title: GoatL10n.sourceText("Dismiss", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) { state.actionError = nil },
            ])
        }
        // The deadline passes while the screen is open, so the notice looks at the clock again every minute.
        TimelineView(.everyMinute) { context in
            if let tokens = viewModel.compactBeforeSendTokens(now: context.date) {
                compactCard(tokens: tokens, state: state, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
            }
        }
    }

    private func compactCard(tokens: UInt64, state: ThreadTurnControlViewState, locale: Locale) -> some View {
        let count = ThreadGoalWords.tokens(tokens)
        let keeps = state.keepsFullHistory
        let title: String = if keeps {
            GoatL10n.sourceText("Your next message keeps all \(count) tokens of history.", locale: locale)
        } else {
            GoatL10n.sourceText("Your next message compacts \(count) tokens of history first.", locale: locale)
        }
        return ThreadTurnNoticeCard(symbol: "arrow.down.right.and.arrow.up.left", title: title, actions: [
            .init(title: keeps
                ? GoatL10n.sourceText("Compact first", locale: locale)
                : GoatL10n.sourceText("Keep the full history", locale: locale)) { state.keepsFullHistory.toggle() },
        ])
    }
}

/// One notice above the composer: a line, an optional detail and its text buttons.
struct ThreadTurnNoticeCard: View {
    struct Action {
        let title: String
        var isBusy = false
        let run: () -> Void
    }

    @Environment(\.goatPalette) private var palette
    var symbol: String? = nil
    let title: String
    var detail: String = ""
    var isError = false
    var actions: [Action] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                if let symbol {
                    Image(systemName: symbol)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .accessibilityHidden(true)
                }
                Text(title)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(isError ? palette.danger.color : palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !detail.isEmpty {
                Text(detail)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(3)
            }
            if !actions.isEmpty {
                HStack(spacing: 20) {
                    ForEach(actions, id: \.title) { action in
                        Button(action: action.run) {
                            Text(action.title)
                                .font(.system(size: 13, weight: .semibold))
                                .foregroundStyle(palette.foreground.color)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(actions.contains(where: \.isBusy))
                        .opacity(action.isBusy ? 0.5 : 1)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 14)
        .padding(.top, 10)
        .padding(.bottom, actions.isEmpty ? 10 : 0)
        .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        .padding(.horizontal, 16)
        .padding(.bottom, 8)
        .threadFeedTapExcluded()
        .accessibilityElement(children: .contain)
    }
}

/// RN providerWait.ts: the same cause, attempt and times.
struct ThreadProviderWaitWords: Equatable {
    let title: String
    let detail: String

    init(_ wait: ThreadProviderWait, isKorean: Bool, formatTime: (Date) -> String = { $0.formatted(date: .omitted, time: .standard) }) {
        self.init(wait, locale: Locale(identifier: isKorean ? "ko" : "en"), formatTime: formatTime)
    }

    init(_ wait: ThreadProviderWait, locale: Locale, formatTime: (Date) -> String = { $0.formatted(date: .omitted, time: .standard) }) {
        let message = wait.failureMessage ?? ""
        switch wait.state {
        case .retrying:
            title = switch wait.failureClass {
            case "transport_error": GoatL10n.sourceText("Reconnecting to the model", locale: locale)
            case "usage_limit": GoatL10n.sourceText("The provider is rate limiting", locale: locale)
            case "permission_error": GoatL10n.sourceText("The provider refused the request", locale: locale)
            default: GoatL10n.sourceText("The provider is failing; retrying", locale: locale)
            }
            var parts: [String] = []
            if let attempt = wait.attempt {
                if let limit = wait.maxAttempts {
                    parts.append(GoatL10n.sourceText("Attempt \(attempt) of \(limit)", locale: locale))
                } else {
                    parts.append(GoatL10n.sourceText("Attempt \(attempt)", locale: locale))
                }
            }
            if let next = wait.nextRetryAt { parts.append(GoatL10n.sourceText("next try at \(formatTime(next))", locale: locale)) }
            if let end = wait.givesUpAt { parts.append(GoatL10n.sourceText("gives up at \(formatTime(end))", locale: locale)) }
            if !message.isEmpty { parts.append(message) }
            detail = parts.joined(separator: " · ")
        case .silent:
            title = GoatL10n.sourceText("No response from the model", locale: locale)
            if let since = wait.since.map(formatTime) {
                detail = GoatL10n.sourceText("Nothing since \(since). Stop ends the turn.", locale: locale)
            } else {
                detail = GoatL10n.sourceText("Stop ends the turn.", locale: locale)
            }
        case .exhausted:
            title = switch wait.failureClass {
            case "transport_error": GoatL10n.sourceText("Lost the connection to the model", locale: locale)
            case "usage_limit": GoatL10n.sourceText("Still rate limited by the provider", locale: locale)
            case "permission_error": GoatL10n.sourceText("The provider refused the request", locale: locale)
            default: GoatL10n.sourceText("The provider did not recover", locale: locale)
            }
            detail = message
        }
    }
}

/// Short token counts (RN threadExecution.ts, presentProviderGoal).
enum ThreadGoalWords {
    static func tokens(_ count: UInt64) -> String {
        if count < 1_000 { return "\(count)" }
        if count < 999_500 { return "\(Int((Double(count) / 1_000).rounded()))k" }
        let value = String(format: "%.1f", Double(count) / 1_000_000)
        return (value.hasSuffix(".0") ? String(value.dropLast(2)) : value) + "m"
    }
}
