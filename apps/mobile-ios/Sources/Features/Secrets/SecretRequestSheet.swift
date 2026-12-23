import SwiftUI

/// Stage two: what GOAT checked, what the agent says, and the form. The two are never mixed.
struct SecretRequestSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable var viewModel: ThreadDetailViewModel
    let card: ThreadSecretRequestCard
    @Bindable var flow: SecretRequestFlow
    let onTakeOver: (() -> Void)?
    @State private var savesToVault = false
    @State private var isSasPresented = false
    @State private var sas = DirectSasVerificationState.unavailable

    private var kind: SecretFieldKind { card.fieldKind }
    private var machine: String { viewModel.secretMachineName(card.decisionID) }
    private var routeKey: String { viewModel.secretRouteKey(card.decisionID) }
    private var route: SecretRouteState { SecretRouteStore.shared.state(routeKey) ?? .checking }
    private var isLocked: Bool { route.locksInput || !card.canRespond }
    private var form: Binding<SecretRequestForm> {
        Binding(
            get: { SecretRequestDraftStore.shared.form(scope: viewModel.draftKey, requestID: card.decisionID) },
            set: { SecretRequestDraftStore.shared.setForm($0, scope: viewModel.draftKey, requestID: card.decisionID) }
        )
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    checkedSection
                    agentSection
                    RemoteVaultLocationBanner(client: viewModel.client, threadID: viewModel.actionThreadID, card: card, machine: machine)
                    if let vault = card.vault { SecretPreviewFrame(details: vault, origin: card.siteOrigin) }
                    if let skip = card.vault?.skip { note(SecretVaultL10n.skip(skip, machine: machine)) }
                    choicesSection
                    fieldsSection
                    if card.delivery?.lowercased() == "file" {
                        note(SecretVaultL10n.receipt(.fileReadable(ttlSeconds: viewModel.fileTtl(card))))
                    }
                }
                .padding(20)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(palette.sheet.color.ignoresSafeArea())
            .safeAreaInset(edge: .bottom, spacing: 0) { footer }
            .navigationTitle(SecretVaultL10n.pick("비밀 정보 요청", "Secret request"))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(SecretVaultL10n.pick("닫기", "Close")) { dismiss() }.tint(palette.foreground.color)
                }
            }
        }
        .secretPrivacyCover()
        .presentationDragIndicator(.visible)
        .interactiveDismissDisabled(flow.isSending)
        .sheet(isPresented: $isSasPresented) { DirectHostSasPinSheet(machine: machine, state: $sas).presentationDetents([.medium]) }
    }

    // MARK: Sections

    private var checkedSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            heading(SecretVaultL10n.pick("GOAT가 확인한 정보", "Checked by GOAT"))
            VStack(alignment: .leading, spacing: 12) {
                fact(SecretVaultL10n.pick("종류", "Type"), kindName)
                if let origin = card.siteOrigin { fact(SecretVaultL10n.pick("사이트", "Site"), origin, isCode: true) }
                fact(SecretVaultL10n.pick("기기", "Machine"), machine)
                Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
                SecretRouteRow(
                    state: route, machine: machine, onRetry: { Task { await viewModel.checkSecretRoute(card) } },
                    onTrustHub: { SecretRouteStore.shared.trustHub(routeKey) }
                )
                if route.tier == .directUnpinnedSas {
                    SecretTextButton(title: SecretVaultL10n.pick("6자리 번호 확인", "Check the 6 digits")) { isSasPresented = true }
                }
            }
            .padding(16)
            .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(palette.card.color))
            .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
        }
    }

    private var agentSection: some View {
        VStack(alignment: .leading, spacing: 6) {
            heading(SecretVaultL10n.pick("에이전트가 쓴 설명 · 확인되지 않음", "Written by the agent · not checked"))
            Text(card.label).goatScaledFont(size: 16, weight: .semibold).foregroundStyle(palette.foreground.color)
            if !card.reason.isEmpty { note(card.reason) }
        }
    }

    @ViewBuilder private var choicesSection: some View {
        let choices = card.vault?.choices ?? []
        let ready = viewModel.secretStore.readySecrets(in: viewModel.draftKey, requestID: card.decisionID, kind: kind)
        if !choices.isEmpty || !ready.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                heading(SecretVaultL10n.pick("저장된 항목", "Saved"))
                ForEach(choices) { choice in
                    row(symbol: "key", title: choice.name, subtitle: [choice.username, choice.origin].compactMap { $0 }.joined(separator: " · ")) {
                        let seen = route
                        Task { if await flow.send(choice, seen: seen) { dismiss() } }
                    }
                }
                ForEach(ready) { item in
                    row(symbol: "iphone", title: SecretVaultL10n.pick("이 폰의 \(item.name) 사용", "Use \(item.name) from this phone"),
                        subtitle: SecretVaultL10n.pick("입력칸만 채워요. 보내기는 직접 눌러 주세요.", "Fills the field. You still tap Send once.")) {
                        guard !isLocked, viewModel.openSecretRequestIDs.contains(card.decisionID),
                              let value = viewModel.secretStore.readyValue(item.id) else { return }
                        form.wrappedValue.value = value
                        form.wrappedValue.readyID = item.id
                    }
                }
            }
        }
    }

    @ViewBuilder private var fieldsSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            heading(kind == .code ? SecretVaultL10n.pick("코드 입력", "Enter the code") : SecretVaultL10n.pick("이번 한 번만 입력", "Enter once"))
            SecretRequestFields(kind: kind, placeholder: card.placeholder, form: form)
                .disabled(isLocked || flow.isSending)
                .opacity(isLocked ? 0.5 : 1)
            if route.allowsPhoneVaultSave, kind == .value {
                Toggle(isOn: $savesToVault) {
                    Text(SecretVaultL10n.pick("\(machine) 금고에도 저장", "Also save to \(machine) Vault"))
                        .goatScaledFont(size: 15)
                        .foregroundStyle(palette.foreground.color)
                }
                .tint(palette.primary.color)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            }
        }
    }

    private var footer: some View {
        VStack(spacing: 10) {
            if let notice = flow.notice {
                Text(SecretVaultL10n.notice(notice))
                    .goatScaledFont(size: 13)
                    .foregroundStyle(palette.danger.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 8) {
                SecretPillButton(title: SecretVaultL10n.pick("거절", "Decline"), isDisabled: flow.isSending || !card.canRespond) {
                    Task { if await flow.decline() { dismiss() } }
                }
                if let onTakeOver {
                    SecretPillButton(title: SecretVaultL10n.pick("직접 조작", "Take over"), isDisabled: flow.isSending, action: onTakeOver)
                }
                SecretPillButton(title: sendTitle, isPrimary: true, isDisabled: isLocked || flow.isSending || !form.wrappedValue.isComplete(kind), fillsWidth: true, action: send)
            }
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .background(palette.card.color.ignoresSafeArea())
        .overlay(alignment: .top) { Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth) }
    }

    private var sendTitle: String {
        if flow.isSending { return SecretVaultL10n.pick("보내는 중", "Sending") }
        return savesToVault && route.allowsPhoneVaultSave ? SecretVaultL10n.pick("저장하고 보내기", "Save and send") : SecretVaultL10n.pick("한 번 보내기", "Send once")
    }

    private func send() {
        let submission = form.wrappedValue.submission(kind)
        // After a failed save, the next tap sends without saving only if the person turned the toggle off.
        let name = savesToVault ? SecretRequestForm.vaultName(for: card.label) : nil
        let seen = route
        Task {
            if await flow.send(submission, saveAs: name, seen: seen) { dismiss() }
            else if flow.notice == .saveRefused { savesToVault = false }
            else if case .savedEarlierValue = flow.notice { savesToVault = false }
        }
    }

    // MARK: Pieces

    private var kindName: String {
        switch kind {
        case .value: SecretVaultL10n.pick("키 또는 비밀 값", "Key or secret value")
        case .login: SecretVaultL10n.pick("로그인", "Sign-in")
        case .code: SecretVaultL10n.pick("일회용 코드", "One-time code")
        case .card: SecretVaultL10n.pick("결제 카드", "Payment card")
        }
    }

    private func heading(_ text: String) -> some View {
        Text(text).goatScaledFont(size: 13, weight: .medium).foregroundStyle(palette.foregroundMuted.color).accessibilityAddTraits(.isHeader)
    }

    private func note(_ text: String) -> some View {
        Text(text).goatScaledFont(size: 14).foregroundStyle(palette.foregroundMuted.color).fixedSize(horizontal: false, vertical: true)
    }

    private func fact(_ name: String, _ value: String, isCode: Bool = false) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(name).goatScaledFont(size: 13).foregroundStyle(palette.foregroundMuted.color)
            Spacer(minLength: 8)
            Text(value)
                .goatScaledFont(size: 14, weight: .medium, design: isCode ? .monospaced : .default)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.trailing)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }

    private func row(symbol: String, title: String, subtitle: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 12) {
                Image(systemName: symbol).font(.system(size: 15, weight: .medium)).frame(width: 20).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).goatScaledFont(size: 15, weight: .medium).lineLimit(1).truncationMode(.middle)
                    if !subtitle.isEmpty {
                        Text(subtitle).goatScaledFont(size: 12).foregroundStyle(palette.foregroundMuted.color).lineLimit(2)
                    }
                }
                Spacer(minLength: 0)
            }
            .foregroundStyle(palette.foreground.color)
            .padding(.horizontal, 14)
            .frame(maxWidth: .infinity, minHeight: 52)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(palette.card.color))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(isLocked || flow.isSending)
        .opacity(isLocked ? 0.5 : 1)
    }
}
