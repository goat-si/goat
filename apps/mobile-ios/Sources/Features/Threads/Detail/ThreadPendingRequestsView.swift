import SwiftUI

/// Pending approvals and questions above the composer (RN `ThreadDetailScreen.tsx:1784-1853`,
/// `PendingApprovalCard.tsx`, `PendingUserInputCard.tsx`, `PendingUserInputBody.tsx`, `PendingRequestPagerBar.tsx`).
public struct ThreadPendingRequestsView: View {
    @Environment(\.locale) private var environmentLocale
    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }
    @Bindable public var viewModel: ThreadDetailViewModel
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @State private var approvalIndex = 0
    @State private var questionIndex = 0
    @State private var secretIndex = 0
    @State private var handoffIndex = 0
    @State private var questionCollapsed = false
    /// Bumped when a computer use grant ends, so its card leaves without waiting for a host update.
    @State private var grantClock = 0
    /// Opens a child thread whose request shows here; nil hides the control (the shell has no thread destination).
    private var onOpenThread: ((ThreadSummary) -> Void)?

    public init(viewModel: ThreadDetailViewModel) {
        self.viewModel = viewModel
    }

    /// Offers "Open worker" on child requests.
    func opensChildThreads(_ open: ((ThreadSummary) -> Void)?) -> Self {
        var copy = self
        copy.onOpenThread = open
        return copy
    }

    public var body: some View {
        VStack(spacing: 0) {
            // RN shows child requests above the parent's own cards (ThreadDetailScreen.tsx:1687-1694).
            ThreadChildRequestsSection(viewModel: viewModel, onOpenThread: onOpenThread)
            ownRequests
        }
        // Hoisted outside the conditional card slot so errors surface even if the last pending card closes (P1-3).
        .alert(
            viewModel.pendingRequestError?.title ?? "",
            isPresented: Binding(
                get: { viewModel.pendingRequestError != nil },
                set: { if !$0 { viewModel.pendingRequestError = nil } }
            ),
            presenting: viewModel.pendingRequestError
        ) { _ in
            Button(GoatL10n.sourceText("OK", locale: locale), role: .cancel) { viewModel.pendingRequestError = nil }
        } message: { error in
            Text(error.message)
        }
        .task(id: nextGrantEnd) {
            guard let end = nextGrantEnd else { return }
            try? await Task.sleep(for: .seconds(max(0, end.timeIntervalSinceNow) + 0.05))
            if !Task.isCancelled { grantClock &+= 1 }
        }
    }

    /// Takes the step over and opens the agent's browser tab for it, with a button there that tells the agent to go on.
    private func solveInBrowser(_ card: ThreadHumanHandoffCard) -> (() -> Void)? {
        guard card.target == .browser, !viewModel.isMachineOffline, let navigator else { return nil }
        var machine = viewModel.machineID ?? ""
        if machine.isEmpty, case .loaded(let detail) = viewModel.loadState { machine = detail.summary.machineID }
        let thread = GoatThreadRef(environmentId: machine, threadId: viewModel.threadID)
        let actions = LiveSurfaceActions(thread: thread, navigator: navigator)
        guard actions.canOpenBrowserPreview else { return nil }
        return { [viewModel] in
            let id = card.decisionID
            @MainActor func answer(_ action: ThreadHumanHandoffAction, _ handoff: RemoteBrowserHandoff) async -> Bool {
                // One that is not sent sets no error of its own, and must not take that of another request.
                guard !viewModel.isDecisionBusy(id) else { return false }
                let isAccepted = await viewModel.respondToHumanHandoff(decisionID: id, action: action)
                if !isAccepted, handoff.isShown, let error = viewModel.pendingRequestError {
                    handoff.errorMessage = error.message
                    viewModel.pendingRequestError = nil
                }
                return isAccepted
            }
            let handoff = RemoteBrowserHandoff(tabID: card.tabID) {
                let now = viewModel.messages.lazy.compactMap(\.humanHandoff).last { $0.decisionID == id }
                return RemoteBrowserStep(
                    isOpen: now?.isPending == true,
                    canFinish: now?.state == .opened && now?.canRespond == true && !viewModel.isDecisionBusy(id) && !viewModel.isMachineOffline
                )
            } complete: { await answer(.complete, $0) }
            guard actions.openStep(handoff), card.state == .pending else { return }
            Task { _ = await answer(.review, handoff) }
        }
    }

    private var nextGrantEnd: Date? {
        _ = grantClock
        let now = Date()
        return viewModel.messages.compactMap { $0.humanHandoff?.computerUseGrantLiveUntil(now: now) }.min()
    }

    @ViewBuilder
    private var ownRequests: some View {
        let _ = grantClock
        let approvals = ThreadPendingRequests.approvals(in: viewModel.messages)
        let questions = ThreadPendingRequests.questions(in: viewModel.messages)
        let secrets = ThreadPendingRequests.secretRequests(in: viewModel.messages)
        let handoffs = ThreadPendingRequests.humanHandoffs(in: viewModel.messages)
        let usageLimits = ThreadPendingRequests.usageLimitRecoveries(in: viewModel.messages)
        Group {
            if !approvals.isEmpty || !questions.isEmpty || !secrets.isEmpty || !handoffs.isEmpty || !usageLimits.isEmpty {
                VStack(spacing: 12) {
                    if let usage = usageLimits.first {
                        ThreadUsageLimitRecoveryCardView(
                            card: usage,
                            isBusy: viewModel.isDecisionBusy(usage.id),
                            onRetry: usage.runID != nil ? {
                                Task { _ = await viewModel.retryUsageLimit(cardID: usage.id, runID: usage.runID) }
                            } : nil,
                            onSwitchModel: { viewModel.openModelPickerForUsageLimitRecovery() },
                            onDismiss: {
                                Task { _ = await viewModel.dismissUsageLimit(card: usage) }
                            }
                        )
                        .threadFeedTapExcluded()
                    }
                    if let secret = secrets[safe: min(secretIndex, secrets.count - 1)] {
                        VStack(spacing: 8) {
                            ThreadPendingPagerBar(label: GoatL10n.sourceText("Pending secrets", locale: locale), index: $secretIndex, count: secrets.count)
                            SecretRequestDock(viewModel: viewModel, card: secret).id(secret.decisionID)
                        }
                        .threadFeedTapExcluded()
                    }
                    if let handoff = handoffs[safe: min(handoffIndex, handoffs.count - 1)] {
                        VStack(spacing: 8) {
                            ThreadPendingPagerBar(label: GoatL10n.sourceText("Pending handoffs", locale: locale), index: $handoffIndex, count: handoffs.count)
                            ThreadHumanHandoffCardView(
                                card: handoff,
                                isResponding: viewModel.isDecisionBusy(handoff.decisionID),
                                isUnconfirmed: !viewModel.opening.requestsConfirmed,
                                human: viewModel.handoffHuman(decisionID: handoff.decisionID),
                                isOffline: viewModel.isMachineOffline,
                                onSolve: solveInBrowser(handoff),
                                onAction: { action in
                                    Task { _ = await viewModel.respondToHumanHandoff(decisionID: handoff.decisionID, action: action) }
                                }
                            )
                        }
                        .threadFeedTapExcluded()
                    }
                if let approval = approvals[safe: min(approvalIndex, approvals.count - 1)] {
                    VStack(spacing: 8) {
                        ThreadPendingPagerBar(label: GoatL10n.sourceText("Pending approvals", locale: locale), index: $approvalIndex, count: approvals.count)
                        ThreadPendingApprovalCard(
                            approval: approval,
                            isResponding: viewModel.isDecisionBusy(approval.decisionID),
                            isUnconfirmed: !viewModel.opening.requestsConfirmed,
                            isClosed: viewModel.closedApprovalDecisionIDs.contains(approval.decisionID),
                            onRespond: { action in
                                Task { await viewModel.resolveInlineApproval(decisionID: approval.decisionID, action: action) }
                            }
                        )
                    }
                    .threadFeedTapExcluded()
                }
                if let question = questions[safe: min(questionIndex, questions.count - 1)] {
                    VStack(spacing: 8) {
                        ThreadPendingPagerBar(label: GoatL10n.sourceText("Pending questions", locale: locale), index: $questionIndex, count: questions.count)
                        ThreadPendingQuestionCard(
                            request: question,
                            isCollapsed: $questionCollapsed,
                            isResponding: viewModel.isDecisionBusy(question.decisionID),
                            isStopping: viewModel.isStoppingRun,
                            // Drafts live on the view model by request, so paging away and back keeps them (RN parent drafts).
                            drafts: Binding(
                                get: {
                                    ThreadUserInputDraft.seeded(question.questions, drafts: viewModel.pendingQuestionDrafts[question.decisionID] ?? [:])
                                },
                                set: { viewModel.pendingQuestionDrafts[question.decisionID] = $0 }
                            ),
                            dismissRequests: viewModel.keyboardDismissRequests,
                            feedTapRequests: viewModel.composerBlurRequests,
                            onSubmit: { answers in
                                Task { await viewModel.answerPendingQuestion(decisionID: question.decisionID, answers: answers) }
                            },
                            onDismiss: {
                                Task { await viewModel.dismissPendingQuestion(decisionID: question.decisionID) }
                            },
                            onStopThread: (viewModel.runState.canStop || viewModel.isStreamingActive)
                                ? { Task { await viewModel.stopActiveRun() } }
                                : nil,
                            onCloseKeyboard: { viewModel.requestKeyboardDismissal() }
                        )
                    }
                    .threadFeedTapExcluded()
                }
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 12)
            .transition(.move(edge: .bottom).combined(with: .opacity))
            // Requests that go away pull the pager back into range.
            .onChange(of: approvals.count) { _, count in approvalIndex = min(approvalIndex, max(0, count - 1)) }
            .onChange(of: questions.count) { _, count in questionIndex = min(questionIndex, max(0, count - 1)) }
            // A secret request answered elsewhere must not swap the one on screen, or its open form would close.
            .onChange(of: secrets.map(\.decisionID)) { old, new in
                let shown = old[safe: min(secretIndex, old.count - 1)]
                secretIndex = shown.flatMap(new.firstIndex(of:)) ?? min(secretIndex, max(0, new.count - 1))
            }
            .onChange(of: handoffs.count) { _, count in handoffIndex = min(handoffIndex, max(0, count - 1)) }
            }
        }
    }
}

enum ThreadPendingRequests {
    /// One card per pending decision (RN keeps one pending approval per request, `client-runtime threadDetail.ts:764-796`). A
    /// host can send one decision twice (its turn item and its runtime request): the first copy shows, and a copy resolved
    /// anywhere settles the decision.
    static func approvals(in messages: [ThreadMessageItem]) -> [ThreadInlineApprovalCard] {
        pending(messages.compactMap(\.inlineApproval), id: \.decisionID) { $0.resolutionLabel != nil }
    }

    static func questions(in messages: [ThreadMessageItem]) -> [ThreadAskRequestCard] {
        pending(messages.compactMap(\.askRequest), id: \.decisionID) { $0.answeredText != nil }
    }

    static func secretRequests(in messages: [ThreadMessageItem]) -> [ThreadSecretRequestCard] {
        pending(messages.compactMap(\.secretRequest), id: \.decisionID) { !$0.isPending }
    }

    /// Open handoffs, and approved computer use grants while they still last (they offer "End computer use").
    static func humanHandoffs(in messages: [ThreadMessageItem], now: Date = Date()) -> [ThreadHumanHandoffCard] {
        pending(messages.compactMap(\.humanHandoff), id: \.decisionID) {
            !$0.isPending && $0.computerUseGrantLiveUntil(now: now) == nil
        }
    }

    static func usageLimitRecoveries(in messages: [ThreadMessageItem]) -> [ThreadUsageLimitRecoveryCard] {
        pending(messages.compactMap(\.usageLimitRecovery), id: \.id) { !$0.isPending }
    }

    private static func pending<Card>(_ cards: [Card], id: KeyPath<Card, String>, settled: (Card) -> Bool) -> [Card] {
        let settledIDs = Set(cards.filter(settled).map { $0[keyPath: id] })
        var seen = Set<String>()
        return cards.filter { card in
            let key = card[keyPath: id]
            return !settledIDs.contains(key) && seen.insert(key).inserted
        }
    }
}

extension Array {
    subscript(safe index: Int) -> Element? {
        indices.contains(index) ? self[index] : nil
    }
}

/// "Pending approvals  ‹ 1 / 3 ›", shown only with two or more requests (`PendingRequestPagerBar.tsx:21-23`).
struct ThreadPendingPagerBar: View {
    @Environment(\.locale) private var environmentLocale
    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }
    @Environment(\.goatPalette) private var palette
    let label: String
    @Binding var index: Int
    let count: Int

    var body: some View {
        if count > 1 {
            let position = min(count, max(1, index + 1))
            HStack {
                Text(label).font(.caption.weight(.medium)).foregroundStyle(palette.foregroundMuted.color)
                Spacer(minLength: 8)
                HStack(spacing: 4) {
                    pagerButton("chevron.left", label: GoatL10n.sourceText("Previous request", locale: locale), disabled: position <= 1) { index = max(0, index - 1) }
                    Text("\(position) / \(count)")
                        .font(.caption.weight(.semibold))
                        .monospacedDigit()
                        .foregroundStyle(palette.foreground.color)
                        .frame(minWidth: 44)
                    pagerButton("chevron.right", label: GoatL10n.sourceText("Next request", locale: locale), disabled: position >= count) { index = min(count - 1, index + 1) }
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 4)
            .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(palette.card.color))
            .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        }
    }

    private func pagerButton(_ symbol: String, label: String, disabled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .frame(minWidth: 36, minHeight: 36)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .opacity(disabled ? 0.35 : 1)
        .accessibilityLabel(label)
    }
}

/// RN `PendingApprovalCard` (`PendingApprovalCard.tsx:48-319`): badge, title, the request (scrolling inside a 160pt box),
/// the provider's choices or RN's fallback for the kind of request, closed notice when settled elsewhere, and
/// "Waiting for thread update…" while answering.
struct ThreadPendingApprovalCard: View {
    @Environment(\.locale) private var environmentLocale
    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }
    @Environment(\.goatPalette) private var palette
    let approval: ThreadInlineApprovalCard
    let isResponding: Bool
    /// The request comes from a saved page. Its buttons are off, but no answer is on its way.
    var isUnconfirmed = false
    var isClosed: Bool = false
    let onRespond: (InboxDecisionAction) -> Void

    var body: some View {
        let presentation = ThreadApprovalPresentation.resolve(approval)
        let options = approval.offeredOptions(fallback: presentation.fallbackOptions)
        let warning = options.compactMap(\.warning).first
        let disabled = isResponding || isClosed
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 6) {
                    Image(systemName: presentation.symbol)
                        .font(.system(size: 13, weight: .medium))
                    Text(localizedBadge(presentation.badge))
                        .font(.system(size: 13, weight: .medium))
                }
                .foregroundStyle(palette.warning.color)
                .accessibilityAddTraits(.isHeader)
                Text(localizedTitle(presentation))
                    .font(.system(size: 19, weight: .bold))
                    .foregroundStyle(palette.foreground.color)
            }
            if !approval.summary.isEmpty {
                ThreadFeedScrollBox(maxHeight: 160) {
                    Text(LiveGoatCoreClientProjections.shownApprovalText(approval.summary, locale: locale))
                        .font(.system(size: 15))
                        .lineSpacing(3)
                        .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            if let codeCell = approval.codeCell {
                ThreadCodeCellApprovalView(approval: codeCell)
                if codeCell.isArgumentsCut {
                    Text(GoatL10n.sourceText("Some arguments are truncated above. Review carefully before approving.", locale: locale))
                        .font(.caption)
                        .foregroundStyle(palette.warning.color)
                }
            }
            if !approval.canRespond {
                Text(GoatL10n.sourceText("The provider process for this request is no longer available. Interrupt or restart the run to continue.", locale: locale))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if let warning {
                Text(warning).font(.caption).foregroundStyle(palette.warning.color)
            }
            if isClosed {
                VStack(alignment: .leading, spacing: 4) {
                    Text(GoatL10n.sourceText("This request is no longer open", locale: locale))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                    Text(GoatL10n.sourceText("Another device may have answered it, or the agent closed it. Nothing more to do here.", locale: locale))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            } else if !options.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    ThreadWrappingButtons {
                        ForEach(options, id: \.decision) { option in
                            decision(option, disabled: disabled)
                        }
                    }
                    if isResponding, !isUnconfirmed {
                        Text(GoatL10n.sourceText("Waiting for thread update…", locale: locale)).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                    }
                }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 20, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
    }

    private func localizedBadge(_ badge: String) -> String {
        switch badge {
        case "Sign-in required": GoatL10n.sourceText("Sign-in required", locale: locale)
        case "Computer use paused": GoatL10n.sourceText("Computer use paused", locale: locale)
        case "Computer use permission": GoatL10n.sourceText("Computer use permission", locale: locale)
        case "Computer use approval": GoatL10n.sourceText("Computer use approval", locale: locale)
        case "Approval needed": GoatL10n.sourceText("Approval needed", locale: locale)
        default: badge
        }
    }

    private func localizedTitle(_ presentation: ThreadApprovalPresentation.Resolved) -> String {
        switch (presentation.badge, presentation.title) {
        case ("Sign-in required", "Sign in"): GoatL10n.sourceText("Sign in", locale: locale)
        case ("Computer use paused", "Resume computer use"): GoatL10n.sourceText("Resume computer use", locale: locale)
        case ("Computer use permission", "Permission required"): GoatL10n.sourceText("Permission required", locale: locale)
        case ("Computer use approval", "Computer use"): GoatL10n.sourceText("Computer use", locale: locale)
        default: LiveGoatCoreClientProjections.shownApprovalText(presentation.title, locale: locale)
        }
    }

    static func localizedOptionLabel(_ label: String, locale: Locale) -> String {
        switch label {
        case "Allow once": GoatL10n.sourceText("Allow once", locale: locale)
        case "Allow session": GoatL10n.sourceText("Allow session", locale: locale)
        case "Always allow", "Allow always": GoatL10n.sourceText("Always allow", locale: locale)
        case "Always allow this session": GoatL10n.sourceText("Always allow this session", locale: locale)
        case "Approve": GoatL10n.sourceText("Approve", locale: locale)
        case "Decline": GoatL10n.sourceText("Decline", locale: locale)
        case "Continue": GoatL10n.sourceText("Continue", locale: locale)
        case "Cancel": GoatL10n.sourceText("Cancel", locale: locale)
        case "Resume": GoatL10n.sourceText("Resume", locale: locale)
        case "Keep paused": GoatL10n.sourceText("Keep paused", locale: locale)
        case "Check again": GoatL10n.sourceText("Check again", locale: locale)
        case "Not now": GoatL10n.sourceText("Not now", locale: locale)
        case "Dismiss": GoatL10n.sourceText("Dismiss", locale: locale)
        default: label
        }
    }

    private func decision(_ option: ThreadApprovalOption, disabled: Bool) -> some View {
        let primary = option.decision == .accept
        let colors = primary
            ? ThreadMessageCardView.primaryActionColors(palette: palette, isDisabled: disabled)
            : ThreadMessageCardView.secondaryActionColors(palette: palette, isDisabled: disabled)
        return Button { onRespond(option.decision.action) } label: {
            Text(Self.localizedOptionLabel(option.label, locale: locale))
                .font(.system(size: 15, weight: primary ? .semibold : .medium))
                .foregroundStyle(colors.foreground.color)
                .lineLimit(1)
                .padding(.horizontal, 16)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(Capsule().fill(colors.background.color))
        }
        .buttonStyle(.plain)
        .disabled(disabled)
    }
}

extension ThreadInlineApprovalCard {
    /// The choices the card offers: none once the provider process is gone, and only this exact call for a code cell
    /// approval (RN `singleCallApprovalOptions`, `threadProjection.ts:249-262`).
    func offeredOptions(fallback: [ThreadApprovalOption]) -> [ThreadApprovalOption] {
        guard canRespond else { return [] }
        guard singleCallOnly else { return options.isEmpty ? fallback : options }
        if options.isEmpty { return ThreadApprovalPresentation.singleCallOptions }
        let allowed = options.filter { [.accept, .decline, .cancel].contains($0.decision) }
        return allowed.isEmpty ? [ThreadApprovalOption(decision: .cancel, label: "Dismiss")] : allowed
    }
}

/// RN `resolveApprovalPresentation` (`PendingApprovalCard.tsx:48-146`): badge, title, symbol and fallback choices.
enum ThreadApprovalPresentation {
    /// Text that names a missing computer-use permission. The screen-recording alternative's two \s* around the optional
    /// '&' or 'and' are possessive: the old greedy pair tried every split of a long run of spaces (quadratic, regex
    /// sweep), and giving back spaces never helps because neither '&' nor 'and' nor what follows starts with one.
    static let permissionPattern = #"accessibility|screen\s*+(?:&|and)?\s*+(?:system\s+audio\s+)?recording|computer[\s-]use\s+permission|helper\s+(?:did\s+not|didn't)\s+(?:answer|respond)|wayland[_\s-]*portal|desktop\s+portal|at[\s_-]*spi|toolkit-accessibility|uac[_\s-]*secure[_\s-]*desktop|secure\s+desktop|session[\s_-]*0|uia[_\s-]*helper|ui\s+automation"#

    struct Resolved: Equatable {
        let badge: String
        let title: String
        let symbol: String
        let fallbackOptions: [ThreadApprovalOption]
    }

    static let defaultOptions = [
        ThreadApprovalOption(decision: .accept, label: "Allow once"),
        ThreadApprovalOption(decision: .acceptForSession, label: "Allow session"),
        ThreadApprovalOption(decision: .decline, label: "Decline"),
    ]
    static let singleCallOptions = [
        ThreadApprovalOption(decision: .accept, label: "Allow once"),
        ThreadApprovalOption(decision: .decline, label: "Decline"),
    ]

    static func resolve(_ approval: ThreadInlineApprovalCard) -> Resolved {
        let appName = approval.title.trimmingCharacters(in: .whitespacesAndNewlines)
        let isCua = approval.decisionID.hasPrefix("cua_")
        let combined = "\(appName) \(approval.summary)"
        func matches(_ pattern: String) -> Bool {
            combined.range(of: pattern, options: [.regularExpression, .caseInsensitive]) != nil
        }
        let humanPause = #"paused,\s*you\s+used\s+the\s+screen|stopped\s+sending\s+input\s+to\s+apps\s+when\s+you\s+used\s+the\s+mouse\s+or\s+keyboard"#
        let permission = permissionPattern
        let singleCall = #"this\s+exact\s+single\s+call\s+only|code[\s_-]*cell"#
        if appName == "Sign in" {
            return Resolved(badge: "Sign-in required", title: "Sign in", symbol: "person.crop.circle", fallbackOptions: [
                ThreadApprovalOption(decision: .accept, label: "Continue"), ThreadApprovalOption(decision: .cancel, label: "Cancel"),
            ])
        }
        if appName == "Computer use paused" || (isCua && matches(humanPause)) {
            return Resolved(badge: "Computer use paused", title: "Resume computer use", symbol: "pause", fallbackOptions: [
                ThreadApprovalOption(decision: .accept, label: "Resume"), ThreadApprovalOption(decision: .decline, label: "Keep paused"),
            ])
        }
        if appName == "Computer use permission" || (isCua && matches(permission)) {
            return Resolved(badge: "Computer use permission", title: "Permission required", symbol: "desktopcomputer", fallbackOptions: [
                ThreadApprovalOption(decision: .accept, label: "Check again"), ThreadApprovalOption(decision: .cancel, label: "Not now"),
            ])
        }
        // A request for one app also takes "Always allow this session", and its text says so (cua_approvals.rs:436-475). The
        // other computer use cards and a code cell's single call do not.
        let grantsApp = isCua && !approval.singleCallOnly && matches(#"always\s+allow\s+this\s+session"#)
        if appName.hasPrefix("Computer use") || isCua {
            let target = appName.hasPrefix("Computer use:")
                ? appName.dropFirst("Computer use:".count).trimmingCharacters(in: .whitespaces)
                : appName
            return Resolved(badge: "Computer use approval", title: target.isEmpty ? "Computer use" : target,
                            symbol: "desktopcomputer", fallbackOptions: grantsApp ? defaultOptions : singleCallOptions)
        }
        return Resolved(badge: "Approval needed", title: appName, symbol: "exclamationmark.shield",
                        fallbackOptions: matches(singleCall) ? singleCallOptions : defaultOptions)
    }
}

/// True flow-wrapping button layout matching RN `flex-row flex-wrap gap-2`.
struct ThreadWrappingButtons<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        ThreadFlowWrapLayout(horizontalSpacing: 8, verticalSpacing: 8) {
            content()
        }
    }
}

/// Horizontal flow layout that wraps only overflowing items to subsequent lines.
struct ThreadFlowWrapLayout: Layout {
    var horizontalSpacing: CGFloat = 8
    var verticalSpacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxWidth = proposal.width ?? .infinity
        var lineWidth: CGFloat = 0
        var lineHeight: CGFloat = 0
        var totalHeight: CGFloat = 0
        var maxLineWidth: CGFloat = 0

        for subview in subviews {
            let size = subview.sizeThatFits(.unspecified)
            if lineWidth > 0 && lineWidth + horizontalSpacing + size.width > maxWidth {
                totalHeight += lineHeight + verticalSpacing
                maxLineWidth = max(maxLineWidth, lineWidth)
                lineWidth = size.width
                lineHeight = size.height
            } else {
                lineWidth = lineWidth == 0 ? size.width : lineWidth + horizontalSpacing + size.width
                lineHeight = max(lineHeight, size.height)
            }
        }
        totalHeight += lineHeight
        maxLineWidth = max(maxLineWidth, lineWidth)
        return CGSize(width: min(maxLineWidth, maxWidth), height: totalHeight)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX
        var y = bounds.minY
        var lineHeight: CGFloat = 0

        for subview in subviews {
            let size = subview.sizeThatFits(.unspecified)
            if x > bounds.minX && x + size.width > bounds.maxX {
                x = bounds.minX
                y += lineHeight + verticalSpacing
                lineHeight = 0
            }
            subview.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(size))
            x += size.width + horizontalSpacing
            lineHeight = max(lineHeight, size.height)
        }
    }
}

