import SwiftUI

/// The app's root: the real shell, or Demo Mode over it.
public struct DemoModeRoot<Live: View>: View {
    private let controller: DemoModeController
    private let identity: GoatAppIdentity
    private let live: () -> Live

    public init(
        controller: DemoModeController = .shared, identity: GoatAppIdentity = .current(), @ViewBuilder live: @escaping () -> Live
    ) {
        self.controller = controller
        self.identity = identity
        self.live = live
    }

    public var body: some View {
        switch controller.phase {
        case .off:
            live()
        case .active:
            if let client = controller.client {
                GoatAppRootView(client: client, identity: identity)
                    .modifier(DemoModePillInset(controller: controller))
            }
        case .leaving:
            DemoModeLeavingView(controller: controller).task { await controller.finishLeaving() }
        }
    }
}

/// Between the demo and the real app. It is on screen for a moment, and longer only when the storage could not be put back.
private struct DemoModeLeavingView: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.locale) private var locale
    let controller: DemoModeController

    var body: some View {
        let palette = GoatColorPalette.resolved(for: scheme)
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        ZStack {
            palette.screen.color.ignoresSafeArea()
            if controller.restoreFailed {
                VStack(spacing: 12) {
                    Text(DemoModeText.restoreFailed.string(language))
                        .font(.subheadline)
                        .foregroundStyle(palette.foreground.color)
                        .multilineTextAlignment(.center)
                    Button(GoatL10n.string(.actionRetry, locale: language)) { Task { await controller.finishLeaving() } }
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .buttonStyle(.plain)
                        .goatMinTouchTarget()
                }
                .padding(24)
            }
        }
    }
}

/// The pill above a whole page: the shell, and the pages that cover it. The page starts below the pill. A safe area inset
/// would not do, because the bar of a navigation stack ignores it and stays under the pill. Without a demo the page is untouched.
struct DemoModePillInset: ViewModifier {
    var controller: DemoModeController = .shared

    func body(content: Content) -> some View {
        if controller.phase == .active {
            VStack(spacing: 0) {
                DemoModePill { controller.exit() }
                content.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        } else {
            content
        }
    }
}

/// Says on every screen that this is a demo, and leaves it with one tap.
struct DemoModePill: View {
    static let accessibilityID = "demo-mode-pill"
    @Environment(\.colorScheme) private var scheme
    @Environment(\.locale) private var locale
    let onExit: () -> Void

    var body: some View {
        let palette = GoatColorPalette.resolved(for: scheme)
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Button(action: onExit) {
            Text(DemoModeText.pill.string(language))
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .minimumScaleFactor(0.8)
                .padding(.horizontal, 14)
                .padding(.vertical, 6)
                .background(Capsule().fill(palette.card.color))
                .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        // On the button itself: around the background, the element would reach under the Dynamic Island, where a tap does nothing.
        .accessibilityIdentifier(Self.accessibilityID)
        .accessibilityHint(DemoModeText.pillHint.string(language))
        .frame(maxWidth: .infinity)
        .background(palette.screen.color.ignoresSafeArea(edges: .top))
    }
}

/// For a person who has no computer to pair yet, below the ways to pair: get the computer app, or look around first.
struct FirstLaunchOptions: View {
    static let exploreID = "demo-mode-explore"
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @State private var startFailed = false
    /// False when the demo could not start.
    let onExplore: () -> Bool

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(spacing: 2) {
            // Side by side where both fit on one line, else one below the other.
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 20) { buttons(language) }
                VStack(spacing: 0) { buttons(language) }
            }
            Text((startFailed ? DemoModeText.startFailed : .exploreHint).string(language))
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 16)
    }

    @ViewBuilder
    private func buttons(_ language: Locale) -> some View {
        GetGoatLink()
        Button { startFailed = !onExplore() } label: { FirstLaunchLabel(title: DemoModeText.explore.string(language)) }
            .buttonStyle(.plain)
            .accessibilityIdentifier(Self.exploreID)
    }
}

/// Opens the page with the computer app. Also on the Bots tab's pair card, the first screen of a new person.
struct GetGoatLink: View {
    static let accessibilityID = "get-goat-for-computer"
    static let url = URL(string: "https://trygoat.ai/download/")!
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL

    var body: some View {
        Button { openURL(Self.url) } label: {
            FirstLaunchLabel(title: DemoModeText.getGoat.string(GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(.isLink)
        .accessibilityIdentifier(Self.accessibilityID)
    }
}

private struct FirstLaunchLabel: View {
    @Environment(\.goatPalette) private var palette
    let title: String

    var body: some View {
        Text(title)
            .font(.subheadline.weight(.medium))
            .foregroundStyle(palette.foreground.color)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
    }
}

/// Stands where the demo would draw a pairing page. Sample data cannot pair, so asking for it ends the demo.
struct DemoModePairingGate: View {
    @Environment(\.goatPalette) private var palette
    var controller: DemoModeController = .shared

    var body: some View {
        palette.screen.color.ignoresSafeArea().onAppear { controller.exit() }
    }
}

/// Settings' way out of the demo.
struct DemoModeSettingsSection: View {
    static let accessibilityID = "demo-mode-settings-exit"
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    var controller: DemoModeController = .shared

    var body: some View {
        if controller.phase == .active {
            let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            Section {
                Button { controller.exit() } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(DemoModeText.exitTitle.string(language)).font(.body).foregroundStyle(palette.foreground.color)
                        Text(DemoModeText.exitDetail.string(language)).font(.footnote).foregroundStyle(palette.foregroundMuted.color)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier(Self.accessibilityID)
                .listRowBackground(SettingsRowSurface())
            }
        }
    }
}
