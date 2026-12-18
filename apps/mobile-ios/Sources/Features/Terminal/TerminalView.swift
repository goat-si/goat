import SwiftUI

public struct TerminalView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable public var viewModel: TerminalViewModel

    public init(viewModel: TerminalViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                contentBody
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle("Terminal")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                        .foregroundStyle(palette.foreground.color)
                }
                if viewModel.activeSession != nil {
                    ToolbarItemGroup(placement: .primaryAction) {
                        Button {
                            Task { await viewModel.clearScrollback() }
                        } label: {
                            Image(systemName: "eraser")
                                .foregroundStyle(palette.icon.color)
                        }
                        .accessibilityLabel("Clear scrollback")

                        Button {
                            viewModel.requestKillActiveSession()
                        } label: {
                            Image(systemName: "xmark.octagon")
                                .foregroundStyle(palette.danger.color)
                        }
                        .accessibilityLabel("Kill terminal session")
                    }
                }
            }
            .confirmationDialog(
                "Kill terminal session?",
                isPresented: Binding(
                    get: { viewModel.pendingKillSessionID != nil },
                    set: { if !$0 { viewModel.cancelKillSession() } }
                ),
                titleVisibility: .visible
            ) {
                Button("Kill Session", role: .destructive) {
                    Task { await viewModel.confirmKillSession() }
                }
                Button("Cancel", role: .cancel) {
                    viewModel.cancelKillSession()
                }
            } message: {
                Text("Closes the remote PTY session and discards its active scrollback.")
            }
        }
        .task(id: ObjectIdentifier(viewModel)) {
            if case .idle = viewModel.loadState {
                await viewModel.load()
            }
        }
    }

    @ViewBuilder
    private var contentBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Connecting terminal sessions", rowCount: 3)
        case .failed(let message):
            GoatErrorStateView(
                title: "Terminal unavailable",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded:
            if viewModel.sessions.isEmpty {
                GoatEmptyStateView(
                    symbolName: "terminal",
                    title: "No active terminal sessions",
                    subtitle: "Start a remote shell session on the active GOAT host.",
                    actionTitle: "New session",
                    onAction: { Task { await viewModel.createSession() } }
                )
            } else {
                TerminalSessionTabsBar(
                    sessions: viewModel.sessions,
                    activeSessionID: viewModel.activeSession?.sessionID,
                    onSelect: { id in Task { await viewModel.selectSession(id) } },
                    onCreate: { Task { await viewModel.createSession() } }
                )

                Divider().overlay(palette.border.color)

                VStack(spacing: 10) {
                    if viewModel.showsDisconnectedBanner, let session = viewModel.activeSession {
                        disconnectedBanner(for: session)
                    }
                    if let message = viewModel.bannerMessage {
                        Text(message)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    if let session = viewModel.activeSession {
                        TerminalViewportView(session: session)
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                    TerminalQuickKeysBar(
                        isDisabled: !(viewModel.activeSession?.status.isInteractive ?? false) || viewModel.isSendingInput
                    ) { key in
                        Task { await viewModel.sendQuickKey(key) }
                    }
                    commandInputBar
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
        }
    }

    private func disconnectedBanner(for session: TerminalSessionItem) -> some View {
        HStack(spacing: 10) {
            Image(systemName: "wifi.slash")
                .foregroundStyle(palette.warning.color)
            VStack(alignment: .leading, spacing: 2) {
                Text("Session \(session.status.label.lowercased())")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Text("Cursor epoch \(session.cursor.epoch) · byte \(session.cursor.byteOffset)")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            Spacer()
            GoatPrimaryButton(
                viewModel.isReconnecting ? "Reconnecting…" : "Reconnect",
                isDisabled: viewModel.isReconnecting
            ) {
                Task { await viewModel.reconnectActiveSession() }
            }
        }
        .padding(12)
        .goatCardStyle(palette)
    }

    private var commandInputBar: some View {
        let isInteractive = viewModel.activeSession?.status.isInteractive ?? false
        return HStack(spacing: 8) {
            TextField("Run shell command…", text: $viewModel.commandInput)
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.foreground.color)
                .textFieldStyle(.plain)
                .disabled(!isInteractive)
                .onSubmit {
                    Task { await viewModel.submitCommand() }
                }
                .padding(.horizontal, 12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: 1)
                )

            GoatPrimaryButton(
                "Run",
                systemImage: "return",
                isDisabled: !isInteractive || viewModel.commandInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || viewModel.isSendingInput
            ) {
                Task { await viewModel.submitCommand() }
            }
        }
    }
}
