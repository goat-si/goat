import SwiftUI

/// Native port of the GOAT 2 live browser screen (Goat2LiveViewScreen in BrowserPreviewRouteScreen.tsx),
/// presented full screen like the RN ThreadBrowserPreview route (Stack.tsx fullScreenModal): Close, the
/// centered title and the Tabs menu on top, the "You are controlling" strip, the live picture or its status,
/// and the floating control dock.
public struct RemoteBrowserScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.locale) private var locale
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @Bindable private var viewModel: RemoteBrowserViewModel
    private let onClose: (() -> Void)?
    private let managesLifecycle: Bool

    public init(viewModel: RemoteBrowserViewModel, onClose: (() -> Void)? = nil, managesLifecycle: Bool = true) {
        self.viewModel = viewModel
        self.onClose = onClose
        self.managesLifecycle = managesLifecycle
    }

    public var body: some View {
        VStack(spacing: 0) {
            header
            if viewModel.hasControlLease {
                controllingStrip
            }
            content
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
            RemoteBrowserControlDock(viewModel: viewModel)
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .task {
            if managesLifecycle, viewModel.loadState == .idle { await viewModel.load() }
        }
        .onDisappear {
            if managesLifecycle { viewModel.teardown() }
        }
        .onChange(of: scenePhase) { _, phase in
            // RN useAppForeground: only background ends the live view; inactive keeps it.
            if managesLifecycle { viewModel.setForeground(phase != .background) }
        }
    }

    // MARK: Header

    private var header: some View {
        ZStack {
            Text(viewModel.surface.title)
                .font(.headline)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .accessibilityAddTraits(.isHeader)
            RemoteBrowserGlassGroup(spacing: 8) {
                HStack {
                    if let onClose {
                        RemoteBrowserIconButton(symbol: "xmark", label: "Close browser", floating: true, action: onClose)
                    }
                    Spacer(minLength: 8)
                    if viewModel.showsCloseActiveTab, !viewModel.showsTabMenu {
                        RemoteBrowserIconButton(
                            symbol: "xmark.square",
                            label: viewModel.isClosingTab ? RemoteBrowserL10n.closingTabTitle() : RemoteBrowserL10n.closeTabTitle(),
                            floating: true
                        ) {
                            Task { _ = await viewModel.closeActiveTab() }
                        }
                        .disabled(viewModel.isClosingTab)
                        .opacity(viewModel.isClosingTab ? 0.5 : 1)
                    }
                    if viewModel.showsTabMenu {
                        tabsMenu
                    } else if viewModel.canOpenPage, !viewModel.showsOpenPage {
                        RemoteBrowserIconButton(symbol: "plus", label: RemoteBrowserL10n.string(.newTab, locale: language), floating: true) {
                            viewModel.requestNewTab()
                        }
                    }
                }
            }
        }
        .padding(.horizontal, 12)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
    }

    private var tabsMenu: some View {
        Menu {
            Picker("Tabs", selection: Binding<String?>(
                get: { viewModel.activeTabId },
                set: { next in if let next { viewModel.selectTab(next) } }
            )) {
                ForEach(Array(viewModel.tabs.enumerated()), id: \.element.id) { index, tab in
                    Text(viewModel.tabLabel(at: index)).tag(Optional(tab.id))
                }
            }
            .pickerStyle(.inline)
            if viewModel.canOpenPage {
                Button { viewModel.requestNewTab() } label: {
                    Label(RemoteBrowserL10n.string(.newTab, locale: language), systemImage: "plus")
                }
            }
            if viewModel.showsCloseActiveTab {
                Divider()
                Button(role: .destructive) {
                    Task { _ = await viewModel.closeActiveTab() }
                } label: {
                    Label(
                        viewModel.isClosingTab ? RemoteBrowserL10n.closingTabTitle() : RemoteBrowserL10n.closeTabTitle(),
                        systemImage: "xmark.square"
                    )
                }
                .disabled(viewModel.isClosingTab)
            }
        } label: {
            Image(systemName: "square.on.square")
                .font(.body.weight(.medium))
                .foregroundStyle(palette.icon.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .remoteBrowserFloatingChrome(Circle())
        }
        .menuIndicator(.hidden)
        .buttonStyle(.plain)
        .accessibilityLabel("Tabs")
    }

    private var controllingStrip: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) {
                controllingLabel
                Spacer(minLength: 8)
                controllingHint
            }
            VStack(alignment: .leading, spacing: 2) {
                controllingLabel
                controllingHint
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.recessedTray.color)
        .accessibilityElement(children: .combine)
    }

    private var controllingLabel: some View {
        Label("You are controlling", systemImage: "cursorarrow")
            .font(.footnote.weight(.semibold))
            .foregroundStyle(palette.foreground.color)
            .lineLimit(1)
    }

    private var controllingHint: some View {
        Text("Tap Release control when done.")
            .font(.footnote)
            .foregroundStyle(palette.foregroundMuted.color)
            .lineLimit(1)
    }

    // MARK: Picture

    @ViewBuilder
    private var content: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            loadingIndicator
        case let .failed(message):
            statusView(symbol: "exclamationmark.triangle", message: message)
        case .live:
            if viewModel.showsOpenPage {
                openPagePrompt
            } else if let frame = viewModel.frame, viewModel.unavailableReason == nil {
                RemoteBrowserViewportView(
                    image: viewModel.frameImage,
                    frameWidth: frame.width,
                    frameHeight: frame.height,
                    agentCursor: viewModel.agentCursor,
                    isInteractive: viewModel.hasControlLease,
                    interactionEpoch: viewModel.interactionEpoch,
                    onIntent: { intent, size in viewModel.handle(intent, containerSize: size) }
                )
                .aspectRatio(frame.height > 0 ? CGFloat(frame.width) / CGFloat(frame.height) : 16 / 10, contentMode: .fit)
                .goatCardStyle(palette, radius: 12)
            } else if let reason = viewModel.unavailableReason {
                statusView(symbol: reason.symbolName(for: viewModel.surface), message: reason.message(for: viewModel.surface))
            } else {
                loadingIndicator
            }
        }
    }

    /// The first page of a thread. The address field below takes it.
    private var openPagePrompt: some View {
        VStack(spacing: 10) {
            Image(systemName: "globe")
                .font(.system(size: 24, weight: .regular))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(RemoteBrowserL10n.string(.openPage, locale: language))
                .font(.headline)
                .foregroundStyle(palette.foreground.color)
            Text(RemoteBrowserL10n.string(.openPageHint, locale: language))
                .font(.system(size: 15))
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 320)
        }
        .padding(.horizontal, 24)
        .accessibilityElement(children: .combine)
    }

    private var loadingIndicator: some View {
        ProgressView()
            .tint(palette.icon.color)
    }

    private func statusView(symbol: String, message: String) -> some View {
        let isGlobe = symbol == "globe"
        return VStack(spacing: 10) {
            Image(systemName: symbol)
                .font(.system(size: 24, weight: .regular))
                .foregroundStyle(isGlobe ? palette.focus.color : palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(message)
                .font(.system(size: 15))
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 320)
            if viewModel.showsDesktopStatusResume {
                Text(RemoteBrowserPhoneCopy.resumeOnComputer(surface: viewModel.surface))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 320)
            }
        }
        .padding(.horizontal, 24)
    }
}
