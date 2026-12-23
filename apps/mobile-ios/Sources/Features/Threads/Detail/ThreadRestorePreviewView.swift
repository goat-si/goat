import SwiftUI

/// The files a restore changes and what it changes in them. Files with edits made outside GOAT come first, because the restore
/// loses those edits (`CheckpointRestorePreview.tsx`).
struct ThreadRestorePreviewView: View {
    let plan: ThreadBranchRestorePlan
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    @State private var showsDiff = false

    /// The diff opens in a fixed box. A longer one is cut, as very long text stops a text view.
    static let maxDiffLines = 600

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
        VStack(alignment: .leading, spacing: 8) {
            LazyVStack(alignment: .leading, spacing: 6) {
                ForEach(plan.files) { file in row(file, locale) }
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel(ThreadDetailCopy.restoreFiles(locale))
            if !plan.unifiedDiff.isEmpty {
                Button(showsDiff ? ThreadDetailCopy.hideChanges(locale) : ThreadDetailCopy.showChanges(locale)) { showsDiff.toggle() }
                    .font(GoatTokens.Typography.caption.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .buttonStyle(.plain)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                if showsDiff { diff(locale) }
            }
        }
    }

    private func row(_ file: ThreadBranchRestorePlan.File, _ locale: Locale) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(change(file.change, locale)).foregroundStyle(palette.foregroundMuted.color)
                Text(verbatim: file.path)
                    .monospaced()
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(2)
                    .truncationMode(.middle)
            }
            if file.losesOutsideEdit {
                Text(ThreadDetailCopy.restoreOutside(locale)).foregroundStyle(palette.danger.color)
            }
        }
        .font(GoatTokens.Typography.caption)
        .accessibilityElement(children: .combine)
    }

    private func diff(_ locale: Locale) -> some View {
        let lines = plan.unifiedDiff.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline)
        return VStack(alignment: .leading, spacing: 6) {
            ScrollView([.vertical, .horizontal]) {
                Text(verbatim: lines.prefix(Self.maxDiffLines).joined(separator: "\n"))
                    .font(GoatTokens.Typography.caption.monospaced())
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
                    .padding(8)
            }
            .frame(maxHeight: 220)
            .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            if plan.isDiffCut || lines.count > Self.maxDiffLines {
                Text(ThreadDetailCopy.changesCut(locale)).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
            }
        }
    }

    private func change(_ change: ThreadBranchRestorePlan.File.Change, _ locale: Locale) -> String {
        switch change {
        case .added: ThreadDetailCopy.restoreAdded(locale)
        case .edited: ThreadDetailCopy.restoreEdited(locale)
        case .deleted: ThreadDetailCopy.restoreDeleted(locale)
        }
    }
}
