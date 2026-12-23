import SwiftUI

/// Where a kind body renders: inside a grouped accordion row, or as the Focus view's standalone card
/// (RN renders the same card components in both, `InboxTabScreen.tsx:1115-1200` and `:1375-1562`).
enum InboxBodyPresentation: Sendable, Equatable {
    case row
    case focus
    /// The Decisions route: laid out as Focus, with the paused line printed once by the screen above the card.
    case decisions
}

/// P6G3-02: whether the card body prints "Checking this decision before you answer." itself.
func inboxBodyShowsPausedLine(presentation: InboxBodyPresentation) -> Bool {
    presentation != .decisions
}

/// Expanded row bodies for the five RN kinds (`InboxTabScreen.tsx` accordion).
struct InboxRequestCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: InboxViewModel
    /// The request as it can be answered now (`InboxViewModel.presented`).
    let item: InboxDecisionItem
    let access: InboxRequestAccess
    let queue: [InboxDecisionItem]
    let routes: InboxRoutes
    let client: any GoatCoreClientProtocol
    let onRefresh: @MainActor () async -> Void
    let onOpenThread: () -> Void
    let onRetry: () -> Void
    var presentation: InboxBodyPresentation = .row

    var body: some View {
        // A tight height must not shorten the text: the command under approval has to stay readable in full.
        card.fixedSize(horizontal: false, vertical: true)
    }

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private var links: InboxMarkdownLinks { InboxMarkdownLinks(routes: routes, threadID: item.threadID, machineID: item.machineID) }

    @ViewBuilder
    private var card: some View {
        if presentation != .row {
            content
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .rnInboxCardStyle(palette, radius: 20)
        } else {
            content
                .padding(.horizontal, 16)
                .padding(.vertical, 14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RNWorkspaceSurfaces.cardAlt(for: palette))
                .overlay(alignment: .top) {
                    Rectangle()
                        .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                        .frame(height: GoatTokens.Layout.borderWidth)
                }
        }
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 12) {
            // Focus shows parent and escalation lines above the card (InboxFocusView); rows show them inside.
            if presentation == .row, let parent = item.parentTitle, !parent.isEmpty {
                Text("Asked by an agent in \(parent)")
                    .goatScaledFont(size: 12)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if presentation == .row, item.routedToParent {
                Text("\(item.parentTitle ?? "Its parent agent") is handling this first. You can still answer.")
                    .goatScaledFont(size: 12)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if presentation == .row, let escalation = item.escalation {
                Text("Handed to you by \(escalation.by): \(escalation.reason)")
                    .goatScaledFont(size: 12)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if item.isPaused, inboxBodyShowsPausedLine(presentation: presentation) {
                // RN "Checking this decision before you answer." (InboxTabScreen.tsx:983-987).
                Text("Checking this decision before you answer.")
                    .goatScaledFont(size: 14)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if access.state != .ready {
                InboxRequestStatusView(item: item, access: access, showsTitle: presentation != .row, onRetry: onRetry)
            } else { switch item.kind {
            case .approval:
                approvalBody
            case .userInput:
                if presentation == .decisions {
                    // RN DecisionsRouteScreen.tsx:365 wraps questions in "Fill in the pending answers".
                    Text("Fill in the pending answers")
                        .goatScaledFont(size: 18, weight: .bold)
                        .foregroundStyle(palette.foreground.color)
                } else if presentation == .focus {
                    // RN Focus wraps the questions in an "Answer to continue" card (InboxTabScreen.tsx:1150-1154).
                    Text(GoatL10n.string(.inboxAnswerToContinue, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        .goatScaledFont(size: 18, weight: .semibold)
                        .foregroundStyle(palette.foreground.color)
                }
                questionBody
            case .decision:
                // A decision without choices is answered in words.
                if item.decision?.options.isEmpty == true, !item.questions.isEmpty { questionBody } else { decisionBody }
            case .secret:
                secretBody
            case .handoff:
                handoffBody
            } }
            if presentation == .row, let error = viewModel.itemErrors[item.id] {
                Text(error)
                    .goatScaledFont(size: 12)
                    .foregroundStyle(palette.danger.color)
            }
            if presentation == .row {
                // RN secondary text link (InboxTabScreen.tsx:1574-1584); Focus has its own Open thread button.
                Button(action: onOpenThread) {
                    Text(GoatL10n.string(.threadsOpen, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        .goatScaledFont(size: 12, weight: .medium)
                        .underline()
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(.isLink)
            }
        }
    }

    private var approvalBody: some View {
        let request = item.approval ?? InboxApprovalRequest()
        let options = request.options.isEmpty ? InboxApprovalRequest.defaultOptions : request.options
        // RN option disabled rule (InboxTabScreen.tsx:1407-1411): not live, cannot operate, paused or responding.
        let disabled = !request.isLive || !item.canOperate || item.isPaused || viewModel.inFlightItemIDs.contains(item.id)
        return VStack(alignment: .leading, spacing: 12) {
            if presentation != .row {
                // RN PendingApprovalCard header: badge + title (PendingApprovalCard.tsx:182-198).
                HStack(spacing: 6) {
                    Image(systemName: "exclamationmark.shield")
                        .goatScaledFont(size: 13)
                        .accessibilityHidden(true)
                    Text(GoatL10n.string(.inboxApprovalNeeded, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        .goatScaledFont(size: 13, weight: .medium)
                        .accessibilityAddTraits(.isHeader)
                }
                .foregroundStyle(palette.warning.color)
                Text(request.appName.flatMap { $0.isEmpty ? nil : $0 } ?? item.title)
                    .goatScaledFont(size: 20, weight: .bold)
                    .foregroundStyle(palette.foreground.color)
            }
            if request.detail != nil || request.reason != nil {
                if presentation != .row {
                    // RN PendingApprovalCard (PendingApprovalCard.tsx:332): plain sans-serif body text directly inside
                    // the white card, without an inner grey monospaced box.
                    VStack(alignment: .leading, spacing: 6) {
                        if let detail = request.detail, !detail.isEmpty {
                            Text(detail)
                                .goatScaledFont(size: 15, weight: .regular)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .textSelection(.enabled)
                        }
                        if let reason = request.reason, !reason.isEmpty {
                            Text(reason)
                                .goatScaledFont(size: 13, weight: .regular)
                                .foregroundStyle(palette.warning.color)
                        }
                    }
                } else {
                    // RN inline grouped accordion (InboxTabScreen.tsx:1381-1398): rounded `bg-screen` monospaced box.
                    VStack(alignment: .leading, spacing: 6) {
                        if let detail = request.detail, !detail.isEmpty {
                            Text(detail)
                                .goatScaledFont(size: 12, design: .monospaced)
                                .foregroundStyle(palette.foreground.color)
                                .textSelection(.enabled)
                        }
                        if let reason = request.reason, !reason.isEmpty {
                            Text(reason)
                                .goatScaledFont(size: 12)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.screen.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
            }
            if let warning = request.externalSendWarning, !warning.isEmpty {
                HStack(alignment: .top, spacing: 6) {
                    Image(systemName: "exclamationmark.triangle")
                        .goatScaledFont(size: 12)
                        .accessibilityHidden(true)
                    Text(warning)
                        .goatScaledFont(size: 12, weight: .medium)
                }
                .foregroundStyle(palette.warning.color)
            }
            FlowPills(options: options, disabled: disabled, isFocusCard: presentation != .row) { option in
                let action: InboxDecisionAction = switch option.decision {
                case .accept: .approve
                case .acceptForSession: .approveForSession
                case .acceptAlways: .approveAlways
                case .decline: .deny
                case .cancel: .cancel
                }
                if presentation != .row {
                    Task {
                        if await viewModel.respondApprovalNow(item: item, action: action, client: client, shown: access.requestID) {
                            await onRefresh()
                        }
                    }
                } else {
                    viewModel.stageApproval(
                        item: item,
                        action: action,
                        queue: queue,
                        client: client,
                        shown: access.requestID,
                        onCommitted: onRefresh
                    )
                }
            }
            if presentation != .row, viewModel.inFlightItemIDs.contains(item.id) {
                Text("Waiting for thread update…")
                    .goatScaledFont(size: 12)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            cannotOperateNote
        }
    }

    private var questionBody: some View {
        // The options, custom answer and Submit answers appear only when the answer call exists (P4S3-06).
        let canAnswer = routes.answerUserInput != nil
        return VStack(alignment: .leading, spacing: 12) {
            ForEach(item.questions) { question in
                VStack(alignment: .leading, spacing: 8) {
                    if let header = InboxRequestCopy.header(of: question, copyLocale), !header.isEmpty {
                        Text(header)
                            .goatScaledFont(size: 12, weight: .medium)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    InboxMarkdownText(markdown: question.question, links: links)
                    if canAnswer {
                        ForEach(Array(question.options.enumerated()), id: \.offset) { _, option in
                            questionOption(question: question, option: option)
                        }
                        if question.allowsCustomAnswer {
                            InboxCustomAnswerField(
                                placeholder: "Or type a custom answer",
                                text: customBinding(question),
                                isDisabled: questionControlsDisabled
                            )
                        }
                    }
                }
            }
            if canAnswer {
                InboxSubmitPill(
                    title: waitingTitle(idle: InboxRequestCopy.submitAnswers(copyLocale), busy: InboxRequestCopy.waiting(copyLocale)),
                    isEnabled: hasAnswer && !questionControlsDisabled
                ) {
                    Task {
                        if await viewModel.submitAnswers(item: item, routes: routes, shown: access.requestID) {
                            await onRefresh()
                        }
                    }
                }
                if viewModel.canDismiss(item, client: client) {
                    Button {
                        Task {
                            if await viewModel.dismissQuestion(item: item, using: client, shown: access.requestID) { await onRefresh() }
                        }
                    } label: {
                        Text(GoatL10n.sourceText("Dismiss without answering", ko: "답변하지 않고 닫기", locale: locale))
                            .goatScaledFont(size: 14, weight: .medium)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(questionControlsDisabled)
                }
                cannotOperateNote
            }
        }
    }

    private var decisionBody: some View {
        let decision = item.decision
        let selected = viewModel.decisionOptionIDs[item.id] ?? decision?.recommendedOptionID
        return VStack(alignment: .leading, spacing: 12) {
            Text(decision?.title ?? item.title)
                .goatScaledFont(size: 17, weight: .bold)
                .foregroundStyle(palette.foreground.color)
            if let context = decision?.context, !context.isEmpty {
                InboxMarkdownText(markdown: context, isMuted: true, links: links)
            }
            ForEach(decision?.options ?? []) { option in
                let isSelected = selected == option.id
                Button {
                    viewModel.decisionOptionIDs[item.id] = option.id
                } label: {
                    Text(option.label + (decision?.recommendedOptionID == option.id ? " (recommended)" : ""))
                        .goatScaledFont(size: 14, weight: .medium)
                        .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foreground.color)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(isSelected ? palette.primary.color : palette.screen.color)
                        .clipShape(Capsule())
                }
                .buttonStyle(.plain)
                .disabled(!item.canOperate || item.isPaused)
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
            if let selected, let consequence = decision?.options.first(where: { $0.id == selected })?.consequence {
                Text(consequence)
                    .goatScaledFont(size: 12)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            InboxSubmitPill(
                title: waitingTitle(idle: "Submit decision", busy: "Waiting for the decision to update…"),
                isEnabled: selected != nil && item.canOperate && !item.isPaused && !viewModel.inFlightItemIDs.contains(item.id)
            ) {
                Task {
                    if await viewModel.submitDecision(item: item, using: client, shown: access.requestID) {
                        await onRefresh()
                    }
                }
            }
            cannotOperateNote
        }
    }

    /// Shown only when the computer said that this phone may not operate, and the request is not paused
    /// (InboxTabScreen.tsx:1452-1456,1472-1476,1544-1548).
    @ViewBuilder
    private var cannotOperateNote: some View {
        if access.isPermissionMissing && !item.isPaused {
            Text(InboxRequestCopy.noPermission(item.kind, copyLocale))
                .goatScaledFont(size: 12)
                .foregroundStyle(palette.foregroundMuted.color)
        }
    }

    private var secretBody: some View {
        let secret = item.secret
        let secretDisabled = !item.canOperate || item.isPaused || viewModel.inFlightItemIDs.contains(item.id)
        return VStack(alignment: .leading, spacing: 12) {
            Text(secret?.label ?? "Secret")
                .goatScaledFont(size: 16, weight: .bold)
                .foregroundStyle(palette.foreground.color)
            if let reason = secret?.reason, !reason.isEmpty {
                Text(reason)
                    .goatScaledFont(size: 14)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            // The form appears only when the secret answer call exists (P4S3-07).
            if routes.answerSecretRequest != nil {
            secretFields(secret)
                .disabled(secretDisabled)
            // RN disables Save securely until the reply is complete (SecretRequestCard.tsx:288-304).
            InboxSubmitPill(
                title: waitingTitle(idle: "Save securely", busy: "Saving…"),
                isEnabled: viewModel.canSaveSecret(item) && !secretDisabled
            ) {
                Task {
                    if await viewModel.submitSecret(item: item, routes: routes, declined: false, shown: access.requestID) {
                        await onRefresh()
                    }
                }
            }
            // RN footer row: shield + privacy note, then the text Decline button (SecretRequestCard.tsx:321-344).
            HStack(spacing: 8) {
                HStack(spacing: 6) {
                    Image(systemName: "checkmark.shield")
                        .goatScaledFont(size: 13)
                        .accessibilityHidden(true)
                    if let note = secret?.privacyNote, !note.isEmpty {
                        Text(note)
                            .goatScaledFont(size: 12)
                    }
                }
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, alignment: .leading)
                Button {
                    Task {
                        if await viewModel.submitSecret(item: item, routes: routes, declined: true, shown: access.requestID) {
                            await onRefresh()
                        }
                    }
                } label: {
                    Text("Decline")
                        .goatScaledFont(size: 14, weight: .medium)
                        .foregroundStyle(palette.foreground.color)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .disabled(secretDisabled)
            }
            cannotOperateNote
            }
        }
    }

    private var handoffBody: some View {
        let handoff = item.handoff
        let handoffDisabled = !item.canOperate || item.isPaused || viewModel.inFlightItemIDs.contains(item.id)
        let meta: String = {
            switch handoff?.target {
            case .desktop: return "Desktop · \(handoff?.stateLabel ?? "")"
            case .browser: return "Browser · \(handoff?.stateLabel ?? "")"
            default: return "\(handoff?.kindLabel ?? "Handoff") · \(handoff?.stateLabel ?? "")"
            }
        }()
        return VStack(alignment: .leading, spacing: 12) {
            Text(handoff?.title ?? item.title)
                .goatScaledFont(size: 16, weight: .bold)
                .foregroundStyle(palette.foreground.color)
            if let reason = handoff?.reason, !reason.isEmpty {
                Text(reason)
                    .goatScaledFont(size: 14)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            Text(meta)
                .goatScaledFont(size: 12)
                .foregroundStyle(palette.foregroundMuted.color)
            // The hint and the three actions appear only when the handoff response call exists (P4S3-08).
            if routes.respondHandoff != nil {
            if let human = viewModel.openedHandoffs[item.id] {
                InboxHandoffOpenedDetailsView(
                    human: human,
                    handoff: handoff,
                    isDisabled: handoffDisabled,
                    isBusy: viewModel.inFlightItemIDs.contains(item.id),
                    onOpenURLFailed: { message in
                        viewModel.reportItemError(message, for: item.id)
                    },
                    onComplete: {
                        Task {
                            if await viewModel.respondHandoff(item: item, response: .complete, routes: routes, shown: access.requestID) {
                                await onRefresh()
                            }
                        }
                    }
                )
            } else {
                if handoff?.target == .desktop || handoff?.target == .browser {
                    Text(handoff?.target == .desktop
                        ? "Finish this step on the computer running GOAT, then confirm below."
                        : "Finish this step in the agent's browser tab, then confirm below.")
                        .goatScaledFont(size: 12)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                InboxSubmitPill(
                    title: waitingTitle(idle: "Review request", busy: "Opening…"),
                    isEnabled: !handoffDisabled
                ) {
                    Task { _ = await viewModel.openHandoff(item: item, routes: routes, shown: access.requestID) }
                }
            }
            // RN renders Decline and Cancel request as primary buttons too (HumanHandoffCard.tsx:429-446).
            InboxSubmitPill(title: "Decline", isEnabled: !handoffDisabled) {
                Task {
                    if await viewModel.respondHandoff(item: item, response: .decline, routes: routes, shown: access.requestID) {
                        await onRefresh()
                    }
                }
            }
            if handoff?.canCancel == true {
                InboxSubmitPill(title: "Cancel request", isEnabled: !handoffDisabled) {
                    Task {
                        if await viewModel.respondHandoff(item: item, response: .cancel, routes: routes, shown: access.requestID) {
                            await onRefresh()
                        }
                    }
                }
            }
            cannotOperateNote
            }
        }
    }

    private var hasAnswer: Bool {
        // RN keeps Submit answers off until every question has an answer (answers === null).
        inboxAnswerPayload(for: item, selections: viewModel.questionSelections, customAnswers: viewModel.customAnswers) != nil
    }

    private var questionControlsDisabled: Bool {
        inboxQuestionControlsDisabled(item: item, inFlight: viewModel.inFlightItemIDs.contains(item.id))
    }

    private func waitingTitle(idle: String, busy: String = "Waiting for thread update…") -> String {
        viewModel.inFlightItemIDs.contains(item.id) ? busy : idle
    }

    private func customBinding(_ question: InboxQuestion) -> Binding<String> {
        let key = InboxViewModel.draftKey(itemID: item.id, questionID: question.id)
        return Binding(
            get: { viewModel.customAnswers[key] ?? "" },
            set: { viewModel.setCustomAnswer(itemID: item.id, question: question, text: $0) }
        )
    }

    private func questionOption(question: InboxQuestion, option: InboxQuestionOption) -> some View {
        let selected = viewModel.isOptionSelected(itemID: item.id, question: question, option: option)
        return Button {
            viewModel.toggleOption(itemID: item.id, question: question, option: option)
        } label: {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(InboxRequestCopy.label(of: option, in: question, copyLocale))
                        .goatScaledFont(size: 14, weight: .medium)
                        .foregroundStyle(palette.foreground.color)
                    if let description = option.description, !description.isEmpty {
                        Text(description)
                            .goatScaledFont(size: 12)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                Spacer(minLength: 8)
                if selected {
                    Image(systemName: "checkmark.circle.fill")
                        .foregroundStyle(palette.primary.color)
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 14)
            .frame(minHeight: 48)
            .background(selected ? palette.primary.color.opacity(0.1) : palette.screen.color)
            .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .stroke(selected ? palette.primary.color : palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            }
        }
        .buttonStyle(.plain)
        .disabled(questionControlsDisabled)
    }

    @ViewBuilder
    private func secretFields(_ secret: InboxSecretRequest?) -> some View {
        switch secret?.requestKind {
        case .login:
            InboxSecretField(placeholder: "Username", isSecure: false, text: secretBinding(\InboxViewModel.secretUsernames))
            InboxSecretField(placeholder: "Password", isSecure: true, text: secretBinding(\InboxViewModel.secretPasswords))
            InboxSecretField(
                placeholder: "Authenticator setup key (optional)",
                isSecure: true,
                text: secretBinding(\InboxViewModel.secretAuthenticators)
            )
        case .card:
            // RN CARD_FIELDS (SecretRequestCard.tsx:33-39); CVC is a secure field.
            ForEach(InboxCardField.allCases) { field in
                InboxSecretField(placeholder: field.label, isSecure: field == .cvc, text: cardBinding(field))
            }
        default:
            InboxSecretField(
                placeholder: secret?.placeholder ?? "Paste the secret",
                isSecure: true,
                text: secretBinding(\InboxViewModel.secretValues)
            )
        }
    }

    private func cardBinding(_ field: InboxCardField) -> Binding<String> {
        Binding(
            get: { viewModel.secretCardFields[item.id]?[field.rawValue] ?? "" },
            set: { viewModel.secretCardFields[item.id, default: [:]][field.rawValue] = $0 }
        )
    }

    private func secretBinding(_ keyPath: ReferenceWritableKeyPath<InboxViewModel, [String: String]>) -> Binding<String> {
        Binding(
            get: { viewModel[keyPath: keyPath][item.id] ?? "" },
            set: { viewModel[keyPath: keyPath][item.id] = $0 }
        )
    }
}

private struct FlowPills: View {
    @Environment(\.goatPalette) private var palette
    let options: [InboxApprovalOption]
    let disabled: Bool
    let isFocusCard: Bool
    let onSelect: (InboxApprovalOption) -> Void

    var body: some View {
        InboxWrappingFlowLayout(spacing: 8) {
            ForEach(options, id: \.decision) { option in
                let primary = option.decision == .accept
                Button {
                    onSelect(option)
                } label: {
                    Text(option.label)
                        .goatScaledFont(size: isFocusCard ? 14 : 13, weight: primary ? .semibold : .medium)
                        .foregroundStyle(primary ? palette.primaryForeground.color : palette.foreground.color)
                        .padding(.horizontal, isFocusCard ? 18 : 16)
                        .frame(minHeight: isFocusCard ? 48 : GoatTokens.Layout.minTouchTarget)
                        .background(
                            primary
                                ? palette.primary.color
                                : (isFocusCard
                                    ? RNWorkspaceSurfaces.rnSecondaryPill(for: palette)
                                    : RNWorkspaceSurfaces.rnGroupedCard(for: palette))
                        )
                        .clipShape(Capsule())
                        .overlay {
                            if !primary && !isFocusCard {
                                Capsule().stroke(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            }
                        }
                }
                .buttonStyle(.plain)
                .disabled(disabled)
                .opacity(disabled ? 0.5 : 1)
            }
        }
    }
}

/// Wrapping horizontal flow layout matching RN `flex-row flex-wrap gap-2` so 3 approval pills stay crisp on 390pt phones
/// and never overflow or return non-finite dimensions under `.infinity` proposals or Accessibility Dynamic Type.
struct InboxWrappingFlowLayout: Layout {
    let spacing: CGFloat

    init(spacing: CGFloat = 8) {
        self.spacing = spacing
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let finiteMaxWidth = proposal.width.flatMap { $0.isFinite ? max(0, $0) : nil }
        let maxWidth = finiteMaxWidth ?? .greatestFiniteMagnitude
        let childProposal = ProposedViewSize(width: finiteMaxWidth, height: nil)
        var currentX: CGFloat = 0
        var currentY: CGFloat = 0
        var rowHeight: CGFloat = 0
        var maxUsedWidth: CGFloat = 0

        for subview in subviews {
            let raw = subview.sizeThatFits(childProposal)
            let clampedWidth = finiteMaxWidth.map { min(raw.width, $0) } ?? raw.width
            if currentX > 0 && currentX + clampedWidth > maxWidth {
                currentX = 0
                currentY += rowHeight + spacing
                rowHeight = 0
            }
            maxUsedWidth = max(maxUsedWidth, currentX + clampedWidth)
            rowHeight = max(rowHeight, raw.height)
            currentX += clampedWidth + spacing
        }
        return CGSize(width: finiteMaxWidth ?? maxUsedWidth, height: currentY + rowHeight)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let maxWidth = max(0, bounds.width)
        let childProposal = ProposedViewSize(width: maxWidth, height: nil)
        var currentX: CGFloat = 0
        var currentY: CGFloat = 0
        var rowHeight: CGFloat = 0

        for subview in subviews {
            let raw = subview.sizeThatFits(childProposal)
            let clampedWidth = min(raw.width, maxWidth)
            if currentX > 0 && currentX + clampedWidth > maxWidth {
                currentX = 0
                currentY += rowHeight + spacing
                rowHeight = 0
            }
            subview.place(
                at: CGPoint(x: bounds.minX + currentX, y: bounds.minY + currentY),
                proposal: ProposedViewSize(width: clampedWidth, height: raw.height)
            )
            rowHeight = max(rowHeight, raw.height)
            currentX += clampedWidth + spacing
        }
    }
}
