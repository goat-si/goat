import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The line under a coordinator. A tap opens its threads in a sheet.
struct LaunchedGroupLine: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let counts: LaunchedGroupCounts
    let onOpen: () -> Void

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Button(action: onOpen) {
            HStack(spacing: 8) {
                Text(LaunchedText.summary(counts, language))
                    .agentText(size: 12, relativeTo: .caption, digits: true)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.leading)
                Spacer(minLength: 4)
                LaunchedChevron()
            }
            .launchFoldLine(depth: 0)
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
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(item.job.title)
                        .font(.body)
                        .fontWeight(item.counts.unread > 0 ? .semibold : .medium)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    if !item.job.clientLabel.isEmpty {
                        Text(item.job.clientLabel)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                    Text(LaunchedText.summary(item.counts, isJob: true, language))
                        .agentText(size: 12, relativeTo: .caption, digits: true)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.leading)
                }
                Spacer(minLength: 4)
                LaunchedChevron()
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

struct LaunchedChevron: View {
    @Environment(\.goatPalette) private var palette

    var body: some View {
        Image(systemName: "chevron.right")
            .font(.system(size: 10, weight: .semibold))
            .foregroundStyle(palette.iconMuted.color)
            .accessibilityHidden(true)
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
