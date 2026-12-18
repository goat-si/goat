import SwiftUI

struct DiffFileRowView: View {
    @Environment(\.goatPalette) private var palette
    let file: DiffFileSummaryItem
    let isSelected: Bool
    let onSelect: () -> Void
    let onToggleReviewed: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Button(action: onSelect) {
                HStack(spacing: 10) {
                    Text(file.status.shortCode)
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(statusForeground)
                        .frame(width: 22, height: 22)
                        .background(statusSurface)
                        .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))

                    VStack(alignment: .leading, spacing: 2) {
                        Text(fileName)
                            .font(GoatTokens.Typography.rowTitle)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        Text(file.path)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }

                    Spacer(minLength: 6)

                    if file.isBinary {
                        Text("BIN")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 3)
                            .background(palette.groupedCard.color)
                            .clipShape(Capsule())
                    } else {
                        HStack(spacing: 6) {
                            Text("+\(file.additions)")
                                .font(GoatTokens.Typography.badge)
                                .foregroundStyle(palette.diffAddForeground.color)
                                .goatTabularDigits()
                            Text("-\(file.deletions)")
                                .font(GoatTokens.Typography.badge)
                                .foregroundStyle(palette.diffRemoveForeground.color)
                                .goatTabularDigits()
                        }
                    }
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            Button(action: onToggleReviewed) {
                Image(systemName: file.reviewed ? "checkmark.circle.fill" : "circle")
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(file.reviewed ? palette.statusOnline.color : palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel(file.reviewed ? "Mark unreviewed" : "Mark reviewed")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(isSelected ? palette.groupedCard.color : palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(
                    isSelected ? palette.primary.color : palette.border.color,
                    lineWidth: isSelected ? 1.5 : GoatTokens.Layout.borderWidth
                )
        )
    }

    private var fileName: String {
        file.path.split(separator: "/").last.map(String.init) ?? file.path
    }

    private var statusForeground: Color {
        switch file.status {
        case .added: return palette.diffAddForeground.color
        case .deleted: return palette.diffRemoveForeground.color
        case .modified: return palette.focus.color
        case .renamed: return palette.warning.color
        case .binary: return palette.foregroundMuted.color
        }
    }

    private var statusSurface: Color {
        switch file.status {
        case .added: return palette.diffAddSurface.color
        case .deleted: return palette.diffRemoveSurface.color
        case .modified: return palette.diffHunkSurface.color
        case .renamed: return palette.groupedCard.color
        case .binary: return palette.groupedCard.color
        }
    }
}

struct DiffHunkCardView: View {
    @Environment(\.goatPalette) private var palette
    let hunk: DiffHunkItem
    let isCollapsed: Bool
    let comments: [PrReviewCommentItem]
    let onToggleCollapse: () -> Void
    let onCopyHunk: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Button(action: onToggleCollapse) {
                    HStack(spacing: 6) {
                        Image(systemName: isCollapsed ? "chevron.right" : "chevron.down")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(palette.diffHunkForeground.color)
                        Text(hunk.header)
                            .font(GoatTokens.Typography.mono)
                            .foregroundStyle(palette.diffHunkForeground.color)
                            .lineLimit(1)
                            .truncationMode(.tail)
                    }
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                Button(action: onCopyHunk) {
                    Image(systemName: "doc.on.doc")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Copy hunk")
            }
            .padding(.horizontal, 10)
            .background(palette.diffHunkSurface.color)

            if !isCollapsed {
                ScrollView(.horizontal, showsIndicators: false) {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(hunk.lines) { line in
                            diffLineRow(line)
                        }
                    }
                    .frame(minWidth: 320, alignment: .leading)
                }

                if !comments.isEmpty {
                    Divider().overlay(palette.border.color)
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(comments) { comment in
                            DiffReviewCommentPreviewCard(comment: comment)
                        }
                    }
                    .padding(10)
                    .background(palette.groupedCard.color)
                }
            }
        }
        .goatCardStyle(palette)
    }

    private func diffLineRow(_ line: DiffLineItem) -> some View {
        let prefix: String
        let bg: Color
        let fg: Color
        switch line.kind {
        case .addition:
            prefix = "+"
            bg = palette.diffAddSurface.color
            fg = palette.diffAddForeground.color
        case .deletion:
            prefix = "-"
            bg = palette.diffRemoveSurface.color
            fg = palette.diffRemoveForeground.color
        case .context:
            prefix = " "
            bg = palette.card.color
            fg = palette.foreground.color
        case .noNewline:
            prefix = "\\"
            bg = palette.groupedCard.color
            fg = palette.foregroundMuted.color
        }

        return HStack(spacing: 8) {
            Text(line.oldLine.map(String.init) ?? "")
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
                .frame(width: 34, alignment: .trailing)
            Text(line.newLine.map(String.init) ?? "")
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
                .frame(width: 34, alignment: .trailing)
            Text("\(prefix)\(line.content)")
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(fg)
                .fixedSize(horizontal: true, vertical: false)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(bg)
    }
}

struct DiffReviewCommentPreviewCard: View {
    @Environment(\.goatPalette) private var palette
    let comment: PrReviewCommentItem

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                Image(systemName: "text.bubble")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.focus.color)
                Text(comment.author)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foreground.color)
                if let line = comment.line {
                    Text("L\(line)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                Spacer()
                Text(comment.resolved ? "Resolved" : "Open")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(comment.resolved ? palette.statusOnline.color : palette.attention.color)
            }
            Text(comment.body)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
        }
        .padding(10)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}
