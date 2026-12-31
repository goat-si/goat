import SwiftUI
#if canImport(UIKit) && !os(macOS)
import UIKit
#endif

/// Settings › Add Environment, and the Pair / Connections form sheets (RN ConnectionsNewRouteScreen.tsx:811-999).
/// Camera scan first, Paste pairing link, then the collapsed Advanced section. The title follows what the
/// pairing is for (Pair a computer, Change machine, Pair another computer, Add route).
public struct AddEnvironmentView: View {
    public enum Presentation: Sendable, Equatable {
        /// Pushed card under the Settings stack (SettingsEnvironmentNew).
        case card
        /// Form sheet with a grabber, detents 0.72 and full (ConnectionsNew, Pair; Stack.tsx:1084-1107).
        case formSheet
    }

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @Environment(\.dynamicTypeSize) private var textSize
    @Bindable var viewModel: PairingViewModel
    let presentation: Presentation
    private static let contentTop: CGFloat = 8
    private static let pageAnchor = "pairing-top"
    @State private var showsLeaveConfirm = false
    @State private var room = PairingGuideFace.Room()

    public init(viewModel: PairingViewModel, presentation: Presentation = .card) {
        self.viewModel = viewModel
        self.presentation = presentation
    }

    public var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(spacing: 0) {
                    if let face { PairingGuideFace(viewModel: viewModel, size: face) }
                    AddEnvironmentContent(viewModel: viewModel, onOpenSettings: openSettings, hasFace: face != nil) { card in
                        let isDecided = viewModel.isFirstConnection
                        decide { $0.measure(.init(end: card.end + Self.contentTop, width: card.width, text: card.text), isDecided: isDecided) }
                    }
                    .padding(.horizontal, 16)
                    .padding(.top, Self.contentTop)
                    .padding(.bottom, 36)
                }
                .id(Self.pageAnchor)
            }
            .background {
                // The keyboard covers the page and does not make it smaller, so it does not send the face away.
                Color.clear
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                        decide { $0.screen = height }
                    }
                    .ignoresSafeArea(.keyboard)
            }
            .scrollDismissesKeyboard(.interactively)
            .onChange(of: room) { old, new in
                // The page kept its place in the old layout, which can put the face under the top bar.
                guard viewModel.isFirstConnection, old.place != new.place || old.face != new.face, face != nil, !viewModel.isTyping else { return }
                proxy.scrollTo(Self.pageAnchor, anchor: .top)
            }
            .onChange(of: viewModel.scrollRequest) { _, request in
                guard let request else { return }
                switch request.target {
                case .pairingCard:
                    dismissKeyboard()
                    withAnimation { proxy.scrollTo(Self.pageAnchor, anchor: .top) }
                case .manualInput:
                    withAnimation { proxy.scrollTo(AddEnvironmentContent.manualAnchor, anchor: .bottom) }
                }
            }
        }
        .background((presentation == .formSheet ? palette.sheet.color : palette.screen.color).ignoresSafeArea())
        .navigationTitle(viewModel.title)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        .navigationBarBackButtonHidden(viewModel.penPairingActive && presentation == .card)
        #endif
        .toolbar { toolbarContent }
        .interactiveDismissDisabled(viewModel.penPairingActive)
        .modifier(AddEnvironmentAlerts(viewModel: viewModel, showsLeaveConfirm: $showsLeaveConfirm, onOpenSettings: openSettings, onLeave: { dismiss() }))
        .sensoryFeedback(trigger: viewModel.feedback.count) { _, _ in
            viewModel.feedback.event == .success ? .success : .error
        }
        .task {
            let pairingModel = viewModel
            pairingModel.accountCard?.onMachineConnected = { [weak pairingModel] in
                await pairingModel?.refreshPairedMachines()
            }
            if pairingModel.pairingReady { pairingModel.noteFirstConnection() } else { await pairingModel.load() }
        }
        .onReceive(
            NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange)
                .debounce(for: .milliseconds(150), scheduler: DispatchQueue.main)
        ) { _ in
            guard viewModel.pairingReady else { return }
            Task { await viewModel.refreshPairedMachines() }
        }
        .onDisappear {
            // 12C's approval sheet covers this screen without ending the pairing attempt.
            if !viewModel.approvalSheetOpen { viewModel.teardown() }
        }
        .sheet(
            isPresented: Binding(
                get: { viewModel.activeApprovalViewModel != nil },
                set: { presented in
                    if !presented { viewModel.approvalSheetClosed() }
                }
            )
        ) {
            if let approvalViewModel = viewModel.activeApprovalViewModel {
                QrApprovalSheetView(
                    viewModel: approvalViewModel,
                    onDismiss: { viewModel.approvalSheetClosed() },
                    onApproved: { kind in viewModel.approvalDidComplete(kind: kind) }
                )
            }
        }
        .presentationDetents(presentation == .formSheet ? [.fraction(0.72), .large] : [.large])
        .presentationDragIndicator(presentation == .formSheet ? .visible : .hidden)
    }

    @ToolbarContentBuilder
    private var toolbarContent: some ToolbarContent {
        // Mid-attempt the card's Back and the sheet's Close ask "Cancel pairing?", as RN's leave guard does for every pairing route.
        if let control = Self.leaveControl(presentation: presentation, penPairingActive: viewModel.penPairingActive) {
            let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            let backLabel = GoatL10n.string(.actionBack, locale: effectiveLocale)
            let closeLabel = GoatL10n.string(.actionClose, locale: effectiveLocale)
            ToolbarItem(placement: .cancellationAction) {
                Button { if viewModel.penPairingActive { showsLeaveConfirm = true } else { dismiss() } } label: {
                    Image(systemName: control == .back ? "chevron.backward" : "xmark").foregroundStyle(palette.icon.color)
                }
                .accessibilityLabel(control == .back ? backLabel : closeLabel)
            }
        }
        if viewModel.showsHeaderSubmit {
            ToolbarItem(placement: .confirmationAction) {
                Button {
                    Task { await viewModel.submitPenLink() }
                } label: {
                    Image(systemName: "checkmark").foregroundStyle(palette.icon.color)
                }
                .disabled(viewModel.headerSubmitDisabled)
                .accessibilityLabel(viewModel.title)
            }
        }
    }

    /// Nil leaves the face out. Large text hides it at once, before the cards have their new places. The card of a link that
    /// opened the page needs the room until the person answers it.
    private var face: CGFloat? {
        viewModel.isFirstConnection && viewModel.incomingLink == nil && !textSize.isAccessibilitySize ? room.face : nil
    }

    /// Not in the callback that measured: SwiftUI can leave a change made there until the next frame, and a page at rest has none.
    private func decide(_ change: @escaping (inout PairingGuideFace.Room) -> Void) {
        Task {
            var next = room
            change(&next)
            if next != room { room = next }
        }
    }

    private func openSettings() {
        #if canImport(UIKit) && !os(macOS)
        if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
        #endif
    }

    /// RN `Keyboard.dismiss()` at the start of `revealPairingCardAtTop`.
    private func dismissKeyboard() {
        #if canImport(UIKit) && !os(macOS)
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        #endif
    }
}

/// The screen's sections in RN order. Split from the container so headless renders can draw it without a scroll view.
struct AddEnvironmentContent: View {
    static let manualAnchor = "pairing-advanced"
    nonisolated static let ways = "pairing-ways"
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: PairingViewModel
    let onOpenSettings: () -> Void
    var hasFace = false
    /// Where the scan card is below the first way to sign in.
    var onScanCard: (PairingGuideFace.Place) -> Void = { _ in }

    var body: some View {
        VStack(alignment: .leading, spacing: 26) {
            IncomingPenLinkCard(viewModel: viewModel)
            PairingViewCard(viewModel: viewModel, onOpenSettings: onOpenSettings, hasFace: hasFace)
            VStack(alignment: .leading, spacing: 26) {
                if showsIntroduction {
                    hint(DemoModeText.whatGoatDoes.string(GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                }
                if let accountCard = viewModel.accountCard {
                    CloudAccountCardView(viewModel: accountCard, isDisabled: viewModel.accountCardDisabled)
                }
                VStack(alignment: .leading, spacing: 8) {
                    hint(PairingCopy.aiProviderNote(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    PairingScanCard(viewModel: viewModel, onOpenSettings: onOpenSettings, onPlace: onScanCard)
                    hint(viewModel.scanHint)
                    if viewModel.cameraAvailable {
                        hint(PairingCopy.cameraOnlyOnTap)
                    }
                    hint(PairingCopy.tailscaleNote)
                    if viewModel.showsNoAccountNote {
                        hint(PairingCopy.noAccountNote)
                    }
                }
            }
            .coordinateSpace(.named(Self.ways))
            PairingNotificationCard(viewModel: viewModel, onOpenSettings: onOpenSettings)
            PairedMachinesSection(viewModel: viewModel)
            if let error = viewModel.errorMessage {
                Text(error)
                    .font(.subheadline)
                    .foregroundStyle(palette.danger.color)
                    .padding(.horizontal, 16)
            }
            PairingManualSection(viewModel: viewModel)
                .id(Self.manualAnchor)
            if viewModel.isFirstConnection, viewModel.incomingLink == nil, !viewModel.penPairingActive {
                FirstLaunchOptions { DemoModeController.shared.enter() }
            }
        }
    }

    /// Also while the page still loads for a first computer, so the room for the face is measured with this line.
    private var showsIntroduction: Bool {
        viewModel.isFirstConnection || !viewModel.pairingReady && viewModel.route.intent == .hub && viewModel.machines.isEmpty
    }

    private func hint(_ text: String) -> some View {
        Text(text)
            .font(.subheadline)
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 16)
    }
}

/// Camera access, Change machine removal and leave-while-pairing confirmations.
struct AddEnvironmentAlerts: ViewModifier {
    @Environment(\.locale) private var locale
    @Bindable var viewModel: PairingViewModel
    @Binding var showsLeaveConfirm: Bool
    let onOpenSettings: () -> Void
    let onLeave: () -> Void

    func body(content: Content) -> some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        content
            .alert(PairingCopy.cameraAlertTitle, isPresented: $viewModel.showsCameraAccessAlert) {
                Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {}
                Button(GoatL10n.string(.paletteOpenSettings, locale: effectiveLocale), action: onOpenSettings)
            } message: {
                Text(PairingCopy.cameraAlertMessage)
            }
            .alert(
                viewModel.hubRemovalPrompt?.title ?? "",
                isPresented: Binding(
                    get: { viewModel.hubRemovalPrompt != nil },
                    // The buttons answer; closing the alert itself never records a choice.
                    set: { _ in }
                ),
                presenting: viewModel.hubRemovalPrompt
            ) { prompt in
                Button(prompt.keepTitle, role: .cancel) { viewModel.answerHubRemoval(remove: false) }
                Button(HubRemovalPrompt.removeTitle, role: .destructive) { viewModel.answerHubRemoval(remove: true) }
            } message: { prompt in
                Text(prompt.message)
            }
            .alert(
                viewModel.replacePrompt.map(CheckedMachineReplacementCopy.title) ?? "",
                isPresented: Binding(get: { viewModel.replacePrompt != nil }, set: { _ in }),
                presenting: viewModel.replacePrompt
            ) { _ in
                Button(CheckedMachineReplacementCopy.keep, role: .cancel) { viewModel.answerReplacement(replace: false) }
                Button(CheckedMachineReplacementCopy.replace, role: .destructive) { viewModel.answerReplacement(replace: true) }
            } message: { prompt in
                Text(CheckedMachineReplacementCopy.message(prompt))
            }
            .alert(viewModel.leaveConfirmation?.title ?? GoatL10n.sourceText("Cancel pairing?", locale: effectiveLocale), isPresented: $showsLeaveConfirm) {
                Button(GoatL10n.sourceText("Keep waiting", locale: effectiveLocale), role: .cancel) {}
                Button(GoatL10n.string(.pairingCancel, locale: effectiveLocale), role: .destructive) {
                    viewModel.penCancel()
                    onLeave()
                }
            } message: {
                Text(viewModel.leaveConfirmation?.message ?? "")
            }
    }
}
