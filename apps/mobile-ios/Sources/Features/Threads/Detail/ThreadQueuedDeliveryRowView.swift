import SwiftUI

extension ThreadQueuedInputSummary {
    /// One queued input from the host (`QueuedInput` in the fold, or an `input.accepted` line).
    static func parse(_ wire: [String: Any]) -> ThreadQueuedInputSummary? {
        guard let id = ThreadTurnControlState.text(wire["inputId"]) else { return nil }
        var entry = wire
        if entry["from"] == nil { entry["from"] = wire["source"] }
        let sender = LiveGoatCoreClientProjections.resolveInputAttribution(entry: entry, inherited: nil)
        return ThreadQueuedInputSummary(
            inputID: id, text: (wire["text"] as? String) ?? "", mode: (wire["mode"] as? String) ?? "followup",
            isFromPerson: sender.role == .user, hasModelOverride: wire["modelOverride"] is [String: Any],
            attachments: LiveGoatCoreClientProjections.decodeMessageAttachments(wire["attachments"]), quote: GoatQuotedMessage(wire: wire["quotedMessage"])
        )
    }

    func replacing(text: String? = nil, mode: String? = nil) -> ThreadQueuedInputSummary {
        ThreadQueuedInputSummary(
            inputID: inputID, text: text ?? self.text, mode: mode ?? self.mode, isFromPerson: isFromPerson,
            hasModelOverride: hasModelOverride, attachments: attachments, quote: quote
        )
    }
}

/// A queued report or wake, drawn with the card the feed uses for it. It is not the person's message, so it has no edit controls.
struct ThreadQueuedDeliveryRowView: View {
    let input: ThreadQueuedInputSummary

    var body: some View {
        ThreadMessageCardView(
            message: ThreadMessageItem(
                id: "queued-delivery-\(input.inputID)", role: .system, authorLabel: "System", body: input.text, timestampLabel: "",
                isStreaming: false, inputAttribution: .agent
            ),
            streamingTail: nil, askDraftText: .constant(""), showsAssistantMeta: false,
            onResolveApproval: { _, _ in }, onAnswerAsk: { _, _ in }
        )
        .padding(.horizontal, 10)
        .padding(.vertical, 4)
    }
}
