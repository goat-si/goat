import SwiftUI

/// RN `PendingUserInputCard` + `PendingUserInputBody` (`PendingUserInputCard.tsx:120-235`, `PendingUserInputBody.tsx:100-215`):
/// a collapsed "User input needed · N questions" bar, or the open card with every question, its header, its options
/// (label, description, a tick when chosen), "Or type a custom answer", "Submit answers" and, when the request allows
/// it, "Dismiss without answering". Choosing an option only selects it; Submit answers sends every answer at once.
struct ThreadPendingQuestionCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    @Environment(\.pendingSlotScroller) private var slotScroller
    let request: ThreadAskRequestCard
    @Binding var isCollapsed: Bool
    let isResponding: Bool
    var isStopping: Bool = false
    @Binding var drafts: [String: ThreadUserInputDraftAnswer]
    /// A submit or send dismisses the keyboard. Feed taps use the separate reveal path below.
    var dismissRequests = 0
    /// The thread's feed taps (they leave this card's keyboard up, RN collapseComposer blurs only the composer).
    var feedTapRequests = 0
    let onSubmit: ([String: ThreadUserInputAnswer]) -> Void
    let onDismiss: () -> Void
    /// RN `PendingUserInputCard.tsx:107-115`: circular danger Stop button beside the collapse control and in the collapsed bar.
    var onStopThread: (() -> Void)? = nil
    /// The tap targets (tests read them); nil keeps the card's own.
    var tapTargets: ThreadQuestionCardTapTargets? = nil
    /// A tap on the card that nothing on it takes.
    var onCloseKeyboard: () -> Void = {}
    /// Where the card is shown. A child's question can be on two screens at once, each with its own typed answer.
    var place = "thread"
    @FocusState private var focusedQuestionID: String?
    @State private var ownTapTargets = ThreadQuestionCardTapTargets()

    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }

    private var targets: ThreadQuestionCardTapTargets { tapTargets ?? ownTapTargets }

    private var questionCountLabel: String {
        request.questions.count == 1 ? GoatL10n.sourceText("1 question", locale: locale) : GoatL10n.sourceText("\(request.questions.count) questions", locale: locale)
    }

    /// RN `ControlPill` `variant="danger"` (`PendingUserInputCard.tsx:107-115`, `ControlPill.tsx:55-68`):
    /// 44x44pt circular soft-red pill with red `stop.fill` square icon.
    @ViewBuilder
    private var stopButton: some View {
        if let onStopThread {
            let isDark = ThreadRNFeedStyle.isDark(palette)
            Button(action: onStopThread) {
                Image(systemName: "stop.fill")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.danger.color)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .background(palette.danger.color.opacity(isDark ? 0.22 : 0.12), in: Circle())
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .disabled(isStopping)
            .opacity(isStopping ? 0.5 : 1)
            .accessibilityLabel(GoatL10n.sourceText("Stop", locale: locale))
        }
    }

    var body: some View {
        if isCollapsed {
            HStack(spacing: 8) {
                Button { withAnimation(.snappy(duration: 0.22)) { isCollapsed = false } } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "questionmark.bubble").font(.system(size: 13))
                        Text(GoatL10n.sourceText("User input needed", locale: locale)).font(.caption.weight(.medium))
                        Text(questionCountLabel).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.up").font(.system(size: 12, weight: .semibold)).foregroundStyle(palette.iconMuted.color)
                    }
                    .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                    .frame(minHeight: 40)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Expand user input, \(questionCountLabel)", locale: locale))
                stopButton
            }
            .padding(.leading, 16)
            .padding(.trailing, onStopThread == nil ? 12 : 4)
            .padding(.vertical, 4)
            .background(Capsule().fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
            .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        } else {
            card.questionAnswerFocus(dismissRequests: dismissRequests) { focusedQuestionID = nil }
        }
    }

    private var card: some View {
        let answers = ThreadUserInputDraft.answers(for: request.questions, drafts: drafts)
        let disabled = isResponding || !request.canRespond
        return VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 8) {
                Button { withAnimation(.snappy(duration: 0.22)) { isCollapsed = true } } label: {
                    HStack(alignment: .top, spacing: 8) {
                        VStack(alignment: .leading, spacing: 6) {
                            HStack(spacing: 6) {
                                Image(systemName: "questionmark.bubble").font(.system(size: 13))
                                Text(GoatL10n.sourceText("User input needed", locale: locale)).font(.system(size: 13, weight: .medium))
                            }
                            .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                            Text(GoatL10n.sourceText("Fill in the pending answers", locale: locale))
                                .font(.system(size: 19, weight: .bold))
                                .foregroundStyle(palette.foreground.color)
                        }
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.down")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .frame(width: 32, height: 32)
                            .background(Circle().fill(palette.recessedTray.color))
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Collapse user input", locale: locale))
                stopButton
            }

            // The questions scroll inside a capped box so Submit stays in reach (RN `PendingUserInputCard.tsx:198-235`).
            ThreadFeedScrollBox(maxHeight: 320) {
                ScrollViewReader { reader in
                    VStack(alignment: .leading, spacing: 10) {
                        if !request.canRespond {
                            Text(GoatL10n.sourceText("The provider process for this request is no longer available. Interrupt or restart the run to continue.", locale: locale))
                                .font(.subheadline)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .questionTextTap(onCloseKeyboard)
                        }
                        ForEach(request.questions) { question in
                            if request.canRespond {
                                questionBlock(question, disabled: disabled)
                            } else {
                                // A dead request keeps its questions readable and offers nothing to answer them with.
                                ThreadQuestionPrompt(question: question, onCloseKeyboard: onCloseKeyboard)
                                    .padding(.top, 4)
                            }
                        }
                    }
                    // RN keeps the focused answer in view: its questions scroll with Submit pinned under them
                    // (PendingUserInputCard.tsx:198-235) and UIKit scrolls the focused input into view. Here the card's
                    // box scrolls to the field and the card slot to Submit, on focus and again once the keyboard is up.
                    .onChange(of: focusedQuestionID) { _, focused in
                        revealFocusedAnswer(focused, in: reader)
                    }
                    // A feed tap leaves this card's keyboard up (RN blurs only the composer) and must not leave the
                    // focused answer under it: whatever moved the cards meanwhile, bring the field and Submit back.
                    .onChange(of: feedTapRequests) { _, _ in
                        revealFocusedAnswer(focusedQuestionID, in: reader)
                    }
                    #if canImport(UIKit)
                    .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidShowNotification)) { note in
                        if WorkspaceKeyboardState.isKeyboard(shownBy: note) { revealFocusedAnswer(focusedQuestionID, in: reader) }
                    }
                    #endif
                }
            }

            if request.canRespond { submitButton(answers: answers, disabled: disabled) }

            // Not an answer, so a dead request keeps it: it is the way out when the run cannot be stopped.
            if request.dismissible {
                Button(GoatL10n.sourceText("Dismiss without answering", locale: locale), action: onDismiss)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                    .buttonStyle(.plain)
                    .disabled(isResponding)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 20, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        // RN PendingUserInputCard.tsx:198-202 (keyboardShouldPersistTaps "handled"): a tap on the card that no option,
        // button or field takes closes the keyboard; the children's own gestures win.
        .contentShape(Rectangle())
        .onTapGesture { location in
            switch targets.resolve(location) {
            case .focusAnswer(let questionID): focusedQuestionID = questionID
            case .closeKeyboard: onCloseKeyboard()
            }
        }
        .coordinateSpace(.named(ThreadQuestionCardTapTargets.space))
        .modifier(SecretTextWarning(
            scope: secretScope, text: { answers.map(SecretAnswerText.joined) ?? "" },
            onHide: { for (id, draft) in drafts { drafts[id]?.customAnswer = SecretAnswerText.withoutKeys(draft.customAnswer) } },
            onSend: { if let answers { submit(answers) } }
        ))
    }

    private var secretScope: String { SecretAnswerText.scope(request.decisionID, in: place) }

    private func submit(_ answers: [String: ThreadUserInputAnswer]) {
        if SecretAnswerText.allows(answers, in: secretScope) { onSubmit(answers) }
    }

    @ViewBuilder
    private func submitButton(answers: [String: ThreadUserInputAnswer]?, disabled: Bool) -> some View {
        let colors = answers == nil
            ? ThreadMessageCardView.secondaryActionColors(palette: palette, isDisabled: disabled)
            : ThreadMessageCardView.primaryActionColors(palette: palette, isDisabled: disabled)
        Button { if let answers { submit(answers) } } label: {
            Text(GoatL10n.sourceText("Submit answers", locale: locale))
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(colors.foreground.color)
                .frame(maxWidth: .infinity, minHeight: 44)
                .background(Capsule().fill(colors.background.color))
        }
        .buttonStyle(.plain)
        .disabled(answers == nil || disabled)
        .id(Self.submitID(request.decisionID))
    }

    private func questionBlock(_ question: ThreadUserInputQuestion, disabled: Bool) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            ThreadQuestionPrompt(question: question, onCloseKeyboard: onCloseKeyboard)
            ForEach(Array(question.options.enumerated()), id: \.offset) { index, option in
                optionRow(option, question: question, disabled: disabled)
                if let preview = option.preview {
                    // RN draws the option's preview as markdown under its row (PendingUserInputBody.tsx:194-204).
                    ThreadMarkdownRendererView(markdown: preview)
                        .id("\(request.decisionID):\(question.id):\(index)")
                        .padding(.horizontal, 14)
                }
            }
            if question.allowCustomAnswer {
                Group {
                    if staticRendering {
                        // Headless evidence renders cannot draw a text field; show its placeholder or text instead.
                        let typed = drafts[question.id]?.customAnswer ?? ""
                        Text(typed.isEmpty ? GoatL10n.sourceText("Or type a custom answer", locale: locale) : typed)
                            .foregroundStyle(typed.isEmpty ? palette.foregroundMuted.color : palette.foreground.color)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    } else {
                        TextField(GoatL10n.sourceText("Or type a custom answer", locale: locale), text: customAnswerBinding(question), axis: .vertical)
                            .focused($focusedQuestionID, equals: question.id)
                            .id(Self.customAnswerID(question.id))
                    }
                }
                .font(.system(size: 16))
                .padding(.horizontal, 14)
                .padding(.vertical, 12)
                .frame(minHeight: 54)
                .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(ThreadRNFeedStyle.customAnswerInputBg(for: palette).color))
                .overlay(
                    RoundedRectangle(cornerRadius: 16, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(ThreadQuestionCardTapTargets.space)) } action: {
                    targets.answerFields[question.id] = $0
                }
                .onDisappear { targets.answerFields[question.id] = nil }
                .disabled(disabled)
            }
        }
        .padding(.top, 4)
    }

    static func customAnswerID(_ questionID: String) -> String { "custom-answer-\(questionID)" }
    static func submitID(_ decisionID: String) -> String { "submit-answers-\(decisionID)" }

    private func revealFocusedAnswer(_ focused: String?, in reader: ScrollViewProxy) {
        guard let focused else { return }
        reader.scrollTo(Self.customAnswerID(focused), anchor: .bottom)
        slotScroller?.scrollTo(Self.submitID(request.decisionID), .bottom)
    }

    private func customAnswerBinding(_ question: ThreadUserInputQuestion) -> Binding<String> {
        Binding(
            get: { drafts[question.id]?.customAnswer ?? "" },
            set: { drafts[question.id] = ThreadUserInputDraft.settingCustomAnswer($0, for: question, draft: drafts[question.id]) }
        )
    }

    private func optionRow(_ option: ThreadUserInputOption, question: ThreadUserInputQuestion, disabled: Bool) -> some View {
        let selected = ThreadUserInputDraft.isSelected(option.submitValue, in: question, draft: drafts[question.id])
        let description = option.description == option.label ? nil : option.description
        return Button {
            drafts[question.id] = ThreadUserInputDraft.toggling(option.submitValue, in: question, draft: drafts[question.id])
        } label: {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(option.label)
                        .font(.subheadline.weight(selected ? .bold : .medium))
                        .foregroundStyle(selected ? palette.foreground.color : ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                    if let description {
                        Text(description).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if selected {
                    Image(systemName: "checkmark.circle.fill").font(.system(size: 18)).foregroundStyle(palette.primary.color)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
            .frame(minHeight: 48)
            .background(
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .fill(selected ? palette.primary.color.opacity(0.1) : ThreadRNFeedStyle.customAnswerInputBg(for: palette).color)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .strokeBorder(selected ? palette.primary.color : palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .accessibilityValue(question.multiSelect ? (selected ? GoatL10n.sourceText("checked", locale: locale) : GoatL10n.sourceText("unchecked", locale: locale)) : "")
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }
}

extension View {
    func questionAnswerFocus(dismissRequests: Int, clear: @escaping () -> Void) -> some View {
        onChange(of: dismissRequests) { _, _ in clear() }
            .onDisappear(perform: clear)
    }
}

/// Put the gesture inside the questions scroll, separate from the options and answer pill.
struct ThreadQuestionPrompt: View {
    @Environment(\.goatPalette) private var palette
    let question: ThreadUserInputQuestion
    let onCloseKeyboard: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if !question.header.isEmpty {
                Text(question.header)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
            }
            ThreadMarkdownRendererView(
                blocks: MarkdownBlockParser.parseCached(question.question),
                isMutedProse: false
            )
        }
        .questionTextTap(onCloseKeyboard)
    }
}

private extension View {
    func questionTextTap(_ close: @escaping () -> Void) -> some View {
        frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
            .onTapGesture(perform: close)
    }
}
