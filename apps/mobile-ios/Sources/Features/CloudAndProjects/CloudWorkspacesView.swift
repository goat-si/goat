import SwiftUI

// RN: apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:584
// Mounted at apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx:900.
public struct CloudAccountCardView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: CloudWorkspacesViewModel
    let isDisabled: Bool

    public init(viewModel: CloudWorkspacesViewModel, isDisabled: Bool = false) {
        self.viewModel = viewModel
        self.isDisabled = isDisabled
    }

    private var cardSurface: Color { RNWorkspaceSurfaces.cardAlt(for: palette) }
    private var innerSurface: Color {
        RNWorkspaceSurfaces.isDark(palette) ? palette.card.color : palette.groupedCard.color
    }

    public var body: some View {
        // One self-contained card: the host screen (ConnectionsNew) owns the scroll container.
        VStack(alignment: .leading, spacing: 14) {
            header
            stateBody
            if let error = viewModel.account.error, !error.isEmpty {
                errorText(error)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(cardSurface, in: RoundedRectangle(cornerRadius: 26, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 26, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .accessibilityIdentifier("mobile-account-signin-card")
        .task {
            await viewModel.refresh()
        }
        // RN: MobileAccountSignInCard.tsx:193-260
        .task(id: viewModel.approvalPollID) {
            guard let requestID = viewModel.approvalPollID else { return }
            while !Task.isCancelled && viewModel.approvalPollID == requestID {
                await viewModel.pollApprovalOnce()
                guard !Task.isCancelled, viewModel.approvalPollID == requestID else { return }
                do { try await Task.sleep(for: .milliseconds(2500)) } catch { return }
            }
        }
    }

    // RN: MobileAccountSignInCard.tsx:590-616
    private var header: some View {
        HStack(alignment: .center, spacing: 10) {
            Image(systemName: "person.crop.circle")
                .font(.body)
                .foregroundStyle(palette.icon.color)
                .frame(width: 32, height: 32)
                .background(innerSurface, in: Circle())
                .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(cloudAccountHeaderTitle(viewModel.account))
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                Text(cloudAccountSubtitle(viewModel.account))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Text(cloudRoomPillLabel(viewModel.account.roomState))
                .font(.caption.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 10)
                .frame(minHeight: 24)
                .background(innerSurface, in: Capsule())
                .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
        }
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
    }

    @ViewBuilder
    private var stateBody: some View {
        let account = viewModel.account
        if account.status == .awaitingApproval, let pending = account.pendingApproval {
            awaitingApproval(pending)
        } else if account.browserSignIn != .none {
            browserSignIn(account.browserSignIn)
        } else if account.hasAccount {
            signedInBody(account)
        } else {
            signedOutBody(account)
        }
    }

    // RN: MobileAccountSignInCard.tsx:618-635
    private func awaitingApproval(_ pending: CloudPendingApproval) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(CloudAccountCopy.approveOn(machine: pending.machineName))
                .font(.subheadline.weight(.medium))
                .foregroundStyle(palette.foreground.color)
            Text(CloudAccountCopy.matchApprovalCode)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            Text(formatCloudApprovalCode(pending.code))
                .font(.title.monospacedDigit().weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .frame(maxWidth: .infinity)
                .accessibilityIdentifier("mobile-account-sas-code")
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(innerSurface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .accessibilityIdentifier("mobile-account-pending-approval")
    }

    // RN: MobileAccountSignInCard.tsx:636-686
    private func browserSignIn(_ state: CloudBrowserSignInState) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text(state == .paused ? CloudAccountCopy.signInUnfinished : CloudAccountCopy.finishInBrowser)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if state != .paused {
                    ProgressView()
                        .controlSize(.small)
                        .tint(palette.foreground.color)
                        .accessibilityHidden(true)
                }
            }
            if state == .paused {
                Text(CloudAccountCopy.signInUnfinishedBody)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                GoatPrimaryButton(CloudAccountCopy.continueSigningIn, isFullWidth: true) {
                    Task { await viewModel.continueBrowserSignIn() }
                }
                .accessibilityIdentifier("mobile-account-continue-signin")
            }
            HStack(spacing: 8) {
                GoatSecondaryButton(CloudAccountCopy.tryAgain, isFullWidth: true) {
                    Task { await viewModel.startGoogleSignIn() }
                }
                GoatSecondaryButton(CloudAccountCopy.cancel) {
                    Task { await viewModel.cancelBrowserSignIn() }
                }
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(innerSurface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .accessibilityIdentifier("mobile-account-device-code")
    }

    // RN: MobileAccountSignInCard.tsx:688-740
    private func signedInBody(_ account: CloudAccountSnapshot) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if account.machines.isEmpty {
                Text(CloudAccountCopy.emptyMachines)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.bottom, 10)
            } else {
                ForEach(account.machines) { machine in
                    machineRow(machine)
                    Rectangle()
                        .fill(palette.hairlineColor)
                        .frame(height: GoatTokens.Layout.hairlineWidth)
                }
            }
            GoatSecondaryButton(CloudAccountCopy.signOut, isFullWidth: true) {
                Task { await viewModel.signOut() }
            }
            .padding(.top, 12)
            .accessibilityIdentifier("mobile-account-signout")
        }
    }

    private func machineRow(_ machine: CloudAccountMachine) -> some View {
        let enabled = isCloudMachineConnectEnabled(machine, busyNodeID: viewModel.busyNodeID)
        let title = viewModel.busyNodeID == machine.nodeId ? CloudAccountCopy.requesting : CloudAccountCopy.connect
        return HStack(alignment: .center, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(machine.name)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Text(cloudMachineStatusLabel(machine))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            GoatPrimaryButton(title, isDisabled: !enabled) {
                Task { await viewModel.requestMachineApproval(nodeID: machine.nodeId) }
            }
        }
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .padding(.vertical, 8)
        .accessibilityIdentifier("mobile-account-machine-\(machine.nodeId)")
    }

    // RN: MobileAccountSignInCard.tsx:742-781 and MobileAppleSignInButton.ios.tsx:24-30.
    // Apple is the system SIGN_IN button, shown only when the snapshot says this phone supports it.
    private func signedOutBody(_ account: CloudAccountSnapshot) -> some View {
        let signingIn = account.status == .signingIn
        let controlsDisabled = isDisabled || signingIn
        let appleBusy = signingIn && account.browserSignIn == .none && account.supportsAppleSignIn
        let googleTitle = signingIn && !appleBusy ? CloudAccountCopy.openingBrowser : CloudAccountCopy.continueWithGoogle
        return VStack(alignment: .leading, spacing: 10) {
            Button {
                Task { await viewModel.startGoogleSignIn() }
            } label: {
                HStack(spacing: 8) {
                    if signingIn && !appleBusy {
                        ProgressView()
                            .controlSize(.small)
                            .tint(palette.primaryForeground.color)
                    } else {
                        Image(systemName: "globe")
                            .font(.system(size: 16, weight: .medium))
                    }
                    Text(googleTitle)
                        .font(.subheadline.weight(.semibold))
                        .lineLimit(1)
                }
                .foregroundStyle(palette.primaryForeground.color)
                .padding(.horizontal, 16)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.primary.color, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .disabled(controlsDisabled)
            .opacity(controlsDisabled ? 0.6 : 1)
            .accessibilityIdentifier("mobile-account-google-signin")
            Text(CloudAccountCopy.signedOutHelper)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            if account.supportsAppleSignIn {
                Button {
                    Task { await viewModel.startAppleSignIn() }
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "apple.logo")
                            .font(.system(size: 16, weight: .medium))
                        Text("Sign in with Apple")
                            .font(.subheadline.weight(.semibold))
                            .lineLimit(1)
                    }
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 16)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(cardSurface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 16, style: .continuous)
                            .strokeBorder(palette.foreground.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                    .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .disabled(controlsDisabled)
                .opacity(controlsDisabled ? 0.6 : 1)
                .accessibilityLabel("Sign in with Apple")
            }
            if appleBusy {
                Text(CloudAccountCopy.signingInWithApple)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .accessibilityAddTraits(.updatesFrequently)
            }
        }
    }

    private func errorText(_ error: String) -> some View {
        Text(error)
            .font(.footnote)
            .foregroundStyle(palette.danger.color)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityIdentifier("mobile-account-error")
            .accessibilityAddTraits(.updatesFrequently)
    }
}

// RN: apps/mobile/src/features/threads/CloudTaskStatus.tsx:7
// Mounted at apps/mobile/src/features/threads/ThreadDetailScreen.tsx:1919.
public struct CloudRunStatusCardView: View {
    @Environment(\.goatPalette) private var palette
    private let card: CloudRunCard
    private let onRetry: @MainActor () -> Void
    private let onOpen: @MainActor (String) async -> Bool
    @State private var linkFailureVisible = false

    public init(
        card: CloudRunCard,
        onRetry: @escaping @MainActor () -> Void,
        onOpen: @escaping @MainActor (String) async -> Bool
    ) {
        self.card = card
        self.onRetry = onRetry
        self.onOpen = onOpen
    }

    public init(card: CloudRunCard, viewModel: CloudWorkspacesViewModel) {
        self.init(
            card: card,
            onRetry: {
                Task { await viewModel.retry(threadID: card.id) }
            },
            onOpen: { url in
                viewModel.dismissLinkAlert()
                await viewModel.openCloudLink(url)
                return viewModel.linkAlert == nil
            }
        )
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(cloudRunTitleLine(card))
                .font(.body.monospacedDigit())
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.updatesFrequently)
            if let stage = currentStageLine {
                Text(stage)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let message = card.message, !message.isEmpty {
                Text(message)
                    .font(.subheadline)
                    .foregroundStyle(card.phase == .failed ? palette.danger.color : palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier(card.phase == .failed ? "cloud-run-alert" : "cloud-run-message")
            }
            let actions = cloudRunActions(card)
            if !actions.isEmpty {
                // RN CloudTaskStatus.tsx:43-58 lays the actions out as one wrapping row of text links.
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 16) {
                        ForEach(actions) { action in
                            actionButton(action)
                        }
                    }
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(actions) { action in
                            actionButton(action)
                        }
                    }
                }
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 8)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("cloud-task-status")
        .alert(CloudRunCopy.couldNotOpenLink, isPresented: $linkFailureVisible) {
            Button("OK", role: .cancel) {
                linkFailureVisible = false
            }
        } message: {
            Text(CloudRunCopy.couldNotOpenLinkBody)
        }
    }

    // RN: CloudTaskStatus.tsx:19 and :37-39. Only the running stage is shown.
    private var currentStageLine: String? {
        guard let current = card.stages.first(where: { $0.status == .running }) else { return nil }
        if let detail = current.detail, !detail.isEmpty {
            return current.label + " \u{00B7} " + detail
        }
        return current.label
    }

    private func actionButton(_ action: CloudRunAction) -> some View {
        Button {
            switch action.kind {
            case .retry:
                onRetry()
            case .pullRequest, .task:
                guard let url = action.url else { return }
                Task { await openLink(url) }
            }
        } label: {
            Text(action.label)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(action.kind == .retry ? palette.foreground.color : palette.focus.color)
                .lineLimit(1)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(action.label)
        .accessibilityAddTraits(action.kind == .retry ? [] : .isLink)
    }

    private func openLink(_ url: String) async {
        let opened = await onOpen(url)
        if !opened {
            linkFailureVisible = true
        }
    }
}

