import SwiftUI

/// Queued-messages sheet for `.threadQueue` (`ThreadQueue` route).
struct ThreadQueueSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    @Environment(\.dismiss) private var dismiss
    @State private var model: ThreadQueueSheetModel

    init(model: @autoclosure @escaping () -> ThreadQueueSheetModel) {
        _model = State(initialValue: model())
    }

    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }

    var body: some View {
        content
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle(GoatL10n.sourceText("Queued messages", locale: locale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(GoatL10n.sourceText("Done", locale: locale)) { dismiss() }
                }
            }
            .modifier(QueuedMessageDeleteQuestion(entry: $model.entryToDelete) { entry in
                Task { await model.delete(entry) }
            })
            .task { await model.load() }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatPendingOutboxDidChange).receive(on: DispatchQueue.main)
            ) { _ in
                Task { await model.load() }
            }
    }

    @ViewBuilder private var content: some View {
        if let entries = model.entries {
            if entries.isEmpty { empty } else { list(entries) }
        } else if let error = model.loadError {
            GoatErrorStateView(title: GoatL10n.sourceText("Queue unavailable", locale: locale), message: error) {
                Task { await model.load() }
            }
        } else {
            GoatLoadingSkeletonView(label: GoatL10n.sourceText("Loading queue", locale: locale), rowCount: 3)
        }
    }

    private func list(_ entries: [OutboxMessageEntry]) -> some View {
        List(entries) { entry in
            ThreadQueueSheetRow(
                entry: entry,
                machineName: model.machineName,
                note: model.notes[entry.id],
                isBusy: model.busyIDs.contains(entry.id),
                onRetry: { Task { await model.retry(entry) } },
                onDelete: { model.entryToDelete = entry }
            )
            .listRowBackground(palette.card.color)
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        #endif
        .scrollContentBackground(.hidden)
    }

    private var empty: some View {
        VStack(spacing: 10) {
            Image(systemName: "tray")
                .font(.title2)
                .foregroundStyle(palette.foregroundMuted.color)
                .accessibilityHidden(true)
            Text(GoatL10n.sourceText("No queued messages", locale: locale))
                .font(.headline)
                .foregroundStyle(palette.foreground.color)
            Text(GoatL10n.sourceText("Messages that wait to be sent appear here.", locale: locale))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
        }
        .padding(24)
    }
}

/// One waiting message. Only its two buttons take a tap.
struct ThreadQueueSheetRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    let entry: OutboxMessageEntry
    let machineName: String?
    let note: String?
    let isBusy: Bool
    let onRetry: () -> Void
    let onDelete: () -> Void

    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }
    private var isSending: Bool { isBusy || entry.status == .sending }

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(entry.text.isEmpty ? GoatL10n.sourceText("Queued attachment", locale: locale) : ThreadUserMessageText.plain(entry.text))
                .font(.body)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(4)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 16) {
                    status.lineLimit(1)
                    Spacer(minLength: 8)
                    actions
                }
                VStack(alignment: .leading, spacing: 0) {
                    status
                    HStack(spacing: 20) { actions }
                }
            }
        }
        .padding(.top, 6)
        // A List row runs every button without a style of its own, whatever part of the row is touched.
        .buttonStyle(.settingsRowAction)
    }

    private var status: some View {
        Text(Self.statusText(entry: entry, note: note, isBusy: isBusy, machineName: machineName, locale: locale))
            .font(.caption)
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder private var actions: some View {
        Button(GoatL10n.sourceText("Retry", locale: locale), action: onRetry)
            .font(.subheadline.weight(.medium))
            .foregroundStyle(palette.foreground.color)
            .disabled(isSending)
        Button(GoatL10n.sourceText("Delete", locale: locale), role: .destructive, action: onDelete)
            .font(.subheadline.weight(.medium))
            .foregroundStyle(palette.danger.color)
            .disabled(isSending)
    }

    static func statusText(entry: OutboxMessageEntry, note: String?, isBusy: Bool, machineName: String?, locale: Locale) -> String {
        if isBusy || entry.status == .sending { return ThreadDetailCopy.sending(locale) }
        if let note { return note }
        if case .failed(let reason) = entry.status {
            let reason = reason.trimmingCharacters(in: .whitespacesAndNewlines)
            return reason.isEmpty ? ThreadQueueHoldL10n.failedToSend(locale) : reason
        }
        return QueuedMessagePresentation.waitReasonText(for: entry.waitReason, machine: machineName, locale: locale)
            ?? ThreadDetailCopy.pending(locale)
    }
}
