import SwiftUI

/// Lettered circular choice badge (`A`, `B`, `C`, ...) matching RN `GoatBotChoiceBadge`.
struct GoatBotChoiceBadgeView: View {
    @Environment(\.goatPalette) private var palette
    let letter: String
    let isSelected: Bool

    var body: some View {
        Text(letter)
            .font(.caption.weight(.semibold))
            .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foregroundMuted.color)
            .frame(width: 24, height: 24)
            .background(
                Circle().fill(isSelected ? palette.primary.color : palette.recessedTray.color)
            )
            .overlay(
                Circle().strokeBorder(
                    isSelected ? palette.primary.color : palette.border.color,
                    lineWidth: GoatTokens.Layout.hairlineWidth
                )
            )
    }
}

/// Interactive structured question card for Bot Chat (RN `MobileBotQuestions` + `GoatBotQuestionCard`
/// + `PendingUserInputCard` parity): supports single-select, multi-select, `"Something else"` custom
/// text input, answer submission, and optional dismissal.
public struct GoatBotQuestionCardView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @State private var expandedCustomQuestions: Set<String> = []
    @FocusState private var focusedCustomQuestionID: String?
    @Environment(\.goatBotDockReveal) private var dockReveal

    let request: GoatBotQuestionRequest
    let drafts: [String: ThreadUserInputDraftAnswer]
    let isResponding: Bool
    let isClosed: Bool
    let error: String?
    let staticLayout: Bool
    let onToggleOption: (_ questionID: String, _ optionValue: String) -> Void
    let onChangeCustomAnswer: (_ questionID: String, _ text: String) -> Void
    let onSubmit: () -> Void
    let onDismiss: () -> Void

    public init(
        request: GoatBotQuestionRequest,
        drafts: [String: ThreadUserInputDraftAnswer],
        isResponding: Bool,
        isClosed: Bool,
        error: String?,
        staticLayout: Bool = false,
        onToggleOption: @escaping (_ questionID: String, _ optionValue: String) -> Void,
        onChangeCustomAnswer: @escaping (_ questionID: String, _ text: String) -> Void,
        onSubmit: @escaping () -> Void,
        onDismiss: @escaping () -> Void
    ) {
        self.request = request
        self.drafts = drafts
        self.isResponding = isResponding
        self.isClosed = isClosed
        self.error = error
        self.staticLayout = staticLayout
        self.onToggleOption = onToggleOption
        self.onChangeCustomAnswer = onChangeCustomAnswer
        self.onSubmit = onSubmit
        self.onDismiss = onDismiss
    }

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private var controlsDisabled: Bool {
        !request.canRespond || !request.canOperate || isResponding || isClosed
    }

    private var resolvedAnswers: [String: ThreadUserInputAnswer]? {
        ThreadUserInputDraft.answers(for: request.questions, drafts: drafts)
    }

    private var canSubmit: Bool {
        resolvedAnswers != nil && !controlsDisabled
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            card
            if let error {
                Text(error)
                    .font(.subheadline)
                    .foregroundStyle(palette.danger.color)
                    .accessibilityAddTraits(.updatesFrequently)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .onChange(of: focusedCustomQuestionID) { _, focused in
            dockReveal?(focused.map { Self.revealID(request: request, focusedQuestionID: $0) })
        }
    }

    /// What stays in view while a typed answer has the keyboard: Submit when the card asks one question (its field sits
    /// right above it), else the focused field.
    static func revealID(request: GoatBotQuestionRequest, focusedQuestionID: String) -> String {
        request.questions.count == 1 ? footerID(request.requestID) : fieldID(request.requestID, focusedQuestionID)
    }

    static func footerID(_ requestID: String) -> String { "goat-bot-question-footer-\(requestID)" }
    static func fieldID(_ requestID: String, _ questionID: String) -> String { "goat-bot-question-field-\(requestID)-\(questionID)" }

    private var card: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 6) {
                Image(systemName: request.kind == .decision ? "checklist" : "questionmark.bubble")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                Text(request.kind == .decision ? BotL10n.decisionBadge(copyLocale) : BotL10n.questionBadge(copyLocale))
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .accessibilityAddTraits(.isHeader)
            }

            if !request.canRespond {
                Text(BotL10n.notResumable(copyLocale))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }

            ForEach(request.questions) { question in
                questionSection(question)
            }

            footerActions
                .id(Self.footerID(request.requestID))
        }
        .padding(GoatBotFullMetrics.approvalPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatBotFullMetrics.approvalRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatBotFullMetrics.approvalRadius, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func questionSection(_ question: ThreadUserInputQuestion) -> some View {
        let draft = drafts[question.id]
        let typed = draft?.customAnswer ?? ""
        let showsCustomField = question.allowCustomAnswer && (
            question.options.isEmpty
                || !typed.isEmpty
                || question.initialAnswer != nil
                || expandedCustomQuestions.contains(question.id)
        )
        return VStack(alignment: .leading, spacing: 8) {
            if !question.header.isEmpty {
                Text(question.header)
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            Text(question.question)
                .font(.callout.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)

            VStack(alignment: .leading, spacing: 6) {
                ForEach(Array(question.options.enumerated()), id: \.element.submitValue) { index, option in
                    optionRow(option, index: index, question: question, draft: draft)
                }

                if question.allowCustomAnswer {
                    somethingElseRow(
                        question: question,
                        letterIndex: question.options.count,
                        isExpanded: showsCustomField,
                        hasCustomText: !typed.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    )
                    if showsCustomField {
                        customAnswerField(question: question, typed: typed)
                    }
                }
            }
        }
    }

    private func optionRow(
        _ option: ThreadUserInputOption,
        index: Int,
        question: ThreadUserInputQuestion,
        draft: ThreadUserInputDraftAnswer?
    ) -> some View {
        let selected = ThreadUserInputDraft.isSelected(option.submitValue, in: question, draft: draft)
        let letter = GoatBotQuestionChoiceLetter.letter(for: index)
        let description = option.description == option.label ? nil : option.description
        return Button {
            onToggleOption(question.id, option.submitValue)
            if !question.multiSelect {
                expandedCustomQuestions.remove(question.id)
                if focusedCustomQuestionID == question.id { focusedCustomQuestionID = nil }
            }
        } label: {
            HStack(spacing: 10) {
                GoatBotChoiceBadgeView(letter: letter, isSelected: selected)
                VStack(alignment: .leading, spacing: 2) {
                    Text(option.label)
                        .font(.subheadline.weight(selected ? .semibold : .regular))
                        .foregroundStyle(palette.foreground.color)
                        .multilineTextAlignment(.leading)
                    if let description, !description.isEmpty {
                        Text(description)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .multilineTextAlignment(.leading)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if question.multiSelect {
                    Image(systemName: selected ? "checkmark.square.fill" : "square")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(selected ? palette.primary.color : palette.iconMuted.color)
                } else if selected {
                    Image(systemName: "checkmark.circle.fill")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(palette.primary.color)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(selected ? palette.primary.color.opacity(0.08) : palette.card.color)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(
                        selected ? palette.primary.color : palette.border.color,
                        lineWidth: GoatTokens.Layout.hairlineWidth
                    )
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(controlsDisabled)
        .opacity(controlsDisabled ? 0.5 : 1)
        .accessibilityLabel("\(letter). \(option.label)")
        .accessibilityValue(question.multiSelect ? (selected ? BotL10n.checked(copyLocale) : BotL10n.unchecked(copyLocale)) : "")
        .accessibilityAddTraits(selected ? [.isSelected] : [])
    }

    private func somethingElseRow(
        question: ThreadUserInputQuestion,
        letterIndex: Int,
        isExpanded: Bool,
        hasCustomText: Bool
    ) -> some View {
        let letter = GoatBotQuestionChoiceLetter.letter(for: letterIndex)
        return Button {
            expandedCustomQuestions.insert(question.id)
            focusedCustomQuestionID = question.id
        } label: {
            HStack(spacing: 10) {
                GoatBotChoiceBadgeView(letter: letter, isSelected: hasCustomText)
                Text(BotL10n.somethingElse(copyLocale))
                    .font(.subheadline.weight(hasCustomText ? .semibold : .regular))
                    .foregroundStyle(hasCustomText ? palette.foreground.color : palette.foregroundMuted.color)
                Spacer(minLength: 0)
                if isExpanded && !hasCustomText {
                    Image(systemName: "pencil")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                } else if hasCustomText {
                    Image(systemName: "checkmark.circle.fill")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(palette.primary.color)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(hasCustomText ? palette.primary.color.opacity(0.08) : palette.card.color)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(
                        hasCustomText ? palette.primary.color : palette.border.color,
                        lineWidth: GoatTokens.Layout.hairlineWidth
                    )
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(controlsDisabled)
        .opacity(controlsDisabled ? 0.5 : 1)
        .accessibilityLabel(BotL10n.somethingElse(copyLocale))
        .accessibilityHint(BotL10n.somethingElseHint(copyLocale))
    }

    private func customAnswerField(question: ThreadUserInputQuestion, typed: String) -> some View {
        Group {
            if staticLayout {
                Text(typed.isEmpty ? BotL10n.customAnswerPlaceholder(copyLocale) : typed)
                    .foregroundStyle(typed.isEmpty ? palette.foregroundMuted.color : palette.foreground.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                TextField(
                    BotL10n.customAnswerPlaceholder(copyLocale),
                    text: Binding(
                        get: { drafts[question.id]?.customAnswer ?? "" },
                        set: { onChangeCustomAnswer(question.id, $0) }
                    ),
                    axis: .vertical
                )
                .focused($focusedCustomQuestionID, equals: question.id)
                .lineLimit(1...4)
            }
        }
        .font(.callout)
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .background(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .fill(palette.screen.color)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .disabled(controlsDisabled)
        .id(Self.fieldID(request.requestID, question.id))
    }

    @ViewBuilder
    private var footerActions: some View {
        if isClosed {
            VStack(alignment: .leading, spacing: 4) {
                Text(BotL10n.requestClosedTitle(copyLocale))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                Text(BotL10n.requestClosedDetail(copyLocale))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
        } else {
            VStack(alignment: .leading, spacing: 8) {
                GoatBotPillButton(
                    label: request.questions.count == 1
                        ? BotL10n.submitAnswer(copyLocale)
                        : BotL10n.submitAnswers(copyLocale),
                    isPrimary: true,
                    isDisabled: !canSubmit,
                    action: onSubmit
                )
                if request.dismissible {
                    Button(BotL10n.dismissWithoutAnswering(copyLocale), action: onDismiss)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(maxWidth: .infinity, minHeight: 36)
                        .buttonStyle(.plain)
                        .disabled(isResponding || !request.canOperate)
                }
                if isResponding {
                    Text(BotL10n.sendingAnswer(copyLocale))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                if !request.canOperate {
                    Text(BotL10n.cannotAnswer(copyLocale))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
        }
    }
}

/// Renders all open structured question cards above the Bot Chat composer.
struct GoatBotQuestionCardsStack: View {
    let viewModel: GoatBotFullViewModel
    let staticLayout: Bool

    var body: some View {
        VStack(spacing: 0) {
            ForEach(viewModel.questions) { request in
                GoatBotQuestionCardView(
                    request: request,
                    drafts: viewModel.questionDrafts[request.requestID] ?? [:],
                    isResponding: viewModel.questionsInFlight.contains(request.requestID),
                    isClosed: viewModel.closedQuestionIDs.contains(request.requestID),
                    error: viewModel.questionErrors[request.requestID],
                    staticLayout: staticLayout,
                    onToggleOption: { questionID, optionValue in
                        viewModel.toggleQuestionOption(
                            requestID: request.requestID,
                            questionID: questionID,
                            optionValue: optionValue
                        )
                    },
                    onChangeCustomAnswer: { questionID, text in
                        viewModel.setQuestionCustomAnswer(
                            requestID: request.requestID,
                            questionID: questionID,
                            text: text
                        )
                    },
                    onSubmit: {
                        Task { await viewModel.submitQuestion(request) }
                    },
                    onDismiss: {
                        Task { await viewModel.dismissQuestion(request) }
                    }
                )
                .modifier(SecretTextWarning(
                    scope: viewModel.questionSecretScope(request.requestID),
                    text: { viewModel.resolvedQuestionAnswers(for: request).map(SecretAnswerText.joined) ?? "" },
                    onHide: { viewModel.hideKeysInQuestion(request.requestID) },
                    onSend: { Task { await viewModel.submitQuestion(request) } }
                ))
            }
        }
    }
}

/// Inline lettered options + `"Something else"` rendered inside a bot message bubble when the row
/// carries quick-choice `options` (RN `GoatBotQuestionCard`, `GoatBotMessageParts.tsx:478-561`).
struct GoatBotInlineQuestionOptionsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let options: [String]
    let canAnswer: Bool
    let onPick: (String) -> Void
    let onSomethingElse: () -> Void

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(Array(options.enumerated()), id: \.offset) { index, option in
                let letter = GoatBotQuestionChoiceLetter.letter(for: index)
                Button {
                    onPick(option)
                } label: {
                    HStack(spacing: 10) {
                        GoatBotChoiceBadgeView(letter: letter, isSelected: false)
                        Text(option)
                            .font(.subheadline)
                            .foregroundStyle(palette.foreground.color)
                            .multilineTextAlignment(.leading)
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 6)
                    .padding(.vertical, 6)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(!canAnswer)
                .opacity(canAnswer ? 1 : 0.5)
                .accessibilityLabel("\(letter). \(option)")
            }
            Button(action: onSomethingElse) {
                HStack(spacing: 10) {
                    GoatBotChoiceBadgeView(
                        letter: GoatBotQuestionChoiceLetter.letter(for: options.count),
                        isSelected: false
                    )
                    Text(BotL10n.somethingElse(copyLocale))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 6)
                .padding(.vertical, 6)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!canAnswer)
            .opacity(canAnswer ? 1 : 0.5)
            .accessibilityLabel(BotL10n.somethingElse(copyLocale))
            .accessibilityHint(BotL10n.typeAnswerInMessageField(copyLocale))
        }
        .padding(.top, 6)
    }
}
