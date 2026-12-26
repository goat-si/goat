import SwiftUI

// RN: apps/mobile/src/features/qr-approval/QrApprovalSheet.tsx:493
// Mounted at apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx:993
// after the pairing scan flow. Sheet chrome: apps/mobile/src/components/ui/ModalSheet.tsx:16
// (iOS form sheet, title, Close).
public struct QrApprovalSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: QrApprovalViewModel
    private let onDismiss: () -> Void
    private let onApproved: (QrApprovalKind) -> Void

    public init(
        viewModel: QrApprovalViewModel,
        onDismiss: @escaping () -> Void,
        onApproved: @escaping (QrApprovalKind) -> Void
    ) {
        self.viewModel = viewModel
        self.onDismiss = onDismiss
        self.onApproved = onApproved
    }

    public var body: some View {
        NavigationStack {
            sheetBody
                .modifier(InlineNavigationTitle())
                .toolbar {
                    ToolbarItem(placement: .principal) {
                        Text(sheetTitle)
                            .font(.headline)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                            .accessibilityAddTraits(.isHeader)
                    }
                    closeItem
                }
        }
        .modifier(QRSheetDetents())
        .accessibilityIdentifier("qr-approval-sheet")
        .task {
            guard viewModel.phase == .loading, viewModel.details == nil else { return }
            await viewModel.load()
        }
    }

    private var sheetTitle: String {
        viewModel.request.kind == .meshJoin ? QrApprovalCopy.meshTitle : QrApprovalCopy.webTitle
    }

    @ViewBuilder
    private var sheetBody: some View {
        if case .approved(let kind) = viewModel.phase {
            approvedBody(kind)
        } else {
            List {
                // One inset-grouped section per RN block (QrApprovalSheet.tsx:532-744), no boxes inside rows.
                sheetSection { warning }
                if viewModel.phase == .loading {
                    sheetSection { loadingRow }
                }
                if viewModel.phase != .loading, viewModel.details != nil {
                    sheetSection { details }
                }
                if viewModel.phase != .loading, case .tempWeb = viewModel.details, viewModel.hosts.count > 1 {
                    sheetSection { hostChooser }
                }
                if showsCodeField {
                    sheetSection { codeField }
                }
                if viewModel.needsKeyBinding, let host = selectedHost {
                    sheetSection { bindCard(host) }
                }
                if let error = viewModel.errorMessage, !error.isEmpty {
                    sheetSection { errorText(error) }
                }
                // RN: QrApprovalSheet.tsx:746-779. Decline and Approve are the last block of the same ScrollView.
                Section {
                    TimelineView(.periodic(from: .now, by: 1)) { _ in
                        actionRow
                    }
                    .listRowBackground(Color.clear)
                    .listRowInsets(EdgeInsets(top: 4, leading: 0, bottom: 0, trailing: 0))
                    .listRowSeparator(.hidden)
                }
            }
            .modifier(QRInsetListChrome(palette: palette))
        }
    }

    private func sheetSection<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        Section {
            content()
                .listRowBackground(palette.card.color)
                .listRowInsets(EdgeInsets(top: 14, leading: 16, bottom: 14, trailing: 16))
                .listRowSeparator(.hidden)
        }
    }

    // RN: QrApprovalSheet.tsx:501-528
    private func approvedBody(_ kind: QrApprovalKind) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 10) {
                Image(systemName: "checkmark.circle")
                    .font(.title3)
                    .foregroundStyle(palette.foreground.color)
                    .accessibilityHidden(true)
                Text(kind == .meshJoin ? QrApprovalCopy.meshSuccessTitle : QrApprovalCopy.webSuccessTitle)
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
            }
            Text(kind == .meshJoin ? QrApprovalCopy.meshSuccessBody : QrApprovalCopy.webSuccessBody)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            GoatPrimaryButton(QrApprovalCopy.done, isFullWidth: true) {
                onDismiss()
            }
            .accessibilityLabel(QrApprovalCopy.done)
        }
        .padding(20)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(palette.sheet.color)
    }

    // RN: QrApprovalSheet.tsx:532-549
    private var warning: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Image(systemName: "exclamationmark.shield")
                    .font(.body)
                    .foregroundStyle(palette.danger.color)
                    .accessibilityHidden(true)
                Text(QrApprovalCopy.checkBefore)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.danger.color)
            }
            Text(viewModel.request.kind == .meshJoin ? QrApprovalCopy.meshWarning : QrApprovalCopy.webWarning)
                .font(.footnote)
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    // RN: QrApprovalSheet.tsx:552-558
    private var loadingRow: some View {
        HStack(spacing: 12) {
            ProgressView()
                .controlSize(.regular)
                .tint(palette.foreground.color)
            Text(QrApprovalCopy.verifying)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
    }

    @ViewBuilder
    private var details: some View {
        if viewModel.phase != .loading {
            switch viewModel.details {
            case .meshJoin(let mesh):
                meshDetails(mesh)
            case .tempWeb(let web):
                webDetails(web)
            case nil:
                EmptyView()
            }
        }
    }

    // RN: QrApprovalSheet.tsx:562-583
    private func meshDetails(_ mesh: QrMeshJoinDetails) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(QrApprovalCopy.meshDetailsTitle)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .padding(.bottom, 4)
            metadata(QrApprovalCopy.device, qrMeshDeviceName(mesh.deviceName))
            if !mesh.os.isEmpty {
                metadata(QrApprovalCopy.os, mesh.os)
            }
            if let network = qrNetworkLabel(ip: mesh.observedIp, region: mesh.region) {
                metadata(QrApprovalCopy.network, network, mono: true)
            }
            if let email = mesh.email, !email.isEmpty {
                metadata(QrApprovalCopy.account, email)
            }
            metadata(QrApprovalCopy.fingerprint, mesh.hostFingerprint, mono: true)
            expiryRow
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    // RN: QrApprovalSheet.tsx:586-653
    private func webDetails(_ web: QrTempWebDetails) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 6) {
                Text(QrApprovalCopy.verifiedOrigin)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                Text(web.origin)
                    .font(.subheadline.monospaced().weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 10)
                    .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            }
            Text(QrApprovalCopy.readOnly)
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            VStack(alignment: .leading, spacing: 4) {
                if let browser = web.browserLabel, !browser.isEmpty {
                    metadata(QrApprovalCopy.browser, browser)
                }
                if let network = web.ipRegion, !network.isEmpty {
                    metadata(QrApprovalCopy.network, network, mono: true)
                }
                if let host = selectedHost {
                    metadata(QrApprovalCopy.computer, host.label)
                }
                expiryRow
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    // RN host chips become single-choice rows. QrApprovalSheet.tsx:620-651.
    private var hostChooser: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(QrApprovalCopy.grantAccess)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
            ForEach(viewModel.hosts) { host in
                let selected = viewModel.selectedHostID == host.id
                Button {
                    viewModel.selectHost(host.id)
                } label: {
                    HStack {
                        Text(host.label)
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                        Spacer(minLength: 8)
                        if selected {
                            Image(systemName: "checkmark")
                                .font(.body.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                                .accessibilityHidden(true)
                        }
                    }
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
            }
        }
    }

    // RN: QrApprovalSheet.tsx:656-694. The field starts empty.
    private var codeField: some View {
        let mesh = viewModel.request.kind == .meshJoin
        return VStack(alignment: .leading, spacing: 8) {
            Text(mesh ? QrApprovalCopy.meshCodeLabel : QrApprovalCopy.webCodeLabel)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
            TextField(mesh ? QrApprovalCopy.meshPlaceholder : QrApprovalCopy.webPlaceholder, text: codeBinding)
                .multilineTextAlignment(.center)
                .font(.title2.monospacedDigit().weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .padding(.horizontal, 12)
                .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                )
                .qrNumericCodeField()
                .accessibilityLabel(mesh ? QrApprovalCopy.meshCodeA11y : QrApprovalCopy.webCodeA11y)
            Text(QrApprovalCopy.wrongCodeFootnote)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    // RN: QrApprovalSheet.tsx:697-736
    private func bindCard(_ host: QrApprovalHostOption) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(QrApprovalCopy.bindTitle)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
            Text(
                viewModel.bindPendingOnDesktop
                    ? QrApprovalCopy.bindPending(machine: host.label)
                    : QrApprovalCopy.bindInstructions(machine: host.label)
            )
            .font(.footnote)
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                GoatSecondaryButton(
                    viewModel.isBindingKey ? QrApprovalCopy.requesting : QrApprovalCopy.requestBinding,
                    isFullWidth: true,
                    isDisabled: viewModel.isBindingKey || viewModel.phase == .submitting
                ) {
                    Task { await viewModel.requestKeyBinding() }
                }
                if viewModel.bindPendingOnDesktop {
                    GoatPrimaryButton(QrApprovalCopy.retryApproval, isDisabled: viewModel.phase == .submitting) {
                        approve()
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    // RN: QrApprovalSheet.tsx:739-744
    private func errorText(_ error: String) -> some View {
        Text(error)
            .font(.subheadline)
            .foregroundStyle(palette.danger.color)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityAddTraits(.isStaticText)
    }

    // RN: QrApprovalSheet.tsx:746-779. Equal Decline and Approve, scrolling with the content.
    private var actionRow: some View {
        // Native typography: labels never wrap or truncate. Equal-width side by side when both fit on one line
        // (RN QrApprovalSheet.tsx:747-779), otherwise the same two buttons stack in the same order.
        QrEqualWidthActionLayout(spacing: 12) {
            declineButton
            approveButton
        }
        .lineLimit(1)
    }

    private var declineButton: some View {
        GoatSecondaryButton(QrApprovalCopy.decline, isFullWidth: true, isDisabled: !viewModel.isDeclineEnabled) {
            decline()
        }
        .accessibilityLabel(QrApprovalCopy.decline)
    }

    private var approveButton: some View {
        GoatPrimaryButton(approveTitle, isFullWidth: true, isDisabled: !viewModel.canApprove) {
            approve()
        }
        .accessibilityLabel(approveAccessibility)
    }

    private var approveTitle: String {
        if viewModel.phase == .submitting { return QrApprovalCopy.confirming }
        return viewModel.request.kind == .meshJoin ? QrApprovalCopy.approveMesh : QrApprovalCopy.approveWeb
    }

    private var approveAccessibility: String {
        viewModel.request.kind == .meshJoin ? QrApprovalCopy.approveMesh : QrApprovalCopy.approveWeb
    }

    // RN: QrApprovalSheet.tsx:578-581. TimelineView rereads the view model clock once a second.
    private var expiryRow: some View {
        TimelineView(.periodic(from: .now, by: 1)) { _ in
            metadata(
                QrApprovalCopy.expires,
                QrApprovalCopy.expiryValue(remainingSeconds: viewModel.remainingSeconds),
                mono: true
            )
        }
    }

    private func metadata(_ label: String, _ value: String, mono: Bool = false) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(label)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
            Spacer(minLength: 8)
            Text(value)
                .font(mono ? .subheadline.monospaced() : .subheadline)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.trailing)
                .monospacedDigit()
        }
        .frame(minHeight: 28)
    }

    private var showsCodeField: Bool {
        guard viewModel.phase != .loading else { return false }
        switch (viewModel.request.kind, viewModel.details) {
        case (.meshJoin, .meshJoin), (.tempWeb, .tempWeb):
            return true
        default:
            return false
        }
    }

    private var selectedHost: QrApprovalHostOption? {
        viewModel.hosts.first { $0.id == viewModel.selectedHostID }
    }

    private var codeBinding: Binding<String> {
        Binding(
            get: { viewModel.displayedVerifyCode },
            set: { viewModel.setVerifyCode($0) }
        )
    }

    private var closeItem: some ToolbarContent {
        ToolbarItem(placement: closePlacement) {
            Button(action: closeFromChrome) {
                Image(systemName: "xmark")
                    .font(.body.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            }
            .accessibilityLabel(GoatL10n.sourceText("Close"))
        }
    }

    private var closePlacement: ToolbarItemPlacement {
        #if os(iOS)
        .topBarTrailing
        #else
        .cancellationAction
        #endif
    }

    private func approve() {
        Task {
            await viewModel.approve()
            if case .approved(let kind) = viewModel.phase {
                onApproved(kind)
            }
        }
    }

    private func decline() {
        viewModel.decline()
        onDismiss()
    }

    private func closeFromChrome() {
        if case .approved = viewModel.phase {
            onDismiss()
            return
        }
        if viewModel.isDeclineEnabled {
            viewModel.decline()
        }
        onDismiss()
    }
}

// RN: apps/mobile/src/features/sharing/IncomingShareProvider.tsx:109-117
public extension View {
    func incomingShareImportAlerts(viewModel: IncomingShareInboxViewModel) -> some View {
        modifier(IncomingShareImportAlertsModifier(viewModel: viewModel))
    }
}

private struct IncomingShareImportAlertsModifier: ViewModifier {
    @Bindable var viewModel: IncomingShareInboxViewModel

    func body(content: Content) -> some View {
        content.alert(
            IncomingShareCopy.importTitle,
            isPresented: Binding(
                get: { viewModel.importError != nil },
                set: { presented in
                    if !presented {
                        viewModel.dismissImportError()
                    }
                }
            )
        ) {
            Button(IncomingShareCopy.dismiss, role: .cancel) {
                viewModel.dismissImportError()
            }
            Button(IncomingShareCopy.retry) {
                Task { await viewModel.retryImport() }
            }
        } message: {
            Text(viewModel.importError ?? "")
        }
    }
}

private struct InlineNavigationTitle: ViewModifier {
    func body(content: Content) -> some View {
        #if os(iOS)
        content.navigationBarTitleDisplayMode(.inline)
        #else
        content
        #endif
    }
}

private struct QRSheetDetents: ViewModifier {
    func body(content: Content) -> some View {
        #if os(iOS)
        content
            .presentationDetents([.large])
            .presentationDragIndicator(.visible)
        #else
        content
        #endif
    }
}

private struct QRInsetListChrome: ViewModifier {
    let palette: GoatColorPalette

    func body(content: Content) -> some View {
        #if os(iOS)
        rest(content.listStyle(.insetGrouped))
        #else
        rest(content.listStyle(.inset))
        #endif
    }

    private func rest<V: View>(_ view: V) -> some View {
        view
            .scrollContentBackground(.hidden)
            .background(palette.sheet.color)
            .buttonStyle(.borderless)
            .tint(palette.foreground.color)
    }
}

extension View {
    @ViewBuilder
    fileprivate func qrNumericCodeField() -> some View {
        #if os(iOS)
        self
            .keyboardType(.numberPad)
            .textContentType(.oneTimeCode)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
        #else
        self.autocorrectionDisabled()
        #endif
    }
}
