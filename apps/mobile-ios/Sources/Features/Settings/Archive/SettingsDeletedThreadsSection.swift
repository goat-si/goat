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
        let isKo = GoatL10n.isKoreanLocale(effectiveLocale)
        Section {
            if let error = model.deletedErrorMessage {
                VStack(alignment: .leading, spacing: 8) {
                    Text(isKo ? "최근 삭제된 스레드를 불러올 수 없습니다" : "Could not load recently deleted threads")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.danger.color)
                    Text(error)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    HStack(spacing: 12) {
                        Button(GoatL10n.string(.actionRetry, locale: effectiveLocale)) {
                            Task { await model.refreshDeletedReceipts() }
                        }
                        Button(isKo ? "닫기" : "Dismiss") {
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
                    Text(isKo ? "최근 삭제된 항목 불러오는 중…" : "Loading recently deleted…")
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .listRowBackground(palette.groupedCard.color)
            } else if model.deletedRows.isEmpty && model.deletedErrorMessage == nil {
                VStack(alignment: .leading, spacing: 4) {
                    Text(isKo ? "최근 삭제된 스레드 없음" : "No recently deleted threads")
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                    Text(isKo
                        ? "삭제한 스레드는 7일간 이곳에 보관되며 언제든 복원하거나 영구 삭제할 수 있습니다."
                        : "Deleted threads stay here for 7 days so you can restore them or delete them permanently.")
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(.vertical, 2)
                .listRowBackground(palette.groupedCard.color)
            } else {
                ForEach(model.deletedRows) { receipt in
                    deletedReceiptRow(receipt, locale: effectiveLocale, isKo: isKo)
                        .listRowBackground(palette.groupedCard.color)
                }
            }
        } header: {
            Text(isKo ? "최근 삭제된 스레드 (7일 복구)" : "Recently deleted (7-day recovery)")
                .textCase(nil)
        } footer: {
            Text(isKo
                ? "7일이 지나면 호스트에서 자동으로 영구 삭제됩니다."
                : "Items are permanently removed by the host after 7 days.")
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .confirmationDialog(
            isKo ? "스레드를 영구 삭제할까요?" : "Delete permanently?",
            isPresented: Binding(get: { pendingPurge != nil }, set: { if !$0 { pendingPurge = nil } }),
            titleVisibility: .visible
        ) {
            Button(isKo ? "영구 삭제" : "Delete permanently", role: .destructive) {
                guard let target = pendingPurge else { return }
                pendingPurge = nil
                Task { await model.purgeDeletedReceipt(target) }
            }
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {
                pendingPurge = nil
            }
        } message: {
            if let target = pendingPurge {
                Text(isKo
                    ? "“\(target.displayTitle(locale: effectiveLocale))” 복구 영수증이 즉시 삭제되며 다시 복원할 수 없습니다."
                    : "“\(target.displayTitle(locale: effectiveLocale))” will be permanently erased and can no longer be restored.")
            }
        }
    }

    @ViewBuilder
    private func deletedReceiptRow(
        _ receipt: SettingsDeletedThreadReceipt,
        locale: Locale,
        isKo: Bool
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
                    Text(isRestoring ? (isKo ? "복원 중…" : "Restoring…") : (isKo ? "복원" : "Restore"))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 5)
                        .background(palette.screen.color)
                        .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                .disabled(model.pendingDeletedReceiptID != nil)
                .accessibilityLabel(isKo ? "\(receipt.displayTitle(locale: locale)) 복원" : "Restore \(receipt.displayTitle(locale: locale))")

                Button {
                    pendingPurge = receipt
                } label: {
                    Text(isPurging ? (isKo ? "삭제 중…" : "Deleting…") : (isKo ? "영구 삭제" : "Delete permanently"))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.danger.color)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 5)
                        .background(palette.screen.color)
                        .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                .disabled(model.pendingDeletedReceiptID != nil)
                .accessibilityLabel(isKo ? "\(receipt.displayTitle(locale: locale)) 영구 삭제" : "Delete \(receipt.displayTitle(locale: locale)) permanently")
            }
            .padding(.top, 2)
        }
        .padding(.vertical, 2)
        .buttonStyle(.settingsRowAction)
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            Button(isKo ? "영구 삭제" : "Delete permanently", role: .destructive) {
                pendingPurge = receipt
            }
            .disabled(model.pendingDeletedReceiptID != nil)
            Button(isKo ? "복원" : "Restore") {
                Task { await model.restoreDeletedReceipt(receipt) }
            }
            .disabled(model.pendingDeletedReceiptID != nil)
        }
    }
}
