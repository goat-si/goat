import Observation
import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// RN GoatBotMessageActions menu (GoatBotMessageActions.tsx:77-81): Copy, Select text, Share, in this order.
enum GoatBotMessageAction: String, CaseIterable, Sendable {
    case copy
    case selectText
    case share

    var title: String {
        localizedTitle(locale: GoatL10n.activeLocale)
    }

    /// Same titles as the matching bubble actions.
    func localizedTitle(locale: Locale) -> String {
        let action: GoatBotBubbleAction = switch self {
        case .copy: .copy
        case .selectText: .selectText
        case .share: .share
        }
        return action.title(locale: locale)
    }

    var systemImage: String {
        switch self {
        case .copy: "doc.on.doc"
        case .selectText: "character.cursor.ibeam"
        case .share: "square.and.arrow.up"
        }
    }
}

/// Full bubble action set matching Android Beta .17 (`GoatBotMessageActions.kt:55-68`, `S2-P1-1`):
/// Copy, Select text, Share, Quote reply, Retry, Edit, Cancel queued, and Delete.
public enum GoatBotBubbleAction: String, CaseIterable, Sendable, Equatable {
    case copy
    case selectText
    case share
    case quoteReply
    case retry
    case edit
    case cancelQueued
    case delete

    public var isDestructive: Bool {
        self == .cancelQueued || self == .delete
    }

    public func title(locale: Locale = GoatL10n.activeLocale) -> String {
        switch self {
        case .copy:
            return BotL10n.text(locale, en: "Copy", de: "Kopieren", es: "Copiar", fr: "Copier",
                                ja: "コピー", ko: "복사", ptBR: "Copiar", ru: "Копировать", zh: "复制")
        case .selectText:
            return BotL10n.text(locale, en: "Select text", de: "Text auswählen", es: "Seleccionar texto",
                                fr: "Sélectionner le texte", ja: "テキストを選択", ko: "텍스트 선택",
                                ptBR: "Selecionar texto", ru: "Выбрать текст", zh: "选择文本")
        case .share:
            return BotL10n.text(locale, en: "Share", de: "Teilen", es: "Compartir", fr: "Partager",
                                ja: "共有", ko: "공유", ptBR: "Compartilhar", ru: "Поделиться", zh: "分享")
        case .quoteReply:
            return BotL10n.text(locale, en: "Quote reply", de: "Mit Zitat antworten", es: "Responder citando",
                                fr: "Répondre en citant", ja: "引用して返信", ko: "인용 답장",
                                ptBR: "Responder com citação", ru: "Ответить с цитатой", zh: "引用回复")
        case .retry:
            return BotL10n.text(locale, en: "Retry", de: "Erneut versuchen", es: "Reintentar", fr: "Réessayer",
                                ja: "再試行", ko: "다시 시도", ptBR: "Tentar novamente", ru: "Повторить", zh: "重试")
        case .edit:
            return BotL10n.text(locale, en: "Edit", de: "Bearbeiten", es: "Editar", fr: "Modifier",
                                ja: "編集", ko: "수정", ptBR: "Editar", ru: "Изменить", zh: "编辑")
        case .cancelQueued:
            return BotL10n.text(locale, en: "Cancel queued", de: "Aus Warteschlange entfernen", es: "Cancelar en cola",
                                fr: "Annuler l’envoi en file", ja: "キュー待ちを取り消す", ko: "대기 취소",
                                ptBR: "Cancelar da fila", ru: "Убрать из очереди", zh: "取消排队")
        case .delete:
            return BotL10n.text(locale, en: "Delete", de: "Löschen", es: "Eliminar", fr: "Supprimer",
                                ja: "削除", ko: "삭제", ptBR: "Excluir", ru: "Удалить", zh: "删除")
        }
    }

    public var systemImage: String {
        switch self {
        case .copy: "doc.on.doc"
        case .selectText: "character.cursor.ibeam"
        case .share: "square.and.arrow.up"
        case .quoteReply: "quote.bubble"
        case .retry: "arrow.clockwise"
        case .edit: "pencil"
        case .cancelQueued: "xmark.circle"
        case .delete: "trash"
        }
    }
}

/// Pure resolver and Markdown blockquote helpers matching Android `GoatBotMessageActionsResolver`
/// (`GoatBotMessageActions.kt:79-151`, `S2-P1-1`).
public enum GoatBotMessageActionsResolver {
    public static let maxQuoteChars = 400

    public static func actionsForBotMessage(
        text: String,
        isStreaming: Bool,
        canQuote: Bool
    ) -> [GoatBotBubbleAction] {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return [] }
        var actions: [GoatBotBubbleAction] = [.copy, .selectText, .share]
        if !isStreaming, canQuote {
            actions.append(.quoteReply)
        }
        return actions
    }

    public static func actionsForUserMessage(
        row: GoatBotChatRow,
        canRetry: Bool,
        canEdit: Bool,
        canQuote: Bool,
        canCancelQueued: Bool,
        canDelete: Bool
    ) -> [GoatBotBubbleAction] {
        let hasText = !row.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let isRetryableFailure: Bool = switch row.delivery {
        case .failed(rejection: nil, _), .waitingForConnection: true
        default: false
        }
        let isFailed: Bool = switch row.delivery {
        case .failed, .waitingForConnection: true
        default: false
        }
        let isQueued = row.delivery == .queued

        var actions: [GoatBotBubbleAction] = []
        if isRetryableFailure, canRetry {
            actions.append(.retry)
        }
        if (isFailed || isQueued), canEdit {
            actions.append(.edit)
        }
        if hasText {
            actions += [.copy, .selectText, .share]
            if canQuote {
                actions.append(.quoteReply)
            }
        }
        if isQueued, canCancelQueued {
            actions.append(.cancelQueued)
        } else if isFailed, canDelete {
            actions.append(.delete)
        }
        return actions
    }

    /// Formats a message excerpt as a clean Markdown blockquote prefix for the composer.
    public static func formatQuotedReply(_ text: String) -> String {
        let normalized = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !normalized.isEmpty else { return "" }
        let excerpt: String
        if normalized.count > maxQuoteChars {
            let prefix = String(normalized.prefix(maxQuoteChars))
                .replacingOccurrences(of: "\\s+$", with: "", options: .regularExpression)
            excerpt = prefix + "…"
        } else {
            excerpt = normalized
        }
        let quoted = excerpt
            .split(omittingEmptySubsequences: false, whereSeparator: \.isNewline)
            .map { line -> String in
                line.trimmingCharacters(in: .whitespaces).isEmpty ? ">" : "> \(line)"
            }
            .joined(separator: "\n")
        return quoted + "\n\n"
    }

    /// Prepends a formatted quote into the composer without clobbering existing typed text.
    public static func mergeQuotedReplyIntoDraft(existingDraft: String, messageText: String) -> String {
        let quote = formatQuotedReply(messageText)
        guard !quote.isEmpty else { return existingDraft }
        if existingDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return quote
        }
        if existingDraft.hasPrefix(quote) {
            return existingDraft
        }
        return quote + existingDraft
    }
}

extension GoatBotFullViewModel {
    /// Inserts a Markdown blockquote excerpt of `text` at the top of the composer and requests focus.
    public func quoteReply(text: String) {
        guard chatCanSend else { return }
        let merged = GoatBotMessageActionsResolver.mergeQuotedReplyIntoDraft(
            existingDraft: composerText,
            messageText: text
        )
        guard merged != composerText else { return }
        composerText = merged
        requestComposerFocusForCustomAnswer()
    }

    /// Whether a user row can be edited via bubble actions (failed/waiting local rows or queued rows with text).
    public func canEditMessageAction(rowID: String) -> Bool {
        guard let row = rows.first(where: { $0.id == rowID }),
              !row.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        if row.delivery == .queued {
            return row.id.hasPrefix("local-") ? (sentAttachmentsByKey[rowID] ?? []).isEmpty : chatCanSend
        }
        return canEdit(rowID: rowID)
    }

    /// Cancels a queued user message (locally for `local-*` rows; via canonical `cancel_queued` RPC on the host).
    /// Guards against concurrent double-taps on the same `rowID` (`P1-5`).
    public func cancelQueued(rowID: String) async {
        guard let row = rows.first(where: { $0.id == rowID }), row.delivery == .queued else { return }
        if rowID.hasPrefix("local-") {
            discardTriggerAware(rowID: rowID)
            return
        }
        guard chatCanSend, let bot, let chatID else { return }
        guard modelSwitchState.queuedActionsInFlight.insert(rowID).inserted else { return }
        defer { modelSwitchState.queuedActionsInFlight.remove(rowID) }
        let captured = generation
        let serviceBotID = canonicalServiceBotID(for: bot)
        do {
            try await service.cancelQueued(botID: serviceBotID, chatID: chatID, inputID: rowID)
            guard captured == generation else { return }
            replaceRows(rows.filter { $0.id != rowID })
        } catch {
            guard captured == generation, !(error is CancellationError) else { return }
            banner = Self.message(for: error)
        }
    }

    /// Edits a failed/waiting or queued user message back into the composer without clobbering an
    /// unsent draft (`P1-5`). For server-queued inputs, cancels on the host first (single-flight per `rowID`).
    public func editMessageAction(rowID: String) async {
        guard let row = rows.first(where: { $0.id == rowID }), canEditMessageAction(rowID: rowID) else { return }
        if hasDraft {
            let locale = GoatL10n.activeLocale
            alert = GoatBotAlertMessage(
                title: BotL10n.text(locale,
                                    en: "Unsent draft in composer",
                                    de: "Ungesendeter Entwurf im Eingabefeld",
                                    es: "Hay un borrador sin enviar",
                                    fr: "Brouillon non envoyé dans la zone de saisie",
                                    ja: "入力欄に未送信の下書きがあります",
                                    ko: "작성 중인 초안이 있습니다",
                                    ptBR: "Há um rascunho não enviado",
                                    ru: "В поле ввода есть неотправленный черновик",
                                    zh: "输入框中有未发送的草稿"),
                message: BotL10n.text(locale,
                                      en: "Send or clear your current draft before editing another message.",
                                      de: "Sende oder lösche den aktuellen Entwurf, bevor du eine andere Nachricht bearbeitest.",
                                      es: "Envía o borra el borrador actual antes de editar otro mensaje.",
                                      fr: "Envoyez ou effacez le brouillon actuel avant de modifier un autre message.",
                                      ja: "別のメッセージを編集する前に、現在の下書きを送信するか消去してください。",
                                      ko: "다른 메시지를 수정하기 전에 현재 초안을 보내거나 비워주세요.",
                                      ptBR: "Envie ou limpe o rascunho atual antes de editar outra mensagem.",
                                      ru: "Отправьте или очистите текущий черновик, прежде чем редактировать другое сообщение.",
                                      zh: "编辑其他消息前，请先发送或清空当前草稿。")
            )
            return
        }
        if row.delivery == .queued && !rowID.hasPrefix("local-") {
            guard chatCanSend, let bot, let chatID else { return }
            guard modelSwitchState.queuedActionsInFlight.insert(rowID).inserted else { return }
            defer { modelSwitchState.queuedActionsInFlight.remove(rowID) }
            let captured = generation
            let originalText = row.draftText
            let serviceBotID = canonicalServiceBotID(for: bot)
            do {
                try await service.cancelQueued(botID: serviceBotID, chatID: chatID, inputID: rowID)
                guard captured == generation else { return }
                replaceRows(rows.filter { $0.id != rowID })
                composerText = originalText
                requestComposerFocusForCustomAnswer()
            } catch {
                guard captured == generation, !(error is CancellationError) else { return }
                banner = Self.message(for: error)
            }
            return
        }
        editTriggerAware(rowID: rowID)
        requestComposerFocusForCustomAnswer()
    }
}

/// The message the Select text sheet shows; nil while it is closed.
@Observable
@MainActor
final class GoatBotSelectTextState {
    var text: String?
    /// The message VoiceOver's Share action shares; the menu's Share is a ShareLink.
    var shareText: String?

    func perform(_ action: GoatBotMessageAction, text message: String) {
        switch action {
        case .copy: GoatBotPasteboard.copy(message)
        case .selectText: text = message
        case .share: shareText = message
        }
    }

    func performBubbleAction(_ action: GoatBotBubbleAction, text message: String) {
        switch action {
        case .copy: GoatBotPasteboard.copy(message)
        case .selectText: text = message
        case .share: shareText = message
        case .quoteReply, .retry, .edit, .cancelQueued, .delete: break
        }
    }

    func close() { text = nil }

    func closeShare() { shareText = nil }
}

extension View {
    /// A bubble's long-press menu and VoiceOver actions (Copy, Select text, Share), with the Select text sheet.
    func goatBotMessageActions(_ text: String) -> some View {
        goatBotMessageActions(text, actions: [.copy, .selectText, .share], onAction: nil)
    }

    /// Context-aware bubble long-press menu & VoiceOver actions supporting Quote reply, Retry, Edit,
    /// Cancel queued, and Delete in addition to Copy / Select text / Share (`S2-P1-1`).
    func goatBotMessageActions(
        _ text: String,
        actions: [GoatBotBubbleAction],
        onAction: ((GoatBotBubbleAction) -> Void)?
    ) -> some View {
        modifier(GoatBotMessageActionsModifier(text: text, actions: actions, onAction: onAction))
    }
}

private struct GoatBotMessageActionsModifier: ViewModifier {
    @Environment(\.locale) private var locale
    let text: String
    let actions: [GoatBotBubbleAction]
    let onAction: ((GoatBotBubbleAction) -> Void)?
    @State private var selection = GoatBotSelectTextState()

    private func run(_ action: GoatBotBubbleAction) {
        switch action {
        case .copy, .selectText, .share:
            selection.performBubbleAction(action, text: text)
        case .quoteReply, .retry, .edit, .cancelQueued, .delete:
            onAction?(action)
        }
    }

    func body(content: Content) -> some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        content
            .contextMenu {
                ForEach(actions, id: \.rawValue) { action in
                    if action == .share {
                        ShareLink(action.title(locale: effectiveLocale), item: text)
                    } else if action.isDestructive {
                        Button(action.title(locale: effectiveLocale), systemImage: action.systemImage, role: .destructive) {
                            run(action)
                        }
                    } else {
                        Button(action.title(locale: effectiveLocale), systemImage: action.systemImage) {
                            run(action)
                        }
                    }
                }
            }
            .accessibilityActions {
                ForEach(actions, id: \.rawValue) { action in
                    Button(action.title(locale: effectiveLocale)) {
                        run(action)
                    }
                }
            }
            .sheet(isPresented: Binding(get: { selection.text != nil }, set: { if !$0 { selection.close() } })) {
                GoatBotSelectTextSheet(text: selection.text ?? "") { selection.close() }
            }
            #if canImport(UIKit)
            .sheet(isPresented: Binding(get: { selection.shareText != nil }, set: { if !$0 { selection.closeShare() } })) {
                GoatBotShareSheet(text: selection.shareText ?? "")
            }
            #endif
    }
}

#if canImport(UIKit)
/// The system share sheet for VoiceOver's Share action (the menu uses ShareLink).
private struct GoatBotShareSheet: UIViewControllerRepresentable {
    let text: String

    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: [text], applicationActivities: nil)
    }

    func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}
#endif

/// RN GoatBotSelectTextSheet (GoatBotMessageActions.tsx:150-200): the whole message in a page sheet of its own, a
/// "Select text" header with Done, and read-only text in which any range can be selected.
struct GoatBotSelectTextSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let text: String
    let onDone: () -> Void

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(spacing: 0) {
            HStack {
                Text(GoatBotMessageAction.selectText.localizedTitle(locale: effectiveLocale))
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .accessibilityAddTraits(.isHeader)
                Spacer()
                Button(BotL10n.text(effectiveLocale, en: "Done", de: "Fertig", es: "Listo", fr: "Terminé",
                                    ja: "完了", ko: "완료", ptBR: "Concluído", ru: "Готово", zh: "完成"),
                       action: onDone)
                    .font(.subheadline)
                    .foregroundStyle(palette.foreground.color)
                    .buttonStyle(.plain)
                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
            }
            .padding(.horizontal, 16)
            .padding(.top, 8)
            GoatBotSelectableText(text: text, ink: palette.foreground.color)
                .accessibilityLabel(BotL10n.text(effectiveLocale, en: "Message text", de: "Nachrichtentext",
                                                 es: "Texto del mensaje", fr: "Texte du message", ja: "メッセージ本文",
                                                 ko: "메시지 텍스트", ptBR: "Texto da mensagem", ru: "Текст сообщения",
                                                 zh: "消息文本"))
        }
        .background(palette.screen.color.ignoresSafeArea())
        .presentationDetents([.large])
    }
}

#if canImport(UIKit)
/// iOS selects a range only in a read-only text view (RN uses a non-editable multiline TextInput for the same reason).
private struct GoatBotSelectableText: UIViewRepresentable {
    let text: String
    let ink: Color

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView()
        view.isEditable = false
        view.isSelectable = true
        view.isScrollEnabled = true
        view.backgroundColor = .clear
        view.adjustsFontForContentSizeCategory = true
        view.font = UIFont.preferredFont(forTextStyle: .body)
        view.textContainerInset = UIEdgeInsets(top: 8, left: 12, bottom: 24, right: 12)
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        view.text = text
        view.textColor = UIColor(ink)
    }
}
#else
private struct GoatBotSelectableText: View {
    let text: String
    let ink: Color

    var body: some View {
        ScrollView {
            Text(text)
                .font(.body)
                .foregroundStyle(ink)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16)
                .padding(.bottom, 24)
        }
    }
}
#endif
