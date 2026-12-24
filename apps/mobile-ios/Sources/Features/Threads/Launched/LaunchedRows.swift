import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The line under a coordinator. A tap opens its threads in a sheet.
struct LaunchedGroupLine: View {
    @Environment(\.locale) private var locale
    let counts: LaunchedGroupCounts
    let onOpen: () -> Void

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Button(action: onOpen) {
            LineThatOpens(text: LaunchedText.summary(counts, language)).launchFoldLine(depth: 0)
        }
        .buttonStyle(.plain)
        .accessibilityHint(LaunchedText.opensThreads(language))
    }
}

/// A job an external client started. The client's label comes from the host.
struct ExternalJobRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let item: ExternalJobItem
    var showsDivider = false
    let onOpen: () -> Void

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Button(action: onOpen) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(item.job.title)
                        .font(.body)
                        .fontWeight(item.counts.unread > 0 ? .semibold : .medium)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    if !item.job.clientLabel.isEmpty {
                        // The title is cut before the client. A client name is cut only when it would leave no room.
                        Text(item.job.clientLabel)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                            .frame(maxWidth: 180)
                            .fixedSize(horizontal: true, vertical: false)
                    }
                }
                LineThatOpens(text: LaunchedText.summary(item.counts, isJob: true, language))
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 11)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .overlay(alignment: .bottom) {
            if showsDivider {
                Rectangle()
                    .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                    .frame(height: GoatTokens.Layout.hairlineWidth)
                    .padding(.leading, 20)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityHint(LaunchedText.opensJob(language))
    }
}

/// The chevron and the counts behind it, on the rows that open a sheet. A long line breaks between two counts.
struct LineThatOpens: View {
    @Environment(\.goatPalette) private var palette
    @ScaledMetric(relativeTo: .caption) private var chevronSize: CGFloat = 10
    let text: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: "chevron.right")
                .font(.system(size: chevronSize, weight: .semibold))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(Self.withWholeCounts(text))
                .agentText(size: 12, relativeTo: .caption, digits: true)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.leading)
                .accessibilityLabel(text)
        }
    }

    static func withWholeCounts(_ text: String) -> String {
        text.components(separatedBy: " · ").map { $0.replacingOccurrences(of: " ", with: "\u{00A0}") }.joined(separator: " · ")
    }
}

/// The end of a list of pages: loading, a failure with Retry, or nothing.
struct LaunchedPageFooter: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let isLoading: Bool
    let hasFailed: Bool
    let onRetry: () -> Void

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if hasFailed {
            Button(action: onRetry) {
                Text(LaunchedText.retry(language))
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        } else if isLoading {
            ProgressView()
                .controlSize(.small)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                .accessibilityLabel(LaunchedText.loading(language))
        }
    }
}

extension View {
    /// A row of a sheet's list, without the list's own insets, lines and fill.
    func launchedListRow() -> some View {
        listRowInsets(EdgeInsets()).listRowSeparator(.hidden).listRowBackground(Color.clear)
    }
}
