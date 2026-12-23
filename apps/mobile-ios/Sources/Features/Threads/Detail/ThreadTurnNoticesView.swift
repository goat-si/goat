import SwiftUI

/// The notices above the composer about the thread's workspace, its provider, its goal and the next send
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
            let words = ThreadProviderWaitWords(wait, isKorean: isKorean)
            ThreadTurnNoticeCard(
                title: words.title, detail: words.detail, isError: wait.state == .exhausted,
                actions: wait.state != .exhausted ? [] : [
                    .init(title: isKorean ? "다시 시도" : "Retry", isBusy: state.busyAction == .retryProvider) {
                        Task { await viewModel.perform(.retryProvider) }
                    },
                    .init(title: isKorean ? "모델 변경" : "Change model") { viewModel.isModelPickerPresented = true },
                ]
            )
        }
        if let goal = state.control.goal { goalCard(goal, state: state, isKorean: isKorean) }
        persistenceCard(state: state, isKorean: isKorean)
        if let error = state.actionError {
            ThreadTurnNoticeCard(title: error, isError: true, actions: [
                .init(title: isKorean ? "닫기" : "Dismiss") { state.actionError = nil },
            ])
        }
        // The deadline passes while the screen is open, so the notice looks at the clock again every minute.
        TimelineView(.everyMinute) { context in
            if let tokens = viewModel.compactBeforeSendTokens(now: context.date) {
                compactCard(tokens: tokens, state: state, isKorean: isKorean)
            }
        }
    }

    private func goalCard(_ goal: ThreadProviderGoalSnapshot, state: ThreadTurnControlViewState, isKorean: Bool) -> some View {
        let working = viewModel.isStreamingActive
        let canResume = goal.status != "active" && goal.status != "complete" && !working
        var actions: [ThreadTurnNoticeCard.Action] = []
        if viewModel.canUseThreadOpsControl, !viewModel.isMachineOffline {
            if goal.status == "active" {
                actions.append(.init(title: isKorean ? "일시 중지" : "Pause", isBusy: state.busyAction == .pauseGoal) {
                    Task { await viewModel.perform(.pauseGoal) }
                })
            }
            if canResume {
                actions.append(.init(title: isKorean ? "재개" : "Resume", isBusy: state.busyAction == .resumeGoal) {
                    Task { await viewModel.perform(.resumeGoal) }
                })
            }
            actions.append(.init(title: isKorean ? "지우기" : "Clear", isBusy: state.busyAction == .clearGoal) {
                Task { await viewModel.perform(.clearGoal) }
            })
        }
        return ThreadTurnNoticeCard(
            symbol: "target", title: ThreadGoalWords.heading(goal, working: working, isKorean: isKorean),
            detail: goal.objective, actions: actions
        )
    }

    /// Persistence mode: Pause while its run works, Resume once it paused. A goal has its own controls.
    @ViewBuilder
    private func persistenceCard(state: ThreadTurnControlViewState, isKorean: Bool) -> some View {
        let paused = state.control.persistencePausedRunID != nil && !viewModel.isStreamingActive
        let running = viewModel.isStreamingActive && viewModel.activeRunIDForStop != nil
        if viewModel.isPersistenceOn, paused || running, state.control.goal?.status != "active" {
            let canControl = viewModel.canUseThreadOpsControl && !viewModel.isMachineOffline && viewModel.activeRunStopState == nil
                && !viewModel.hasOpenApproval && !viewModel.hasOpenUserInputRequest
            let action: ThreadTurnAction = paused ? .resumePersistence : .pausePersistence
            ThreadTurnNoticeCard(
                symbol: "infinity", title: isKorean ? "지속 모드" : "Persistence mode",
                detail: paused ? (isKorean ? "일시 중지됨" : "Paused") : (isKorean ? "실행 중" : "Running"),
                actions: !canControl ? [] : [
                    .init(
                        title: paused ? (isKorean ? "재개" : "Resume") : (isKorean ? "일시 중지" : "Pause"),
                        isBusy: state.busyAction == action
                    ) { Task { await viewModel.perform(action) } },
                ]
            )
        }
    }

    private func compactCard(tokens: UInt64, state: ThreadTurnControlViewState, isKorean: Bool) -> some View {
        let count = ThreadGoalWords.tokens(tokens)
        let keeps = state.keepsFullHistory
        let title: String = if keeps {
            isKorean ? "다음 메시지는 기록 \(count) 토큰을 모두 유지합니다." : "Your next message keeps all \(count) tokens of history."
        } else {
            isKorean ? "다음 메시지를 보내기 전에 기록 \(count) 토큰을 압축합니다." : "Your next message compacts \(count) tokens of history first."
        }
        return ThreadTurnNoticeCard(symbol: "arrow.down.right.and.arrow.up.left", title: title, actions: [
            .init(title: keeps
                ? (isKorean ? "먼저 압축" : "Compact first")
                : (isKorean ? "전체 기록 유지" : "Keep the full history")) { state.keepsFullHistory.toggle() },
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
        let message = wait.failureMessage ?? ""
        switch wait.state {
        case .retrying:
            title = switch wait.failureClass {
            case "transport_error": isKorean ? "모델에 다시 연결하는 중" : "Reconnecting to the model"
            case "usage_limit": isKorean ? "공급자가 요청 속도를 제한하고 있음" : "The provider is rate limiting"
            case "permission_error": isKorean ? "공급자가 요청을 거부함" : "The provider refused the request"
            default: isKorean ? "공급자 오류로 다시 시도하는 중" : "The provider is failing; retrying"
            }
            var parts: [String] = []
            if let attempt = wait.attempt {
                if let limit = wait.maxAttempts {
                    parts.append(isKorean ? "\(limit)번 중 \(attempt)번째 시도" : "Attempt \(attempt) of \(limit)")
                } else {
                    parts.append(isKorean ? "\(attempt)번째 시도" : "Attempt \(attempt)")
                }
            }
            if let next = wait.nextRetryAt { parts.append(isKorean ? "다음 시도 \(formatTime(next))" : "next try at \(formatTime(next))") }
            if let end = wait.givesUpAt { parts.append(isKorean ? "\(formatTime(end))에 중단" : "gives up at \(formatTime(end))") }
            if !message.isEmpty { parts.append(message) }
            detail = parts.joined(separator: " · ")
        case .silent:
            title = isKorean ? "모델이 응답하지 않음" : "No response from the model"
            let since = wait.since.map(formatTime)
            detail = isKorean
                ? "\(since.map { "\($0) 이후 응답이 없습니다. " } ?? "")중지를 누르면 작업이 끝납니다."
                : "\(since.map { "Nothing since \($0). " } ?? "")Stop ends the turn."
        case .exhausted:
            title = switch wait.failureClass {
            case "transport_error": isKorean ? "모델과의 연결이 끊어짐" : "Lost the connection to the model"
            case "usage_limit": isKorean ? "공급자의 속도 제한이 계속됨" : "Still rate limited by the provider"
            case "permission_error": isKorean ? "공급자가 요청을 거부함" : "The provider refused the request"
            default: isKorean ? "공급자가 복구되지 않음" : "The provider did not recover"
            }
            detail = message
        }
    }
}

/// RN threadExecution.ts, presentProviderGoal.
enum ThreadGoalWords {
    static func heading(_ goal: ThreadProviderGoalSnapshot, working: Bool, isKorean: Bool) -> String {
        let title = switch goal.status {
        case "active": working ? (isKorean ? "목표 진행 중" : "Pursuing goal") : (isKorean ? "목표 설정됨" : "Goal set")
        case "paused": isKorean ? "목표 일시 중지됨" : "Goal paused"
        case "blocked": isKorean ? "목표가 막힘" : "Goal blocked"
        case "usage_limited": isKorean ? "목표가 사용량 한도에 도달함" : "Goal hit a usage limit"
        case "budget_limited": isKorean ? "목표가 토큰 예산에 도달함" : "Goal reached its token budget"
        case "complete": isKorean ? "목표 완료" : "Goal complete"
        default: isKorean ? "목표" : "Goal"
        }
        var parts = [title]
        if let used = goal.tokensUsed, used > 0 {
            let amount = goal.tokenBudget.map { "\(tokens(used)) / \(tokens($0))" } ?? tokens(used)
            parts.append(isKorean ? "\(amount) 토큰" : "\(amount) tokens")
        }
        if let seconds = goal.timeUsedSeconds, seconds >= 60 {
            parts.append(Duration.seconds(Int64(clamping: seconds)).formatted(.units(allowed: [.hours, .minutes], width: .narrow)))
        }
        if let checks = goal.checks, checks > 0 { parts.append(isKorean ? "확인 \(checks)회" : "\(checks) \(checks == 1 ? "check" : "checks")") }
        return parts.joined(separator: " · ")
    }

    static func tokens(_ count: UInt64) -> String {
        if count < 1_000 { return "\(count)" }
        if count < 999_500 { return "\(Int((Double(count) / 1_000).rounded()))k" }
        let value = String(format: "%.1f", Double(count) / 1_000_000)
        return (value.hasSuffix(".0") ? String(value.dropLast(2)) : value) + "m"
    }
}
