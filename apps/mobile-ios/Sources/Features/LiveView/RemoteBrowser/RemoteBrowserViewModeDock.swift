import SwiftUI

/// Quiet, functional View Mode bottom bar (`!hasControlLease && !opensNewTab`):
/// - Eliminates the broken-looking empty URL input and 3 dimmed history circles (`PHIL-02`, `INV-03`).
/// - Shows the current page host pill ONLY when a URL is known (1-tap copy + open externally).
/// - Surfaces clear primary monochrome `직접 제어` (`Take control`), explicit `탭 닫기` (or dimmed in-place PC-tab
///   explainer per `PHIL-04`), and `탭 N` sheet trigger using `--radius-control` (`10pt`).
struct RemoteBrowserViewModeDock: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL
    @Bindable var viewModel: RemoteBrowserViewModel
    let showsStop: Bool
    let onOpenTabsSheet: () -> Void
    let onRequestCloseTab: () -> Void

    @State private var copiedURL = false
    @State private var showsPersonalTabNotice = false

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func t(_ key: RemoteBrowserL10n.Key) -> String { RemoteBrowserL10n.string(key, locale: language) }
    private let controlRadius: CGFloat = 10

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let host = viewModel.activeTabDisplayHost, let rawURL = viewModel.activeTabKnownURL {
                knownURLRow(host: host, rawURL: rawURL)
            }
            if showsPersonalTabNotice && viewModel.activeTabClosability.isBlockedPersonalPcTab {
                Text(RemoteBrowserL10n.personalPcTabExplainer(locale: language))
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("remote-browser-pc-tab-notice")
            }
            actionRow
        }
        .onChange(of: viewModel.activeTabId) { _, _ in
            copiedURL = false
            showsPersonalTabNotice = false
        }
    }

    private func knownURLRow(host: String, rawURL: String) -> some View {
        HStack(spacing: 8) {
            Button {
                ThreadFeedClipboard.copy(rawURL)
                GoatHaptics.shared.trigger(.selectionTick)
                copiedURL = true
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: copiedURL ? "checkmark" : "globe")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text(copiedURL ? RemoteBrowserL10n.copiedURLNotice(locale: language) : host)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer(minLength: 4)
                    Image(systemName: "doc.on.doc")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(.horizontal, 12)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: controlRadius, style: .continuous))
                .contentShape(RoundedRectangle(cornerRadius: controlRadius, style: .continuous))
            }
            .buttonStyle(.plain)
            .accessibilityLabel(RemoteBrowserL10n.copyPageURLAccessibility(host: host, locale: language))
            .accessibilityIdentifier("remote-browser-view-url-pill")

            if let external = RemoteBrowserHostURL.externalURL(from: rawURL) {
                Button {
                    openURL(external)
                } label: {
                    Image(systemName: "arrow.up.right")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: controlRadius, style: .continuous))
                        .contentShape(RoundedRectangle(cornerRadius: controlRadius, style: .continuous))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(RemoteBrowserL10n.openInBrowserLabel(locale: language))
                .accessibilityIdentifier("remote-browser-view-open-external")
            }
        }
    }

    private var actionRow: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) {
                primaryControls
                Spacer(minLength: 4)
                secondaryControls
            }
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) { primaryControls }
                HStack(spacing: 8) { secondaryControls }
            }
        }
    }

    @ViewBuilder
    private var primaryControls: some View {
        if showsStop { RemoteBrowserStopButton(viewModel: viewModel) }
        if viewModel.showsTakeControl {
            let enabled = viewModel.canTakeControl
            Button {
                Task { await viewModel.takeControl() }
            } label: {
                HStack(spacing: 6) {
                    if viewModel.isControlBusy {
                        ProgressView().controlSize(.small).tint(palette.primaryForeground.color)
                    } else {
                        Image(systemName: "cursorarrow.click.2").font(.system(size: 13, weight: .semibold))
                    }
                    Text(t(.takeControl))
                        .font(.system(size: 13, weight: .semibold))
                        .lineLimit(1)
                }
                .foregroundStyle(enabled ? palette.primaryForeground.color : palette.foregroundMuted.color)
                .padding(.horizontal, 16)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(
                    enabled ? palette.primary.color : palette.groupedCard.color,
                    in: RoundedRectangle(cornerRadius: controlRadius, style: .continuous)
                )
                .contentShape(RoundedRectangle(cornerRadius: controlRadius, style: .continuous))
            }
            .buttonStyle(.plain)
            .disabled(!enabled)
            .accessibilityLabel(t(.takeControl))
            .accessibilityIdentifier("remote-browser-take-control")
            .fixedSize()
        }
    }

    @ViewBuilder
    private var secondaryControls: some View {
        let closability = viewModel.activeTabClosability
        if closability.isClosable || closability.isBlockedPersonalPcTab {
            let isPersonal = closability.isBlockedPersonalPcTab
            Button {
                if isPersonal {
                    showsPersonalTabNotice = true
                } else {
                    onRequestCloseTab()
                }
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: "xmark.square")
                        .font(.system(size: 13, weight: .medium))
                    Text(viewModel.isClosingTab ? t(.closingTab) : t(.closeTab))
                        .font(.system(size: 13, weight: .semibold))
                        .lineLimit(1)
                }
                .foregroundStyle(isPersonal ? palette.foregroundMuted.color : palette.danger.color)
                .padding(.horizontal, 12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: controlRadius, style: .continuous))
                .contentShape(RoundedRectangle(cornerRadius: controlRadius, style: .continuous))
            }
            .buttonStyle(.plain)
            .disabled(viewModel.isClosingTab)
            .accessibilityLabel(isPersonal ? RemoteBrowserL10n.personalPcTabExplainer(locale: language) : t(.closeTab))
            .accessibilityIdentifier("remote-browser-dock-close-tab")
            .fixedSize()
        }
    }
}

/// Ends all agent control on that computer.
struct RemoteBrowserStopButton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: RemoteBrowserViewModel

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let title = viewModel.surface.stopLabel(locale: language)
        Button { Task { await viewModel.emergencyStop() } } label: {
            HStack(spacing: 6) {
                if viewModel.isStopping {
                    ProgressView().controlSize(.small).tint(.white)
                } else {
                    Image(systemName: "stop.fill").font(.system(size: 11, weight: .semibold))
                }
                Text(viewModel.isStopping ? RemoteBrowserL10n.string(.stopping, locale: language) : title)
                    .font(.system(size: 13, weight: .semibold))
                    .lineLimit(1)
            }
            .foregroundStyle(Color.white)
            .padding(.horizontal, 14)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.stopActionFill.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        }
        .buttonStyle(.plain)
        .disabled(viewModel.isStopping)
        .accessibilityLabel(title)
        .fixedSize()
    }
}
