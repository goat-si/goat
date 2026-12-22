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
    @Environment(\.locale) private var locale
    let terminology: ChangeRequestTerminology
    let links: [ThreadGitLinkedPullRequest]
    let canEdit: Bool
    let canWatch: Bool
    let onOpen: (ThreadGitLinkedPullRequest) -> Void
    let onToggleWatch: (ThreadGitLinkedPullRequest) -> Void
    let onUnlink: (ThreadGitLinkedPullRequest) -> Void

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(GitL10n.linkedChangeRequests(plural: terminology.plural, locale: effectiveLocale))
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 8)

            let uniqueLinks = Self.deduplicatedLinks(links)
            let firstID = uniqueLinks.first?.id
            let lastID = uniqueLinks.last?.id
            LazyVStack(spacing: 0) {
                ForEach(uniqueLinks) { link in
                    let isFirst = link.id == firstID
                    let isLast = link.id == lastID
                    rowView(link, showSeparator: !isLast)
                        .background(
                            palette.card.color,
                            in: UnevenRoundedRectangle(
                                topLeadingRadius: isFirst ? 24 : 0,
                                bottomLeadingRadius: isLast ? 24 : 0,
                                bottomTrailingRadius: isLast ? 24 : 0,
                                topTrailingRadius: isFirst ? 24 : 0,
                                style: .continuous
                            )
                        )
                }
            }
        }
    }

    private static func deduplicatedLinks(_ links: [ThreadGitLinkedPullRequest]) -> [ThreadGitLinkedPullRequest] {
        var seen = Set<String>()
        return links.filter { seen.insert($0.id).inserted }
    }

    private func rowView(_ link: ThreadGitLinkedPullRequest, showSeparator: Bool) -> some View {
        Button {
            onOpen(link)
        } label: {
            rowContent(link, showSeparator: showSeparator)
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .contextMenu {
            Button {
                copyLink(link.url)
            } label: {
                Label(GitL10n.copyLink(locale: effectiveLocale), systemImage: "link")
            }

            if canWatch && (link.isWatching || link.isOpen) {
                Button {
                    onToggleWatch(link)
                } label: {
                    Label(
                        link.isWatching
                            ? GitL10n.stopWatching(locale: effectiveLocale)
                            : GitL10n.watchForChanges(locale: effectiveLocale),
                        systemImage: link.isWatching ? "eye.slash" : "eye"
                    )
                }
            }

            if canEdit {
                Button(role: .destructive) {
                    onUnlink(link)
                } label: {
                    Label(
                        link.source == "stack"
                            ? GitL10n.dismissFromThread(locale: effectiveLocale)
                            : GitL10n.unlinkFromThread(locale: effectiveLocale),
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

                Text(link.title ?? GitL10n.waitingForHostState(locale: effectiveLocale))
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
