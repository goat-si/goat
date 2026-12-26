import SwiftUI

/// 7-day "Recently deleted" recovery shelf (`U-P0-12`, mirroring Web `ArchivedThreadsPage.tsx` +
/// `V1SoftDeletedThreadsShelf`), backed by phone-allowed `list_delete_receipts`,
/// `restore_deleted_thread`, and `purge_delete_receipt`.
struct SettingsDeletedThreadsSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsArchivedThreadsViewModel
    @State private var pendingPurge: SettingsDeletedThreadReceipt?

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Section {
            if let error = model.deletedErrorMessage {
                VStack(alignment: .leading, spacing: 8) {
                    Text(GoatL10n.sourceText("Could not load recently deleted threads", locale: effectiveLocale))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.danger.color)
                    Text(error)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    HStack(spacing: 12) {
                        Button(GoatL10n.string(.actionRetry, locale: effectiveLocale)) {
                            Task { await model.refreshDeletedReceipts() }
                        }
                        Button(GoatL10n.sourceText("Dismiss", locale: effectiveLocale)) {
                            model.dismissDeletedError()
                        }
                    }
                    .font(.caption.weight(.medium))
                }
                .buttonStyle(.settingsRowAction)
                .listRowBackground(palette.groupedCard.color)
            }

            if model.isLoadingDeleted && model.deletedRows.isEmpty {
                HStack(spacing: 8) {
                    ProgressView()
                        .controlSize(.small)
                    Text(GoatL10n.sourceText("Loading recently deleted…", locale: effectiveLocale))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .listRowBackground(palette.groupedCard.color)
            } else if model.deletedRows.isEmpty && model.deletedErrorMessage == nil {
                VStack(alignment: .leading, spacing: 4) {
                    Text(GoatL10n.sourceText("No recently deleted threads", locale: effectiveLocale))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                    Text(GoatL10n.sourceText("Deleted threads stay here for 7 days so you can restore them or delete them permanently.", locale: effectiveLocale))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(.vertical, 2)
                .listRowBackground(palette.groupedCard.color)
            } else {
                ForEach(model.deletedRows) { receipt in
                    deletedReceiptRow(receipt, locale: effectiveLocale)
                        .listRowBackground(palette.groupedCard.color)
                }
            }
        } header: {
            Text(GoatL10n.sourceText("Recently deleted (7-day recovery)", locale: effectiveLocale))
                .textCase(nil)
        } footer: {
            Text(GoatL10n.sourceText("Items are permanently removed by the host after 7 days.", locale: effectiveLocale))
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .confirmationDialog(
            GoatL10n.sourceText("Delete permanently?", locale: effectiveLocale),
            isPresented: Binding(get: { pendingPurge != nil }, set: { if !$0 { pendingPurge = nil } }),
            titleVisibility: .visible
        ) {
            Button(GoatL10n.sourceText("Delete permanently", locale: effectiveLocale), role: .destructive) {
                guard let target = pendingPurge else { return }
                pendingPurge = nil
                Task { await model.purgeDeletedReceipt(target) }
            }
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {
                pendingPurge = nil
            }
        } message: {
            if let target = pendingPurge {
                Text(GoatL10n.sourceText("“\(target.displayTitle(locale: effectiveLocale))” will be permanently erased and can no longer be restored.", locale: effectiveLocale))
            }
        }
    }

    @ViewBuilder
    private func deletedReceiptRow(
        _ receipt: SettingsDeletedThreadReceipt,
        locale: Locale
    ) -> some View {
        let isBusy = model.pendingDeletedReceiptID == receipt.id
        let isRestoring = isBusy && model.pendingDeletedAction == .restore
        let isPurging = isBusy && model.pendingDeletedAction == .purge
        VStack(alignment: .leading, spacing: 6) {
            Text(receipt.displayTitle(locale: locale))
                .font(.body.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .lineLimit(2)
            let subtitle = receipt.subtitle(locale: locale)
            if !subtitle.isEmpty {
                Text(subtitle)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            Text(receipt.expiryLabel(locale: locale))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            HStack(spacing: 12) {
                Button {
                    Task { await model.restoreDeletedReceipt(receipt) }
                } label: {
                    Text(isRestoring ? (GoatL10n.sourceText("Restoring…", locale: locale)) : (GoatL10n.sourceText("Restore", locale: locale)))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 5)
                        .background(palette.screen.color)
                        .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                .disabled(model.pendingDeletedReceiptID != nil)
                .accessibilityLabel(GoatL10n.sourceText("Restore \(receipt.displayTitle(locale: locale))", locale: locale))

                Button {
                    pendingPurge = receipt
                } label: {
                    Text(isPurging ? (GoatL10n.sourceText("Deleting…", locale: locale)) : (GoatL10n.sourceText("Delete permanently", locale: locale)))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.danger.color)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 5)
                        .background(palette.screen.color)
                        .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                .disabled(model.pendingDeletedReceiptID != nil)
                .accessibilityLabel(GoatL10n.sourceText("Delete \(receipt.displayTitle(locale: locale)) permanently", locale: locale))
            }
            .padding(.top, 2)
        }
        .padding(.vertical, 2)
        .buttonStyle(.settingsRowAction)
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            Button(GoatL10n.sourceText("Delete permanently", locale: locale), role: .destructive) {
                pendingPurge = receipt
            }
            .disabled(model.pendingDeletedReceiptID != nil)
            Button(GoatL10n.sourceText("Restore", locale: locale)) {
                Task { await model.restoreDeletedReceipt(receipt) }
            }
            .disabled(model.pendingDeletedReceiptID != nil)
        }
    }
}
