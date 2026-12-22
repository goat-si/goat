import CryptoKit
import Foundation
import Observation
import SwiftUI

/// The typed-answer rules the host checks again (`chat_approval.rs`, Web `requests/chatApproval.ts`).
enum GoatBotTypedApproval {
    static let acceptWords: Set<String> = ["yes", "y", "yep", "approve", "approved", "승인", "허용", "응", "ㅇㅇ"]
    static let declineWords: Set<String> = ["no", "n", "deny", "reject", "거절", "취소"]
    static let windowMs: Int64 = 10 * 60 * 1000

    static func normalize(_ text: String) -> String {
        var word = text.precomposedStringWithCanonicalMapping.trimmingCharacters(in: .whitespacesAndNewlines)
        while word.hasSuffix(".") || word.hasSuffix("!") { word.removeLast() }
        return word.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    }

    /// The whole message is one approval or denial word.
    static func isAnswer(_ text: String) -> Bool {
        let word = normalize(text)
        return acceptWords.contains(word) || declineWords.contains(word)
    }

    /// Nil when the request cannot be answered from chat: not a plain approval, an app grant, or an unknown opening time.
    static func binding(for request: GoatBotOpenRequest) -> ChatApprovalTargetBindingRecord? {
        guard request.kind == "approval", !request.namesComputerUseApp,
              let openedMs = RFC3339FastParser.parseEpochMs(request.openedAt), openedMs >= 0 else { return nil }
        let expiresMs: Int64
        if let expiresAt = request.expiresAt {
            guard let parsed = RFC3339FastParser.parseEpochMs(expiresAt) else { return nil }
            expiresMs = parsed
        } else {
            expiresMs = openedMs + windowMs
        }
        return ChatApprovalTargetBindingRecord(
            requestID: request.requestID,
            approvalContentHash: contentHash(request),
            cardRevision: UInt64(openedMs),
            expiresAtMs: expiresMs
        )
    }

    /// `sha256:` + hex SHA-256 of the compact JSON array `[requestId, kind, summary, context, itemId, expiresAt]`.
    static func contentHash(_ request: GoatBotOpenRequest) -> String {
        let fields = [
            request.requestID, request.kind, request.summary, request.context ?? "", request.itemID ?? "", request.expiresAt ?? "",
        ]
        let canonical = "[" + fields.map(jsonString).joined(separator: ",") + "]"
        return "sha256:" + SHA256.hash(data: Data(canonical.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    /// Escapes as `JSON.stringify` and `serde_json` do; Foundation's encoders differ on slashes and control characters.
    static func jsonString(_ text: String) -> String {
        var out = "\""
        for scalar in text.unicodeScalars {
            switch scalar {
            case "\"": out += "\\\""
            case "\\": out += "\\\\"
            case "\n": out += "\\n"
            case "\r": out += "\\r"
            case "\t": out += "\\t"
            case "\u{08}": out += "\\b"
            case "\u{0C}": out += "\\f"
            case _ where scalar.value < 0x20: out += String(format: "\\u%04x", scalar.value)
            default: out.unicodeScalars.append(scalar)
            }
        }
        return out + "\""
    }
}

enum GoatBotChatApprovalCopy {
    static func hint(locale: Locale) -> String {
        GoatL10n.isKoreanLocale(locale) ? "“승인” 또는 “거절”이라고 답해도 됩니다." : "You can also reply “yes” or “no”."
    }

    static func cardChanged(locale: Locale) -> String {
        GoatL10n.isKoreanLocale(locale)
            ? "승인 카드가 바뀌었습니다. 카드를 눌러 확인하세요."
            : "Approval card changed; tap the card to review."
    }
}

/// Answers the one approval card on screen when the whole message is "yes" or "no" (Web `answerFromChat`).
@Observable
@MainActor
final class GoatBotChatApprovalController {
    enum Answer: Equatable { case sent, refused, fallback }

    struct Target: Equatable {
        let binding: ChatApprovalTargetBindingRecord
        let environmentID: String?
    }

    private enum Lookup { case ready(Target), notAnswerable, unconfirmed }

    /// The card a typed answer binds to, read while it is on screen.
    private(set) var target: Target?
    private(set) var isSending = false
    /// The answer on its way and the chat it belongs to.
    private var sending: (text: String, generation: Int)?
    private(set) var error: String?

    /// The only open request of the chat, when it is a card the person can answer now.
    static func soleCard(_ viewModel: GoatBotFullViewModel) -> GoatBotApproval? {
        guard viewModel.approvals.count == 1, viewModel.questions.isEmpty, viewModel.chatCanSend,
              let card = viewModel.approvals.first, viewModel.canRespond(to: card) else { return nil }
        return card
    }

    /// Reads the shown card's request; the hint appears once it can be answered.
    func prepare(_ viewModel: GoatBotFullViewModel) async {
        target = nil
        error = nil
        guard let card = Self.soleCard(viewModel) else { return }
        let opened = viewModel.generation
        let lookup = await look(up: card, viewModel)
        guard !Task.isCancelled, viewModel.generation == opened, Self.soleCard(viewModel) == card else { return }
        if case .ready(let found) = lookup { target = found }
    }

    /// The composer's send: an answer to the card when it is one, else the message it always was.
    @discardableResult
    func submit(_ viewModel: GoatBotFullViewModel, locale: Locale = GoatL10n.activeLocale) -> Task<Void, Never>? {
        let text = viewModel.composerText, opened = viewModel.generation
        if let sending {
            // Send tapped again adds nothing, and an answer to another card waits in the box for this one to finish.
            let repeated = sending.text == text && sending.generation == opened
            if !repeated, !isAnswer(viewModel) { viewModel.sendWithComposerTriggers() }
            return nil
        }
        guard isAnswer(viewModel) else {
            viewModel.sendWithComposerTriggers()
            return nil
        }
        sending = (text, opened)
        return Task {
            let answer = await self.answer(viewModel, locale: locale)
            sending = nil
            guard viewModel.generation == opened, viewModel.composerText == text else { return }
            switch answer {
            case .sent: viewModel.composerText = ""
            case .fallback: viewModel.sendWithComposerTriggers()
            case .refused: break
            }
        }
    }

    private func isAnswer(_ viewModel: GoatBotFullViewModel) -> Bool {
        viewModel.botWorkClient != nil && viewModel.attachments.isEmpty && viewModel.addressedBotTarget == nil
            && Self.soleCard(viewModel) != nil && GoatBotTypedApproval.isAnswer(viewModel.composerText)
    }

    func answer(_ viewModel: GoatBotFullViewModel, locale: Locale = GoatL10n.activeLocale) async -> Answer {
        guard !isSending, isAnswer(viewModel), let card = Self.soleCard(viewModel),
              let client = viewModel.botWorkClient, let chatID = viewModel.chatID else { return .fallback }
        isSending = true
        error = nil
        defer { isSending = false }
        let text = viewModel.composerText, opened = viewModel.generation
        if target?.binding.requestID != card.requestID {
            switch await look(up: card, viewModel) {
            case .ready(let found): target = found
            case .notAnswerable: return .fallback
            case .unconfirmed:
                if viewModel.generation == opened { error = GoatBotChatApprovalCopy.cardChanged(locale: locale) }
                return .refused
            }
        }
        // What was typed must still be the answer to the card still shown.
        guard let target, viewModel.generation == opened, viewModel.composerText == text, Self.soleCard(viewModel) == card else {
            return .refused
        }
        viewModel.approvalsInFlight.insert(card.requestID)
        viewModel.approvalErrors[card.requestID] = nil
        do {
            try await client.sendChatApproval(
                environmentID: target.environmentID, threadID: chatID,
                text: text.precomposedStringWithCanonicalMapping, binding: target.binding
            )
            // The card stays locked until the host's log closes it, as a tapped answer does.
            return .sent
        } catch {
            self.target = nil // The next try binds the request as it is then.
            guard viewModel.generation == opened else { return .refused }
            viewModel.approvalsInFlight.remove(card.requestID)
            if let refusal = error as? LiveStructuredRPCError, refusal.reason == "invalid_params" { return .fallback }
            self.error = GoatCoreError.userFacingMessage(
                for: error, fallback: GoatBotChatApprovalCopy.cardChanged(locale: locale)
            )
            return .refused
        }
    }

    private func look(up card: GoatBotApproval, _ viewModel: GoatBotFullViewModel) async -> Lookup {
        guard let client = viewModel.botWorkClient, let bot = viewModel.bot, let chatID = viewModel.chatID else {
            return .notAnswerable
        }
        guard let signals = try? await client.loadBotChatSignals(
            botID: viewModel.canonicalServiceBotID(for: bot), chatID: chatID
        ) else { return .unconfirmed }
        guard signals.canAnswerFromChat else { return .notAnswerable }
        guard let request = signals.openRequests.first(where: { $0.requestID == card.requestID }) else { return .unconfirmed }
        // A sign-in or handoff card takes no typed answer, so the words stay a message.
        guard signals.openRequests.count == 1, let binding = GoatBotTypedApproval.binding(for: request) else {
            return .notAnswerable
        }
        guard Self.shows(card, request) else { return .unconfirmed }
        return .ready(Target(binding: binding, environmentID: signals.environmentID))
    }

    /// The binding covers what the person read: the request must draw the card on screen.
    private static func shows(_ card: GoatBotApproval, _ request: GoatBotOpenRequest) -> Bool {
        guard let drawn = request.card else { return false }
        return drawn.threadTitle == card.threadTitle && drawn.requestKind == card.requestKind
            && drawn.detail == card.detail && drawn.reason == card.reason
    }
}

/// The line above the message box: how to answer by typing, or why a typed answer was not taken.
struct GoatBotChatApprovalRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let approval: GoatBotChatApprovalController
    let viewModel: GoatBotFullViewModel

    var body: some View {
        if let error = approval.error {
            line(error, color: palette.danger.color)
        } else if let target = approval.target, GoatBotChatApprovalController.soleCard(viewModel)?.requestID == target.binding.requestID {
            line(
                GoatBotChatApprovalCopy.hint(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                color: palette.foregroundMuted.color
            )
        }
    }

    private func line(_ text: String, color: Color) -> some View {
        Text(text)
            .font(.caption)
            .foregroundStyle(color)
            .frame(maxWidth: .infinity, alignment: .leading)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 12)
    }
}
