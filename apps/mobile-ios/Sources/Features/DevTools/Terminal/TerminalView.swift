import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Pushed terminal screen; RN TerminalHeader.tsx and TerminalOverlayControls.tsx.
public struct TerminalView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @Environment(\.threadHeaderLayout) private var headerLayout
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @Bindable public var viewModel: TerminalViewModel
    /// Optional thread project title for the header subtitle (RN `ThreadTerminalRouteScreen.tsx:419`).
    private let projectTitle: String?
    /// Attaches the lines picked from the captured visible output; nil hides Attach output.
    private let attachOutput: ((TerminalContextSelection) -> Void)?
    @State private var showClose = false
    @State private var restartTarget: TerminalSessionItem?
    @State private var showCompose = false
    @State private var keyboard = WorkspaceKeyboardState()
    @State private var focusRequest = 0.0
    @State private var terminalVisible = false
    @State private var captureSequence = 0.0
    @State private var captureRequest = 0.0
    @State private var capturedSelection: TerminalContextSelection?
    @State private var showNoVisibleOutput = false
    @State private var openedIssue: TerminalOpenedIssue?
    /// The text size a pinch would lead to, while the fingers are down.
    @State private var pinchedSize: Double?
    @Environment(\.openURL) private var openURL

    @Environment(\.colorScheme) private var colorScheme

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func t(_ key: TerminalL10n.Key) -> String { TerminalL10n.string(key, locale: language) }

    /// RN follows the app's appearance (`ThreadTerminalRouteScreen.tsx` `getMobileTerminalTheme`).
    private var theme: TerminalThemeSpec { .make(dark: colorScheme == .dark) }

    private var headerSubtitle: String? {
        terminalHeaderSubtitle(
            projectTitle: projectTitle ?? viewModel.threadProjectTitle,
            cwd: viewModel.activeSession?.cwd,
            branch: viewModel.threadBranch,
            worktreePath: viewModel.activeSession?.worktreePath ?? viewModel.threadWorktreePath
        )
    }

    public init(
        viewModel: TerminalViewModel,
        projectTitle: String? = nil,
        attachOutput: ((TerminalContextSelection) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.projectTitle = projectTitle
        self.attachOutput = attachOutput
    }

    public var body: some View {
        content
            .background(theme.backgroundColor.color.ignoresSafeArea())
            .ownsKeyboard()
            .tint(theme.foregroundColor.color)
            .navigationTitle(t(.title))
            .modifier(TerminalHeaderTitleModifier(subtitle: headerSubtitle, theme: theme))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            .navigationBarBackButtonHidden(showsBackToChat)
            #endif
            .toolbar {
                ToolbarItem(placement: .navigation) {
                    if showsBackToChat {
                        Button(t(.backToChat), systemImage: "chevron.left") { leave() }
                    }
                }
                // RN `TerminalHeader.tsx` groups `[terminal options | browse mode]` left-to-right in the trailing glass pill.
                ToolbarItemGroup(placement: .primaryAction) {
                    options.tint(palette.foreground.color)
                    if viewModel.access.canOperate {
                        Button {
                            viewModel.browseMode.toggle()
                            if viewModel.browseMode { keyboard.handle(.didHide) }
                        } label: { Image(systemName: viewModel.browseMode ? "keyboard" : "eye") }
                        .accessibilityLabel(viewModel.browseMode ? t(.resumeTyping) : t(.browseMode))
                        .tint(palette.foreground.color)
                    }
                    Button(t(.closeTerminal), systemImage: "power", action: requestClose)
                        .tint(palette.foreground.color)
                        .disabled(!viewModel.canClose)
                }
            }
            .task(id: ObjectIdentifier(viewModel)) {
                await viewModel.adoptLegacyTextSize()
                if case .idle = viewModel.loadState { await viewModel.loadRoute() }
            }
            #if canImport(UIKit)
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { note in
                keyboard.handleShow(.willShow, note)
            }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidShowNotification)) { note in
                keyboard.handleShow(.didShow, note)
            }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in
                keyboard.handle(.didHide)
            }
            #endif
            .onAppear { terminalVisible = true }
            .onDisappear { terminalVisible = false }
            .alert(closeCopy.title, isPresented: $showClose) {
                Button(GoatL10n.string(.actionClose, locale: language), role: .destructive) { Task { await viewModel.closeTerminal() } }
                Button(GoatL10n.string(.actionCancel, locale: language), role: .cancel) { }
            } message: { Text(closeCopy.message) }
            .alert(
                terminalRestartCopy(label: restartTarget?.metadata.title ?? t(.title), locale: language).title,
                isPresented: Binding(get: { restartTarget != nil }, set: { if !$0 { restartTarget = nil } }),
                presenting: restartTarget
            ) { target in
                Button(t(.restart), role: .destructive) { Task { await viewModel.restartTerminal(id: target.sessionID) } }
                Button(GoatL10n.string(.actionCancel, locale: language), role: .cancel) { }
            } message: { target in Text(terminalRestartCopy(label: target.metadata.title, locale: language).message) }
            .alert(t(.closeFailedTitle), isPresented: $viewModel.closeFailed) {
                Button(t(.ok), role: .cancel) { }
            } message: { Text(t(.closeFailedMessage)) }
            .sheet(isPresented: $showCompose) { TerminalComposeView(viewModel: viewModel) }
            // RN ThreadTerminalRouteScreen.tsx:799-811, 941-950: the captured visible output opens the line picker.
            .sheet(isPresented: Binding(get: { capturedSelection != nil }, set: { if !$0 { capturedSelection = nil } })) {
                if let selection = capturedSelection {
                    TerminalContextSheet(selection: selection) { picked in
                        capturedSelection = nil
                        attachOutput?(picked)
                    }
                }
            }
            .alert(t(.noOutput), isPresented: $showNoVisibleOutput) {
                Button(t(.ok), role: .cancel) { }
            } message: { Text(t(.thereIsNoVisibleOutputToAttach)) }
            .sheet(item: $openedIssue) { opened in
                TerminalIssueSheet(opened: opened, threadID: viewModel.threadID)
            }
            .onChange(of: viewModel.browseMode) { _, browsing in
                if browsing { keyboard.handle(.didHide) }
            }
            // RN `useTerminalExitNavigation`: no live terminal left, so the screen goes back to the thread.
            .onChange(of: viewModel.exitRequested) { _, exit in
                if exit { leave() }
            }
    }

    private var showsBackToChat: Bool {
        terminalShowsBackToChat(navigator: navigator, headerLayout: headerLayout)
    }

    /// Back, or the thread in the terminal's place when nothing is under it (P7T2b-08).
    private func leave() {
        if let navigator, let environmentID = viewModel.environmentID, let threadID = viewModel.threadID {
            leaveTerminal(navigator: navigator, thread: GoatThreadRef(environmentId: environmentID, threadId: threadID))
        } else {
            dismiss()
        }
    }

    /// A terminal that already ended closes at once.
    private func requestClose() {
        if viewModel.activeSession?.asksBeforeClose == true { showClose = true } else { Task { await viewModel.closeTerminal() } }
    }

    private func dismissKeyboard() {
        #if canImport(UIKit)
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        #endif
    }

    /// RN shows the capture entries only over the native surface (hasNativeSurface).
    private var showsAttachVisibleOutput: Bool {
        #if canImport(UIKit) && canImport(GhosttyKit)
        attachOutput != nil
        #else
        false
        #endif
    }

    /// Each request is a new positive value (RN ThreadTerminalRouteScreen.tsx:214-220).
    private func requestCapture() {
        captureSequence += 1
        captureRequest = captureSequence
    }

    /// RN onCapture (ThreadTerminalRouteScreen.tsx:942-950): text opens the picker, nothing visible says so.
    private func receiveCapture(_ text: String) {
        captureRequest = 0
        if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            showNoVisibleOutput = true
        } else {
            capturedSelection = TerminalContextSelection(capturedText: text)
        }
    }

    private var closeCopy: (title: String, message: String) {
        terminalCloseCopy(labels: [viewModel.activeSession?.metadata.title ?? t(.title)], locale: language)
    }

    private func linkActions(for url: URL) async -> [TerminalLinkAction] {
        let context = await viewModel.linkContext()
        let live = context.thread.flatMap { thread in navigator.map { LiveSurfaceActions(thread: thread, navigator: $0) } }
        let issues = viewModel.client as? any ForgeIssuesClientProtocol
        let destinations = TerminalLinks.destinations(for: url, context: context) { destination in
            switch destination {
            case .pullRequest(let route, _): ThreadGitPullRequestRouting.canOpen(route: route, navigator: navigator)
            case .issue: issues != nil
            case .computerPage: live?.canOpenBrowserPreview == true
            case .web, .unreachable: true
            }
        }
        return destinations.map { destination in
            switch destination {
            case .pullRequest(let route, let number):
                TerminalLinkAction(title: TerminalL10n.format(.openPullRequest, locale: language, Int64(number)), symbol: "arrow.triangle.pull") {
                    navigator?.navigate(route)
                }
            case .issue(let issue, let cwd):
                TerminalLinkAction(title: TerminalL10n.format(.openIssue, locale: language, Int64(issue.number)), symbol: "exclamationmark.circle") {
                    guard let issues, let environmentID = context.thread?.environmentId else { return }
                    let opened = navigator?.openIssue(
                        issue, environmentID: environmentID, projectID: context.projectID, workspaceRoot: cwd,
                        threadID: context.thread?.threadId, url: url, projects: issues.availableIssueProjects()
                    )
                    if opened == true { return }
                    openedIssue = TerminalOpenedIssue(ref: issue, environmentID: environmentID, cwd: cwd, client: issues)
                }
            case .computerPage(let page):
                TerminalLinkAction(
                    title: TerminalL10n.format(.openOnMachine, locale: language, TerminalLinks.address(of: page), context.machineName),
                    symbol: "macwindow"
                ) { live?.openPage(page.absoluteString) }
            case .web(let page):
                TerminalLinkAction(title: TerminalL10n.format(.openLink, locale: language, TerminalLinks.address(of: page)), symbol: "arrow.up.right") {
                    openURL(page)
                }
            case .unreachable(let address):
                TerminalLinkAction(
                    title: TerminalL10n.format(.addressUnreachable, locale: language, address, context.machineName),
                    symbol: "network.slash", isEnabled: false
                ) {}
            }
        }
    }

    private var newShellSubtitle: String {
        guard let folder = terminalPathBasename(viewModel.activeSession?.cwd) ?? terminalPathBasename(viewModel.threadWorktreePath) else {
            return t(.startShellThread)
        }
        return TerminalL10n.format(.startShellIn, locale: language, folder)
    }

    /// RN TerminalHeader.tsx:63-149: text size, sessions, browse, open and close.
    private var options: some View {
        Menu {
            Section(t(.textSize)) {
                Button(String(format: "A- %.1f pt", max(6, viewModel.textSize - 0.5))) {
                    viewModel.adjustTextSize(-0.5)
                }.disabled(viewModel.textSize <= 6)
                Button(String(format: "A+ %.1f pt", min(14, viewModel.textSize + 0.5))) {
                    viewModel.adjustTextSize(0.5)
                }.disabled(viewModel.textSize >= 14)
            }
            ForEach(viewModel.sessions) { session in
                Button { Task { await viewModel.openSession(session.sessionID) } } label: {
                    Label {
                        Text(session.metadata.title)
                        Text("\(terminalMenuStatus(session.status, locale: language)) · \(terminalPathBasename(session.cwd) ?? session.cwd)")
                    } icon: {
                        Image(systemName: session.sessionID == viewModel.activeSession?.sessionID ? "checkmark" : "terminal")
                    }
                }.disabled(!viewModel.access.canOperate)
            }
            Button {
                viewModel.browseMode.toggle()
                if viewModel.browseMode { keyboard.handle(.didHide) }
            } label: {
                Label { Text(viewModel.browseMode ? t(.resumeTyping) : t(.browseMode)); Text(t(.scrollAndInspectWithoutTyping)) }
                    icon: { Image(systemName: viewModel.browseMode ? "keyboard" : "eye") }
            }
                .disabled(!viewModel.access.canOperate || viewModel.isOpeningTui)
            Button { Task { await viewModel.openSession(nextOpenTerminalId(listed: viewModel.sessions.map(\.sessionID), active: viewModel.activeSession?.sessionID)) } } label: {
                Label {
                    Text(t(.openNewTerminal))
                    Text(newShellSubtitle)
                } icon: { Image(systemName: "plus") }
            }.disabled(!viewModel.access.canOperate)
            if viewModel.canOpenTui {
                Button {
                    let cols = viewModel.localGrid?.cols ?? viewModel.activeSession?.dimensions.cols ?? 120
                    let rows = viewModel.localGrid?.rows ?? viewModel.activeSession?.dimensions.rows ?? 30
                    Task { _ = await viewModel.openTuiSession(cols: cols, rows: rows) }
                } label: {
                    Label {
                        Text(TerminalTuiL10n.openTuiTitle(locale: language))
                        Text(TerminalTuiL10n.openTuiSubtitle(locale: language))
                    } icon: { Image(systemName: "rectangle.and.text.magnifyingglass") }
                }
                .disabled(!viewModel.access.canOperate || viewModel.isOpeningTui)
            }
            Button { restartTarget = viewModel.activeSession } label: {
                Label { Text(t(.restartTerminal)); Text(t(.restartSubtitle)) }
                    icon: { Image(systemName: "arrow.clockwise") }
            }
                .disabled(!viewModel.access.canOperate || viewModel.activeSession == nil || viewModel.isReconnecting)
            Button(role: .destructive, action: requestClose) {
                Label { Text(t(.closeTerminal)); Text(t(.stopsItsShellAndClearsItsHistory)) }
                    icon: { Image(systemName: "xmark") }
            }
                .disabled(!viewModel.canClose)
        } label: { Image(systemName: "terminal") }
        .accessibilityLabel(t(.terminalOptions))
    }

    @ViewBuilder private var content: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: t(.opening), rowCount: 3)
        case .failed(let message):
            GoatErrorStateView(title: t(.unavailable), message: message, onRetry: { Task { await viewModel.loadRoute() } })
        case .loaded:
            if let session = viewModel.activeSession {
                terminal(session)
            } else {
                // RN never shows an empty terminal screen; it leaves (P6G2-01).
                Color.clear.onAppear { viewModel.requestExit() }
            }
        }
    }

    private func terminal(_ session: TerminalSessionItem) -> some View {
        VStack(spacing: 0) {
            if let message = viewModel.bannerMessage {
                Text(message).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(8)
            }
            ZStack(alignment: .topLeading) {
            #if canImport(UIKit) && canImport(GhosttyKit)
            if terminalVisible {
                TerminalGhosttySurface(sessionID: session.sessionID, client: viewModel.client,
                    fontSize: viewModel.textSize, sharedGrid: session.dimensions,
                    readOnly: !viewModel.access.canOperate || viewModel.browseMode,
                    focusRequest: focusRequest,
                    theme: theme,
                    captureRequest: captureRequest,
                    onCapture: receiveCapture,
                    onInput: { text in viewModel.enqueueInput { await viewModel.writeTerminal(text) } },
                    onQueryReply: { viewModel.sendQueryReply($0, forSessionID: session.sessionID) },
                    onResize: { viewModel.measuredGrid($0, forSessionID: session.sessionID) },
                    onFontSizeChange: { viewModel.setTextSize($0) }, onPinchPreview: { pinchedSize = $0 },
                    onError: { viewModel.showOutputError($0) },
                    linkActions: { await linkActions(for: $0) },
                    onLifecycleEvent: { viewModel.applyLiveLifecycleEvent($0, forSessionID: session.sessionID) },
                    onCompositionHandler: { viewModel.flushComposition = $0 })
                    .id(session.sessionID)
            }
            #else
            Text("Terminal rendering is available on iOS.")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            #endif
                if session.status == .reconnecting || viewModel.isReconnecting || viewModel.queuedReconnectInputCount > 0 {
                    let count = viewModel.queuedReconnectInputCount
                    HStack(spacing: 6) {
                        Image(systemName: "arrow.clockwise")
                            .font(.system(size: 12))
                            .foregroundStyle(theme.mutedForegroundColor.color)
                        Text(viewModel.isRestarting ? t(.restarting)
                            : count > 0 ? TerminalL10n.format(.reconnectingQueued, locale: language, Int64(count)) : t(.reconnecting))
                            .font(.system(size: 12))
                            .monospacedDigit()
                            .foregroundStyle(theme.foregroundColor.color)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                    .background(theme.backgroundColor.color, in: Capsule())
                    .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    .padding(.top, 8)
                    .padding(.leading, 12)
                }
            }
            .overlay { if let pinchedSize { TerminalPinchSizeLabel(size: pinchedSize, theme: theme) } }
            .overlay(alignment: .topTrailing) {
                if viewModel.showsFitButton, let grid = viewModel.localGrid {
                    Button {
                        Task { await viewModel.fitTerminal(cols: grid.cols, rows: grid.rows) }
                    } label: {
                        HStack(spacing: 6) {
                            Image(systemName: "rectangle.and.arrow.up.right.and.arrow.down.left")
                                .font(.system(size: 13))
                            Text(TerminalL10n.format(.tapToFit, locale: language, Int64(grid.cols), Int64(grid.rows)))
                                .font(.system(size: 12, weight: .medium))
                                .monospacedDigit()
                        }
                        .foregroundStyle(theme.foregroundColor.color)
                        .padding(.horizontal, 12)
                        .frame(minHeight: 36)
                        .background(theme.backgroundColor.color, in: Capsule())
                        .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .padding(.top, 4)
                    .padding(.trailing, 12)
                }
            }
            if viewModel.browseMode {
                // RN `TerminalOverlayControls.tsx:214-260`: full-width docked bottom bar over terminal surface.
                HStack(spacing: 10) {
                    Image(systemName: "eye")
                        .font(.system(size: 16))
                        .foregroundStyle(theme.mutedForegroundColor.color)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(t(.browseMode))
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(theme.foregroundColor.color)
                            .lineLimit(1)
                        Text(t(.scrollAndInspectWithoutTyping))
                            .font(.system(size: 12))
                            .foregroundStyle(theme.mutedForegroundColor.color)
                            .lineLimit(1)
                    }
                    Spacer(minLength: 8)
                    #if canImport(UIKit) && canImport(GhosttyKit)
                    // RN shows Attach output only over the native surface (TerminalOverlayControls.tsx:245-251).
                    if attachOutput != nil {
                        Button(action: requestCapture) {
                            Text(t(.attachOutput))
                                .font(.system(size: 13, weight: .medium))
                                .foregroundStyle(palette.foreground.color)
                                .padding(.horizontal, 12)
                                .frame(minHeight: 36)
                                .background(palette.groupedCard.color, in: Capsule())
                                .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                    #endif
                    Button {
                        viewModel.browseMode = false
                        focusRequest += 1
                    } label: {
                        Text(t(.type))
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(palette.primaryForeground.color)
                            .padding(.horizontal, 14)
                            .frame(minHeight: 36)
                            .background(palette.primary.color, in: Capsule())
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .frame(minHeight: 56)
                .background(theme.backgroundColor.color)
                .overlay(alignment: .top) {
                    Rectangle().fill(palette.border.color).frame(height: GoatTokens.Layout.borderWidth)
                }
            } else {
                if keyboard.isVisible {
                    TerminalKeyBar(viewModel: viewModel, showCompose: $showCompose, dismissKeyboard: dismissKeyboard)
                } else if showsAttachVisibleOutput || (viewModel.access.canOperate && session.status.isInteractive) {
                    // RN iOS row while the keyboard is down (TerminalOverlayControls.tsx:276-310): Attach visible output
                    // over the native surface, then Compose while the terminal runs and can be operated.
                    HStack(spacing: 16) {
                        if showsAttachVisibleOutput {
                            Button(t(.attachVisibleOutput)) {
                                dismissKeyboard()
                                requestCapture()
                            }
                            .buttonStyle(.plain)
                            .font(.system(size: 13))
                            .foregroundStyle(theme.foregroundColor.color)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        }
                        if viewModel.access.canOperate && session.status.isInteractive {
                            Button { showCompose = true } label: {
                                HStack(spacing: 6) {
                                    Image(systemName: "square.and.pencil")
                                        .font(.system(size: 14))
                                    Text(t(.compose))
                                        .font(.system(size: 13))
                                }
                                .foregroundStyle(theme.foregroundColor.color)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            }
                            .buttonStyle(.plain)
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(.leading, 16)
                    .padding(.trailing, 72)
                    .padding(.vertical, 4)
                }
            }
        }
        .overlay(alignment: .bottomTrailing) {
            // RN's floating 48×48 glass Show keyboard button (TerminalOverlayControls.tsx:356-380).
            if viewModel.access.canOperate && !viewModel.browseMode && !showCompose && !keyboard.isVisible {
                Button { focusRequest += 1 } label: {
                    Image(systemName: "keyboard")
                        .font(.system(size: 20))
                        .foregroundStyle(theme.foregroundColor.color)
                        .frame(width: 48, height: 48)
                }
                .buttonStyle(.plain)
                .terminalGlassCircle(palette: palette)
                .accessibilityLabel(t(.showKeyboard))
                .padding(.trailing, 16)
                .padding(.bottom, 16)
            }
        }
        .task(id: session.sessionID) {
            if session.status == .reconnecting && !viewModel.isTransportReconnecting {
                await viewModel.reconnectActiveSession()
            }
        }
        // A terminal that was starting or reconnecting takes the measured size once it can.
        .onChange(of: viewModel.canSendFit) { _, canSend in
            if canSend { viewModel.scheduleFit() }
        }
        .onChange(of: session.status) { _, status in
            if status == .reconnecting && !viewModel.isTransportReconnecting {
                Task { await viewModel.reconnectActiveSession() }
            }
        }
    }
}
