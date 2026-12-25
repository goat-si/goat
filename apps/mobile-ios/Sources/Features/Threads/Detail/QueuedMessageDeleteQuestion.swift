import SwiftUI

/// Deleting a waiting message throws its text away, so every place that offers it asks this first.
struct QueuedMessageDeleteQuestion: ViewModifier {
    @Environment(\.locale) private var environmentLocale
    @Binding var entry: OutboxMessageEntry?
    let onDelete: (OutboxMessageEntry) -> Void

    func body(content: Content) -> some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
        content.alert(
            Self.title(locale),
            isPresented: Binding(get: { entry != nil }, set: { if !$0 { entry = nil } }),
            presenting: entry
        ) { entry in
            Button(GoatL10n.sourceText("Delete", locale: locale), role: .destructive) { onDelete(entry) }
            Button(GoatL10n.sourceText("Cancel", locale: locale), role: .cancel) {}
        } message: { entry in
            Text(Self.message(for: entry, locale))
        }
    }

    static func title(_ locale: Locale) -> String { GoatL10n.sourceText("Delete this message?", locale: locale) }

    static func message(for entry: OutboxMessageEntry, _ locale: Locale) -> String {
        entry.waitReason == .deliveryUncertain
            ? GoatL10n.sourceText("It is not confirmed whether this message arrived. Deleting it removes the copy that is waiting here.", locale: locale)
            : GoatL10n.sourceText("This message has not been sent. You cannot get it back after deleting it.", locale: locale)
    }
}

@MainActor
extension ThreadDetailViewModel {
    /// Asks before a waiting message is deleted. The answer calls `cancelOutboxEntry`.
    func askToDeleteQueuedMessage(id: String) {
        guard !inFlightOutboxIDs.contains(id) else { return }
        queuedMessageToDelete = outboxEntries.first { $0.id == id }
    }
}
