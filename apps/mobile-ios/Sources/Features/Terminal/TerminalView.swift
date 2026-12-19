import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Pushed terminal screen; RN TerminalHeader.tsx and TerminalOverlayControls.tsx.
public struct TerminalView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(\.threadHeaderLayout) private var headerLayout
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @Bindable public var viewModel: TerminalViewModel
    /// Attaches the lines picked from the captured visible output; nil hides Attach output.
    private let attachOutput: ((TerminalContextSelection) -> Void)?
    @State private var showClose = false
    @State private var showCompose = false
    @State private var keyboardVisible = false
    @State private var focusRequest = 0.0
    @State private var localGrid: TerminalDimensions?
    @State private var terminalVisible = false
    @State private var captureSequence = 0.0
    @State private var captureRequest = 0.0
    @State private var capturedSelection: TerminalContextSelection?
    @State private var showNoVisibleOutput = false

    @Environment(\.colorScheme) private var colorScheme

    /// RN follows the app's appearance (`ThreadTerminalRouteScreen.tsx` `getMobileTerminalTheme`).
    private var theme: TerminalThemeSpec { .make(dark: colorScheme == .dark) }

    public init(viewModel: TerminalViewModel, attachOutput: ((TerminalContextSelection) -> Void)? = nil) {
        self.viewModel = viewModel
        self.attachOutput = attachOutput
    }

    public var body: some View {
        content
            .background(theme.backgroundColor.color.ignoresSafeArea())
            .tint(theme.foregroundColor.color)
            .navigationTitle("Terminal")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            .navigationBarBackButtonHidden(showsBackToChat)
            #endif
            .toolbar {
                ToolbarItem(placement: .navigation) {
                    if showsBackToChat {
                        Button("Back to chat", systemImage: "chevron.left") { leave() }
                    }
                }
                ToolbarItem(placement: .principal) {
                    VStack(spacing: 0) {
                        Text("Terminal").font(.headline).foregroundStyle(theme.foregroundColor.color)
                        if let cwd = viewModel.activeSession?.cwd {
                            Text(cwd).font(.caption).foregroundStyle(theme.mutedForegroundColor.color).lineLimit(1)
                        }
                    }
                }
                ToolbarItemGroup(placement: .primaryAction) {
                    if viewModel.access.canOperate {
                        Button {
                            viewModel.browseMode.toggle()
                            if viewModel.browseMode { keyboardVisible = false }
                        } label: { Image(systemName: viewModel.browseMode ? "keyboard" : "eye") }
                        .accessibilityLabel(viewModel.browseMode ? "Resume typing" : "Browse mode")
                        .tint(palette.foreground.color)
                    }
                    // RN header items take native-stack's `colors.primary`, the primary text ink
                    // (`useMobileNavigationTheme.ts:16`), as the thread header does.
                    options.tint(palette.foreground.color)
                }
            }
            .task(id: ObjectIdentifier(viewModel)) {
                if case .idle = viewModel.loadState { await viewModel.loadRoute() }
            }
            #if canImport(UIKit)
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in
                keyboardVisible = true
            }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in
                keyboardVisible = false
            }
            #endif
            .onAppear { terminalVisible = true }
            .onDisappear { terminalVisible = false }
            .alert(closeCopy.title, isPresented: $showClose) {
                Button("Confirm", role: .destructive) { Task { await viewModel.closeTerminal() } }
                Button("Cancel", role: .cancel) { }
            } message: { Text(closeCopy.message) }
            .alert("Couldn't close terminal", isPresented: $viewModel.closeFailed) {
                Button("OK", role: .cancel) { }
            } message: { Text("Check the connection and try again.") }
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
            .alert("No terminal output", isPresented: $showNoVisibleOutput) {
                Button("OK", role: .cancel) { }
            } message: { Text("There is no visible output to attach.") }
            .onChange(of: viewModel.browseMode) { _, browsing in
                if browsing { keyboardVisible = false }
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
        terminalCloseCopy(labels: [viewModel.activeSession?.metadata.title ?? "Terminal"])
    }

    /// RN TerminalHeader.tsx:63-149: text size, sessions, browse, open and close.
    private var options: some View {
        Menu {
            Section("Text size") {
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
                        Text("\(terminalMenuStatus(session.status)) · \(URL(fileURLWithPath: session.cwd).lastPathComponent)")
                    } icon: {
                        Image(systemName: session.sessionID == viewModel.activeSession?.sessionID ? "checkmark" : "terminal")
                    }
                }.disabled(!viewModel.access.canOperate)
            }
            Button {
                viewModel.browseMode.toggle()
                if viewModel.browseMode { keyboardVisible = false }
            } label: {
                Label { Text(viewModel.browseMode ? "Resume typing" : "Browse mode"); Text("Scroll and inspect without typing") }
                    icon: { Image(systemName: "eye") }
            }
                .disabled(!viewModel.access.canOperate)
            Button { Task { await viewModel.openSession(nextOpenTerminalId(listed: viewModel.sessions.map(\.sessionID), active: viewModel.activeSession?.sessionID)) } } label: {
                Label {
                    Text("Open new terminal")
                    Text("Start another shell in \(viewModel.activeSession.map { URL(fileURLWithPath: $0.cwd).lastPathComponent } ?? "this workspace")")
                } icon: { Image(systemName: "plus") }
            }.disabled(!viewModel.access.canOperate)
            Button(role: .destructive) { showClose = true } label: {
                Label { Text("Close terminal"); Text("Stops its shell and clears its history") }
                    icon: { Image(systemName: "xmark") }
            }
                .disabled(!viewModel.access.canOperate || viewModel.activeSession == nil)
        } label: { Image(systemName: "terminal") }
        .accessibilityLabel("Terminal options")
    }

    @ViewBuilder private var content: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Opening terminal…", rowCount: 3)
        case .failed(let message):
            GoatErrorStateView(title: "Terminal unavailable", message: message, onRetry: { Task { await viewModel.loadRoute() } })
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
                    onResize: { localGrid = $0 }, onError: { viewModel.showOutputError($0) },
                    onCompositionHandler: { viewModel.flushComposition = $0 })
                    .id(session.sessionID)
            }
            #else
            Text("Terminal rendering is available on iOS.")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            #endif
                if session.status == .reconnecting || viewModel.isReconnecting || viewModel.queuedReconnectInputCount > 0 {
                    let count = viewModel.queuedReconnectInputCount
                    Label(count > 0 ? "Reconnecting… (\(count) queued)" : "Reconnecting…", systemImage: "arrow.clockwise")
                        .font(.caption).padding(8).terminalGlass(palette: palette).padding(8)
                }
            }
            .overlay(alignment: .topTrailing) {
                if let grid = localGrid, session.dimensions != grid, viewModel.access.canOperate {
                    Button("Tap to fit (\(grid.cols)×\(grid.rows))") {
                        Task { await viewModel.fitTerminal(cols: grid.cols, rows: grid.rows) }
                    }.padding(8).terminalGlass(palette: palette).padding(8)
                }
            }
            if viewModel.browseMode {
                HStack {
                    Image(systemName: "eye")
                    VStack(alignment: .leading) {
                        Text("Browse mode").font(.subheadline.weight(.semibold))
                        Text("Scroll and inspect without typing").font(.caption).foregroundStyle(theme.mutedForegroundColor.color)
                    }
                    Spacer()
                    #if canImport(UIKit) && canImport(GhosttyKit)
                    // RN shows Attach output only over the native surface (TerminalOverlayControls.tsx:245-251).
                    if attachOutput != nil { Button("Attach output", action: requestCapture) }
                    #endif
                    Button("Type") { viewModel.browseMode = false; focusRequest += 1 }
                }.padding().terminalGlass(palette: palette)
            } else {
                if keyboardVisible {
                    TerminalKeyBar(viewModel: viewModel, showCompose: $showCompose, dismissKeyboard: dismissKeyboard)
                } else if showsAttachVisibleOutput || (viewModel.access.canOperate && session.status.isInteractive) {
                    // RN iOS row while the keyboard is down (TerminalOverlayControls.tsx:276-310): Attach visible output
                    // over the native surface, then Compose while the terminal runs and can be operated.
                    HStack {
                        if showsAttachVisibleOutput {
                            Button("Attach visible output") {
                                dismissKeyboard()
                                requestCapture()
                            }
                            .font(.system(size: 13))
                            .foregroundStyle(theme.foregroundColor.color)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        }
                        if viewModel.access.canOperate && session.status.isInteractive {
                            Button { showCompose = true } label: {
                                Label("Compose", systemImage: "square.and.pencil").font(.system(size: 13))
                            }
                            .foregroundStyle(theme.foregroundColor.color)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        }
                        Spacer()
                    }.padding(.horizontal, 12)
                }
            }
        }
        .overlay(alignment: .bottomTrailing) {
            // RN's floating glass Show keyboard button (TerminalOverlayControls.tsx:356-372).
            if viewModel.access.canOperate && !viewModel.browseMode && !showCompose && !keyboardVisible {
                Button { focusRequest += 1 } label: {
                    Image(systemName: "keyboard").font(.system(size: 20))
                        .frame(width: 56, height: 56)
                }
                .foregroundStyle(theme.foregroundColor.color)
                .terminalGlass(palette: palette)
                .accessibilityLabel("Show keyboard")
                .padding(.trailing, 16).padding(.bottom, 16)
            }
        }
        .task(id: session.sessionID) {
            if session.status == .reconnecting { await viewModel.reconnectActiveSession() }
        }
        .onChange(of: session.status) { _, status in
            if status == .reconnecting { Task { await viewModel.reconnectActiveSession() } }
            // RN `onExit: exitNavigation.exited` (ThreadTerminalRouteScreen.tsx:276).
            if status == .exited { Task { await viewModel.activeSessionExited() } }
        }
    }
}
