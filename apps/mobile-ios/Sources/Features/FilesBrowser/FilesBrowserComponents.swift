import SwiftUI

struct FileBreadcrumbBarView: View {
    @Environment(\.goatPalette) private var palette
    let breadcrumbs: [FileBreadcrumbItem]
    let onSelect: (FileBreadcrumbItem) -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 4) {
                ForEach(Array(breadcrumbs.enumerated()), id: \.element.id) { index, crumb in
                    if index > 0 {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                    }
                    let isLast = index == breadcrumbs.count - 1
                    Button {
                        onSelect(crumb)
                    } label: {
                        Text(crumb.title)
                            .font(GoatTokens.Typography.pill)
                            .foregroundStyle(isLast ? palette.primary.color : palette.foregroundMuted.color)
                            .padding(.horizontal, 10)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(isLast ? palette.groupedCard.color : Color.clear)
                            .clipShape(Capsule())
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }
}

struct FileTreeRowView: View {
    @Environment(\.goatPalette) private var palette
    let entry: FileTreeEntryItem
    let baseDepth: Int
    let isSelected: Bool
    let onTap: () -> Void
    let onNavigateIntoDirectory: (() -> Void)?

    var body: some View {
        let indent = CGFloat(max(0, entry.depth - baseDepth)) * 14
        HStack(spacing: 8) {
            Button(action: onTap) {
                HStack(spacing: 10) {
                    if indent > 0 {
                        Spacer().frame(width: indent)
                    }
                    Image(systemName: rowSymbol)
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(entry.kind == .directory ? palette.focus.color : palette.icon.color)
                        .frame(width: 22)

                    VStack(alignment: .leading, spacing: 2) {
                        Text(entry.name)
                            .font(GoatTokens.Typography.rowTitle)
                            .foregroundStyle(entry.ignored ? palette.foregroundMuted.color : palette.foreground.color)
                            .lineLimit(1)
                        if let size = entry.sizeBytes {
                            Text(StorageCacheBreakdown.formatBytes(Int64(size)))
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .goatTabularDigits()
                        }
                    }

                    Spacer(minLength: 8)

                    if entry.kind == .directory {
                        Image(systemName: entry.expanded ? "chevron.down" : "chevron.right")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                    }
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if entry.kind == .directory, let onNavigateIntoDirectory {
                Button(action: onNavigateIntoDirectory) {
                    Image(systemName: "arrow.right.circle")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Open \(entry.name) folder")
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 4)
        .background(isSelected ? palette.groupedCard.color : palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(
                    isSelected ? palette.primary.color : palette.border.color,
                    lineWidth: GoatTokens.Layout.borderWidth
                )
        )
    }

    private var rowSymbol: String {
        switch entry.kind {
        case .directory: return entry.expanded ? "folder.fill" : "folder"
        case .symlink: return "link"
        case .file: return "doc.text"
        }
    }
}

struct FilePreviewPanelView: View {
    @Environment(\.goatPalette) private var palette
    let preview: FilePreviewResult
    let onClose: () -> Void
    let onLoadMore: (() -> Void)?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(preview.meta.path)
                        .font(GoatTokens.Typography.sectionTitle)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Text("\(preview.syntaxHint.uppercased()) · \(StorageCacheBreakdown.formatBytes(Int64(preview.meta.totalBytes))) · \(preview.meta.totalLines) lines")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                Spacer()
                Button(action: onClose) {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 18))
                        .foregroundStyle(palette.iconMuted.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Close file preview")
            }

            if preview.isBinaryBlocked {
                failClosedNotice(
                    symbol: "doc.zipper",
                    title: "Binary file preview blocked",
                    detail: "Binary content (\(StorageCacheBreakdown.formatBytes(Int64(preview.meta.totalBytes)))) is withheld fail-closed to keep the viewer safe and responsive."
                )
            } else if preview.isOversizedBlocked {
                failClosedNotice(
                    symbol: "exclamationmark.shield",
                    title: "File exceeds mobile preview limit",
                    detail: "This file is \(StorageCacheBreakdown.formatBytes(Int64(preview.meta.totalBytes))), exceeding the \(StorageCacheBreakdown.formatBytes(Int64(preview.meta.maxPreviewBytes))) safety cap. Inspect it in Terminal or on the host."
                )
            } else if let slice = preview.slice {
                if preview.meta.truncated {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.triangle")
                            .foregroundStyle(palette.warning.color)
                        Text("Showing lines \(slice.startLine)–\(slice.endLine) of \(slice.totalLines) (preview truncated to mobile cap).")
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                    }
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                ScrollView(.horizontal, showsIndicators: false) {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(slice.lines) { line in
                            HStack(spacing: 10) {
                                Text("\(line.lineNumber)")
                                    .font(GoatTokens.Typography.mono)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .goatTabularDigits()
                                    .frame(width: 40, alignment: .trailing)
                                Text(line.text)
                                    .font(GoatTokens.Typography.mono)
                                    .foregroundStyle(palette.foreground.color)
                                    .fixedSize(horizontal: true, vertical: false)
                            }
                            .padding(.vertical, 2)
                        }
                    }
                    .padding(10)
                }
                .background(palette.groupedCard.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))

                if slice.hasMore, let onLoadMore {
                    GoatSecondaryButton("Next \(FilesBrowserViewModel.maxPreviewWindowLines) lines", systemImage: "arrow.down.circle", isFullWidth: true, action: onLoadMore)
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    private func failClosedNotice(symbol: String, title: String, detail: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Image(systemName: symbol)
                    .foregroundStyle(palette.warning.color)
                Text(title)
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
            }
            Text(detail)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}
