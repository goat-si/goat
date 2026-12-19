import SwiftUI

/// Pending approvals and questions above the composer (RN `ThreadDetailScreen.tsx:1784-1853`,
/// `PendingApprovalCard.tsx`, `PendingUserInputCard.tsx`, `PendingUserInputBody.tsx`, `PendingRequestPagerBar.tsx`).
public struct ThreadPendingRequestsView: View {
    @Bindable public var viewModel: ThreadDetailViewModel
    @State private var approvalIndex = 0
    @State private var questionIndex = 0
    @State private var questionCollapsed = false

    public init(viewModel: ThreadDetailViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        let approvals = ThreadPendingRequests.approvals(in: viewModel.messages)
        let questions = ThreadPendingRequests.questions(in: viewModel.messages)
        if !approvals.isEmpty || !questions.isEmpty {
            VStack(spacing: 12) {
                if let approval = approvals[safe: min(approvalIndex, approvals.count - 1)] {
                    VStack(spacing: 8) {
                        ThreadPendingPagerBar(label: "Pending approvals", index: $approvalIndex, count: approvals.count)
                        ThreadPendingApprovalCard(
                            approval: approval,
                            isResponding: viewModel.isDecisionBusy(approval.decisionID),
                            onRespond: { action in
                                Task { await viewModel.resolveInlineApproval(decisionID: approval.decisionID, action: action) }
                            }
                        )
                    }
                    .threadFeedTapExcluded()
                }
                if let question = questions[safe: min(questionIndex, questions.count - 1)] {
                    VStack(spacing: 8) {
                        ThreadPendingPagerBar(label: "Pending questions", index: $questionIndex, count: questions.count)
                        ThreadPendingQuestionCard(
                            request: question,
                            isCollapsed: $questionCollapsed,
                            isResponding: viewModel.isDecisionBusy(question.decisionID),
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
            // RN `Dialog.alert("Could not send answer", …)` (`use-selected-thread-requests.ts:476-483`).
            .alert(
                viewModel.pendingRequestError?.title ?? "",
                isPresented: Binding(
                    get: { viewModel.pendingRequestError != nil },
                    set: { if !$0 { viewModel.pendingRequestError = nil } }
                ),
                presenting: viewModel.pendingRequestError
            ) { _ in
                Button("OK", role: .cancel) { viewModel.pendingRequestError = nil }
            } message: { error in
                Text(error.message)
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
                    pagerButton("chevron.left", label: "Previous request", disabled: position <= 1) { index = max(0, index - 1) }
                    Text("\(position) / \(count)")
                        .font(.caption.weight(.semibold))
                        .monospacedDigit()
                        .foregroundStyle(palette.foreground.color)
                        .frame(minWidth: 44)
                    pagerButton("chevron.right", label: "Next request", disabled: position >= count) { index = min(count - 1, index + 1) }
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
/// the provider's choices or RN's fallback for the kind of request, and "Waiting for thread update…" while answering.
struct ThreadPendingApprovalCard: View {
    @Environment(\.goatPalette) private var palette
    let approval: ThreadInlineApprovalCard
    let isResponding: Bool
    let onRespond: (InboxDecisionAction) -> Void

    var body: some View {
        let presentation = ThreadApprovalPresentation.resolve(approval)
        let options = approval.options.isEmpty ? presentation.fallbackOptions : approval.options
        let warning = options.compactMap(\.warning).first
        let disabled = isResponding || !approval.canRespond
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 12) {
                Label {
                    Text(presentation.badge).font(.caption.weight(.medium))
                } icon: {
                    Image(systemName: presentation.symbol).font(.system(size: 13))
                }
                .foregroundStyle(palette.warning.color)
                .accessibilityAddTraits(.isHeader)
                Text(presentation.title).font(.title3.weight(.bold)).foregroundStyle(palette.foreground.color)
            }
            if !approval.summary.isEmpty {
                ThreadFeedScrollBox(maxHeight: 160) {
                    Text(approval.summary)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            if !approval.canRespond {
                Text("The provider process for this request is no longer available. Interrupt or restart the run to continue.")
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if let warning {
                Text(warning).font(.caption).foregroundStyle(palette.warning.color)
            }
            VStack(alignment: .leading, spacing: 12) {
                ThreadWrappingButtons {
                    ForEach(options, id: \.decision) { option in
                        decision(option, disabled: disabled)
                    }
                }
                if isResponding {
                    Text("Waiting for thread update…").font(.caption).foregroundStyle(palette.foregroundMuted.color)
                }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 20, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
    }

    private func decision(_ option: ThreadApprovalOption, disabled: Bool) -> some View {
        let primary = option.decision == .accept
        let colors = primary
            ? ThreadMessageCardView.primaryActionColors(palette: palette, isDisabled: disabled)
            : ThreadMessageCardView.secondaryActionColors(palette: palette, isDisabled: disabled)
        return Button { onRespond(option.decision.action) } label: {
            Text(option.label)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(colors.foreground.color)
                .padding(.horizontal, 14)
                .frame(minHeight: 36)
                .background(Capsule().fill(colors.background.color))
        }
        .buttonStyle(.plain)
        .disabled(disabled)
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
        if appName.hasPrefix("Computer use") || isCua {
            let target = appName.hasPrefix("Computer use:")
                ? appName.dropFirst("Computer use:".count).trimmingCharacters(in: .whitespaces)
                : appName
            return Resolved(badge: "Computer use approval", title: target.isEmpty ? "Computer use" : target,
                            symbol: "desktopcomputer", fallbackOptions: singleCallOptions)
        }
        return Resolved(badge: "Approval needed", title: appName, symbol: "exclamationmark.shield",
                        fallbackOptions: matches(singleCall) ? singleCallOptions : defaultOptions)
    }
}

/// Buttons that wrap to a new line when they do not fit (RN `flex-row flex-wrap gap-2`).
struct ThreadWrappingButtons<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) { content() }
            VStack(alignment: .leading, spacing: 8) { content() }
        }
    }
}

