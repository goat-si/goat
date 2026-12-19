import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Native iOS port of RN's `Linked pull requests` section in `GitOverviewSheet.tsx:354-367`
/// and `LinkedPullRequestList.tsx:56-178`.
struct GitOverviewLinkedPullRequestsSection: View {
    @Environment(\.goatPalette) private var palette
    let terminology: ChangeRequestTerminology
    let links: [ThreadGitLinkedPullRequest]
    let canEdit: Bool
    let canWatch: Bool
    let canOpenLink: (ThreadGitLinkedPullRequest) -> Bool
    let onOpen: (ThreadGitLinkedPullRequest) -> Void
    let onToggleWatch: (ThreadGitLinkedPullRequest) -> Void
    let onUnlink: (ThreadGitLinkedPullRequest) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("LINKED \(terminology.plural.uppercased())")
                .font(.system(size: 12, weight: .bold))
                .tracking(1)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 4)

            VStack(spacing: 0) {
                ForEach(Array(links.enumerated()), id: \.element.id) { index, link in
                    rowView(link, showSeparator: index < links.count - 1)
                }
            }
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 20, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
            )
        }
    }

    private func rowView(_ link: ThreadGitLinkedPullRequest, showSeparator: Bool) -> some View {
        let openable = canOpenLink(link)
        return Group {
            if openable {
                Button {
                    onOpen(link)
                } label: {
                    rowContent(link, showSeparator: showSeparator)
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
            } else {
                rowContent(link, showSeparator: showSeparator)
            }
        }
        .contextMenu {
            Button {
                copyLink(link.url)
            } label: {
                Label("Copy link", systemImage: "link")
            }

            if canWatch && (link.isWatching || link.isOpen) {
                Button {
                    onToggleWatch(link)
                } label: {
                    Label(
                        link.isWatching ? "Stop watching" : "Watch for changes",
                        systemImage: link.isWatching ? "eye.slash" : "eye"
                    )
                }
            }

            if canEdit {
                Button(role: .destructive) {
                    onUnlink(link)
                } label: {
                    Label(
                        link.source == "stack" ? "Dismiss from thread" : "Unlink from thread",
                        systemImage: "xmark"
                    )
                }
            }
        }
    }

    private func rowContent(_ link: ThreadGitLinkedPullRequest, showSeparator: Bool) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: statusSymbol(for: link))
                .font(.system(size: 17, weight: .medium))
                .foregroundStyle(statusColor(for: link))
                .frame(width: 22, height: 22)
                .padding(.top, 2)

            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text(link.repository)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                    Text("#\(String(link.number))")
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                    Spacer(minLength: 4)
                    if let stackSize = link.stackSize, stackSize > 1 {
                        HStack(spacing: 2) {
                            Image(systemName: "square.stack.3d.up")
                                .font(.system(size: 11))
                            Text("\(stackSize)")
                                .font(.caption2)
                                .goatTabularDigits()
                        }
                        .foregroundStyle(palette.foregroundMuted.color)
                    }
                    if link.isOpen && link.isWatching {
                        Image(systemName: "eye")
                            .font(.system(size: 12))
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    if link.additions + link.deletions > 0 {
                        HStack(spacing: 4) {
                            Text("+\(link.additions)")
                                .foregroundStyle(palette.diffAddForeground.color)
                            Text("-\(link.deletions)")
                                .foregroundStyle(palette.diffRemoveForeground.color)
                        }
                        .font(.system(size: 12, weight: .medium, design: .monospaced))
                        .goatTabularDigits()
                    }
                }

                Text(link.title ?? "Waiting for host state")
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(2)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(.leading, 16 + CGFloat(min(link.depth, 3)) * 16)
        .padding(.trailing, 16)
        .padding(.vertical, 12)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
        .contentShape(Rectangle())
        .overlay(alignment: .bottom) {
            if showSeparator {
                Rectangle()
                    .fill(palette.hairlineColor)
                    .frame(height: GoatTokens.Layout.hairlineWidth)
                    .padding(.leading, 50)
            }
        }
    }

    private func statusSymbol(for link: ThreadGitLinkedPullRequest) -> String {
        if link.hasConflicts { return "exclamationmark.triangle" }
        switch link.state {
        case "merged": return "arrow.triangle.merge"
        case "closed": return "xmark.circle"
        default: return link.isDraft ? "doc.plaintext" : "arrow.triangle.pull"
        }
    }

    private func statusColor(for link: ThreadGitLinkedPullRequest) -> Color {
        if link.hasConflicts { return palette.warning.color }
        switch link.state {
        case "merged": return palette.focus.color
        case "closed": return palette.danger.color
        default: return link.isDraft ? palette.foregroundMuted.color : palette.diffAddForeground.color
        }
    }

    private func copyLink(_ url: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = url
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(url, forType: .string)
        #endif
    }
}
