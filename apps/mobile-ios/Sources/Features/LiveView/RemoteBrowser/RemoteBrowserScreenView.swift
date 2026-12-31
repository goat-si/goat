import SwiftUI

/// Native GOAT 2 live browser & desktop screen:
/// - Unified secondary-surface close grammar: leading `chevron.down` collapses the view without killing the
///   session; trailing controls expose the Tabs Management Sheet and an explicit Close Tab action (with clear
///   personal-PC-tab explanation instead of silently vanishing).
/// - Dark neutral canvas stage (`palette.terminalCanvas`) around the live viewport for high legibility in Light & Dark.
/// - Mode-split dock: clean View Mode vs expanded Direct Control Mode.
public struct RemoteBrowserScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.locale) private var locale
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func t(_ key: RemoteBrowserL10n.Key) -> String { RemoteBrowserL10n.string(key, locale: language) }
    @Bindable private var viewModel: RemoteBrowserViewModel
    private let onClose: (() -> Void)?
    private let managesLifecycle: Bool
    private let handoff: RemoteBrowserHandoff?
    /// Closing a tab ends it on the computer, so the control asks first; this dialog does it.
    @State private var confirmsCloseTab = false
    @State private var showsTabsSheet = false
    @State private var height = CGFloat.infinity
    @State private var pictureHeight: CGFloat = 0

    public init(viewModel: RemoteBrowserViewModel, onClose: (() -> Void)? = nil, managesLifecycle: Bool = true, handoff: RemoteBrowserHandoff? = nil) {
        self.viewModel = viewModel
        self.onClose = onClose
        self.managesLifecycle = managesLifecycle
        self.handoff = handoff
    }

    public var body: some View {
        let isShort = height < 620
        // While a whole row of the scrolling controls still fits under Stop. What went wrong with a step takes 44 points.
        let pinsStop = isShort && height - (handoff?.errorMessage == nil ? 0 : 44) >= 314
        VStack(spacing: 0) {
            header
            RemoteBrowserBodyLayout {
                content
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(stageBackground)
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { pictureHeight = $0 }
                VStack(spacing: 0) {
                    if viewModel.showsDock {
                        RemoteBrowserControlDock(
                            viewModel: viewModel,
                            pinsStop: pinsStop,
                            onOpenTabsSheet: { showsTabsSheet = true },
                            onRequestCloseTab: { confirmsCloseTab = true }
                        )
                    }
                }
                VStack(spacing: 0) {
                    if isShort, handoff != nil { Divider().padding(.bottom, 8) }
                    if let handoff { RemoteBrowserHandoffBar(handoff: handoff, viewModel: viewModel, isShort: isShort, hasRoom: pictureHeight > 0) { onClose?() } }
                }
            }
        }
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
        .background(palette.sheet.color.ignoresSafeArea(edges: .bottom))
        .ownsKeyboard()
        .task {
            if managesLifecycle, viewModel.loadState == .idle { await viewModel.load() }
        }
        .onDisappear {
            if managesLifecycle { viewModel.teardown() }
        }
        .onChange(of: viewModel.closedLastTab) { _, closed in
            if closed { onClose?() }
        }
        .sheet(isPresented: $showsTabsSheet) {
            RemoteBrowserTabsSheet(viewModel: viewModel)
                .environment(\.goatPalette, palette)
        }
        .confirmationDialog(
            RemoteBrowserL10n.closeTabConfirmTitle(locale: language),
            isPresented: $confirmsCloseTab,
            titleVisibility: .visible
        ) {
            Button(t(.closeTab), role: .destructive) {
                Task { _ = await viewModel.closeActiveTab() }
            }
            .disabled(!viewModel.canCloseActiveTab)
        } message: {
            Text(RemoteBrowserL10n.closeTabConfirmMessage(machineName: viewModel.remoteMachineName, locale: language))
        }
        .onChange(of: scenePhase) { _, phase in
            // RN useAppForeground: only background ends the live view; inactive keeps it.
            if managesLifecycle { viewModel.setForeground(phase != .background) }
        }
    }

    /// Dark neutral canvas behind live pictures so remote pages stand out cleanly without bright white margins.
    private var stageBackground: Color {
        if viewModel.loadState == .live, viewModel.frame != nil, viewModel.unavailableReason == nil {
            return palette.terminalCanvas.color
        }
        return palette.sheet.color
    }

    // MARK: Header

    private var header: some View {
        ZStack {
            headerTitle
            RemoteBrowserGlassGroup(spacing: 8) {
                HStack(spacing: 6) {
                    if let onClose {
                        RemoteBrowserIconButton(
                            symbol: "chevron.down",
                            label: RemoteBrowserL10n.collapseViewLabel(locale: language),
                            floating: true,
                            action: onClose
                        )
                        .accessibilityIdentifier("remote-browser-collapse")
                    }
                    Spacer(minLength: 8)
                    trailingControls
                }
            }
        }
        .padding(.horizontal, 12)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
    }

    @ViewBuilder
    private var headerTitle: some View {
        let titleText = activeHeaderTitle
        if viewModel.showsTabsSheetTrigger {
            Button { showsTabsSheet = true } label: {
                HStack(spacing: 4) {
                    Text(titleText)
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Image(systemName: "chevron.down")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(.horizontal, 10)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .padding(.horizontal, 92)
            .accessibilityAddTraits(.isHeader)
            .accessibilityLabel(titleText)
            .accessibilityHint(t(.tabs))
        } else {
            Text(titleText)
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .padding(.horizontal, 60)
                .accessibilityAddTraits(.isHeader)
        }
    }

    private var activeHeaderTitle: String {
        if viewModel.surface == .browser,
           let activeId = viewModel.activeTabId,
           let index = viewModel.tabs.firstIndex(where: { $0.id == activeId }) {
            return viewModel.tabLabel(at: index, locale: language)
        }
        return viewModel.surface.title(locale: language)
    }

    @ViewBuilder
    private var trailingControls: some View {
        if viewModel.showsTabsSheetTrigger {
            Button { showsTabsSheet = true } label: {
                HStack(spacing: 4) {
                    Image(systemName: "square.on.square")
                        .font(.system(size: 14, weight: .medium))
                    if !viewModel.tabs.isEmpty {
                        Text(verbatim: "\(viewModel.tabs.count)")
                            .font(.system(size: 12, weight: .semibold))
                            .goatTabularDigits()
                    }
                }
                .foregroundStyle(palette.icon.color)
                .padding(.horizontal, viewModel.tabs.isEmpty ? 0 : 10)
                .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                .remoteBrowserFloatingChrome(Capsule())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(t(.tabs))
            .accessibilityIdentifier("remote-browser-header-tabs")
        } else if viewModel.canOpenPage, !viewModel.showsOpenPage {
            RemoteBrowserIconButton(symbol: "plus", label: t(.newTab), floating: true) {
                viewModel.requestNewTab()
            }
        }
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
            // A picture always wins: the tab list leaves out the tabs of a headless or relayed browser.
            if let frame = viewModel.frame, viewModel.unavailableReason == nil {
                RemoteBrowserViewportView(
                    image: viewModel.frameImage,
                    frameWidth: frame.width,
                    frameHeight: frame.height,
                    agentCursor: viewModel.agentCursor,
                    isInteractive: viewModel.hasControlLease,
                    interactionEpoch: viewModel.interactionEpoch,
                    pageLabel: viewModel.surface.title(locale: language),
                    onIntent: { intent, size in viewModel.handle(intent, containerSize: size) }
                )
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if viewModel.showsEmptyState {
                emptyState
            } else if let reason = viewModel.unavailableReason {
                statusView(symbol: reason.symbolName(for: viewModel.surface), message: reason.message(for: viewModel.surface, locale: language))
            } else {
                loadingIndicator
            }
        }
    }

    /// Nothing is open. Where this phone may open pages, the address field below takes the first one.
    private var emptyState: some View {
        VStack(spacing: 10) {
            Image(systemName: viewModel.surface == .browser ? "globe" : "desktopcomputer")
                .font(.system(size: 24, weight: .regular))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(t(viewModel.surface == .browser ? .noTabs : .noWindow))
                .font(.headline)
                .foregroundStyle(palette.foreground.color)
            if viewModel.showsOpenPage {
                Text(t(.openPageHint))
                    .font(.system(size: 15))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 320)
            }
        }
        .padding(.horizontal, 24)
        .accessibilityElement(children: .combine)
    }

    private var loadingIndicator: some View {
        ProgressView()
            .tint(palette.icon.color)
    }

    private func statusView(symbol: String, message: String) -> some View {
        VStack(spacing: 10) {
            Image(systemName: symbol)
                .font(.system(size: 24, weight: .regular))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(message)
                .font(.system(size: 15))
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 320)
            if viewModel.showsDesktopStatusResume {
                Text(RemoteBrowserPhoneCopy.resumeOnComputer(surface: viewModel.surface, locale: language))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 320)
            }
        }
        .padding(.horizontal, 24)
    }
}

/// The picture, the controls and the step's button, in this order. The picture gets what the other two leave, and never less
/// than 88 pt while there is room. The controls scroll then.
struct RemoteBrowserBodyLayout: Layout {
    static func heights(in height: CGFloat, controls: CGFloat, footer: CGFloat) -> [CGFloat] {
        let room = max(0, height - footer)
        let dock = min(controls, room - min(88, room / 2))
        return [room - dock, dock, min(footer, height)]
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        proposal.replacingUnspecifiedDimensions(by: CGSize(width: 390, height: 600))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let ideal = subviews.map { $0.sizeThatFits(ProposedViewSize(width: bounds.width, height: nil)).height }
        var y = bounds.minY
        for (subview, height) in zip(subviews, Self.heights(in: bounds.height, controls: ideal[1], footer: ideal[2])) {
            subview.place(at: CGPoint(x: bounds.minX, y: y), proposal: ProposedViewSize(width: bounds.width, height: height))
            y += height
        }
    }
}
