import SwiftUI

/// RN `ReviewFileNavigator` (`ReviewSheet.tsx:276-462`): Changed files list with `+N`/`-M` stats
/// and toggle-to-clear selection (U5-02). No reviewed circle (U5-06).
public struct ThreadReviewFileNavigatorView: View {
    @Environment(\.goatPalette) private var palette
    public let files: [ReviewRenderableFile]
    public let selectedFileID: String?
    public let showsHeader: Bool
    public let onSelectFile: (String?) -> Void

    public init(
        files: [ReviewRenderableFile],
        selectedFileID: String?,
        showsHeader: Bool = true,
        onSelectFile: @escaping (String?) -> Void
    ) {
        self.files = files
        self.selectedFileID = selectedFileID
        self.showsHeader = showsHeader
        self.onSelectFile = onSelectFile
    }

    private var subtitleText: String {
        files.count == 1 ? GoatL10n.sourceText("1 file") : GoatL10n.sourceText("\(files.count) files")
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if showsHeader {
                VStack(alignment: .leading, spacing: 2) {
                    Text(GoatL10n.sourceText("Changed files"))
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text(subtitleText)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16)
                .padding(.vertical, 12)

                Rectangle()
                    .fill(palette.hairlineColor)
                    .frame(height: GoatTokens.Layout.hairlineWidth)
            }

            ScrollView {
                LazyVStack(alignment: .leading, spacing: 4) {
                    ForEach(files) { file in
                        let isSelected = selectedFileID == file.id
                        Button {
                            onSelectFile(isSelected ? nil : file.id)
                        } label: {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(file.path)
                                    .font(.system(size: 13, weight: isSelected ? .semibold : .medium))
                                    .foregroundStyle(
                                        isSelected
                                            ? palette.foreground.color
                                            : palette.foregroundMuted.color
                                    )
                                    .lineLimit(2)
                                    .truncationMode(.middle)
                                    .frame(maxWidth: .infinity, alignment: .leading)

                                HStack(spacing: 8) {
                                    Text("+\(ThreadGitActionsLogic.formatDiffCount(file.additions))")
                                        .font(.system(size: 12, weight: .semibold, design: .monospaced))
                                        .foregroundStyle(palette.diffAddForeground.color)
                                        .goatTabularDigits()
                                    Text("-\(ThreadGitActionsLogic.formatDiffCount(file.deletions))")
                                        .font(.system(size: 12, weight: .semibold, design: .monospaced))
                                        .foregroundStyle(palette.diffRemoveForeground.color)
                                        .goatTabularDigits()
                                }
                            }
                            .padding(.horizontal, 12)
                            .padding(.vertical, 10)
                            .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
                            .background(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .fill(isSelected ? palette.rowSelected.color : Color.clear)
                            )
                            .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        }
                        .buttonStyle(GoatPlainChromeButtonStyle())
                        .accessibilityAddTraits(isSelected ? .isSelected : [])
                        .accessibilityLabel(
                            "\(file.path), +\(file.additions) -\(file.deletions)"
                        )
                    }
                }
                .padding(8)
            }
        }
        .background(palette.sheet.color)
    }
}
