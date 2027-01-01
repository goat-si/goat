import SwiftUI

/// Stage two: what GOAT checked, what the agent says, and the form. The two are never mixed.
struct SecretRequestSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var typeSize
    @Bindable var viewModel: ThreadDetailViewModel
    let card: ThreadSecretRequestCard
    @Bindable var flow: SecretRequestFlow
    let onTakeOver: (() -> Void)?
    /// Opens the scanner for a machine, or for a new one. Nil when this screen cannot.
    var onScan: ((String?) -> Void)?
    var onAccounts: (() -> Void)?
    @State private var savesToVault = false
    @State private var step: SecretConnectionStep?
    @State private var accounts = SecretReferenceAccounts.loading

    private var kind: SecretFieldKind { card.fieldKind }
    private var machine: String { viewModel.secretMachineName(card.decisionID) }
    private var routeKey: String { viewModel.secretRouteKey(card.decisionID) }
    private var route: SecretRouteState { SecretRouteStore.shared.state(routeKey) ?? .checking }
    private var isLocked: Bool { route.locksInput || !card.canRespond || SecretSaveLedger.shared.wasSealedSent(routeKey) }
    private var vault: SecretVaultDetails? { SecretRouteStore.shared.details(routeKey, of: card.vault) }
    /// A typed op:// reference. On a sealed route it is refused instead.
    private var isReference: Bool { (kind == .value || kind == .code) && OnePasswordReference.isValid(form.wrappedValue.value) }
    private var savedCards: [VaultChoiceItem] { SecretRouteStore.shared.cards(routeKey).items }
    private var pickedCard: VaultChoiceItem? { form.wrappedValue.savedCard.flatMap { savedCards.contains($0) ? $0 : nil } }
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
                    if let vault { SecretPreviewFrame(details: vault, origin: card.siteOrigin) }
                    // The list of cards or the note below it says it already.
                    if !route.isSealed, let skip = vault?.skip, skip != .accountChoice || SecretRouteStore.shared.cards(routeKey) == SavedCards() { note(SecretVaultL10n.skip(skip, machine: machine)) }
                    choicesSection
                    cardsSection
                    fieldsSection
                    if card.delivery?.lowercased() == "file" {
                        note(SecretVaultL10n.receipt(.fileReadable(ttlSeconds: viewModel.fileTtl(card))))
                    }
                }
                .padding(20)
                if stacks { footer }
            }
            .scrollDismissesKeyboard(.interactively)
            .modifier(ShowsSecretNotice(notice: stacks ? flow.notice : nil))
            .background(palette.sheet.color.ignoresSafeArea())
            .safeAreaInset(edge: .bottom, spacing: 0) { if !stacks { footer } }
            .navigationTitle(SecretVaultL10n.pick("비밀 정보 요청", "Secret request"))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(SecretVaultL10n.pick("닫기", "Close")) {
                        // At once. The sheet is on screen for a moment longer, and a check in flight could still send.
                        flow.close()
                        dismiss()
                    }.tint(palette.foreground.color)
                }
            }
        }
        .secretPrivacyCover()
        .presentationDragIndicator(.visible)
        .interactiveDismissDisabled(flow.isSending)
        // A machine may have been checked since the last look, for example by a scan.
        .task { if route.locksInput { await viewModel.checkSecretRoute(card) } }
        .onChange(of: savedCards, initial: true) {
            guard form.wrappedValue.savedCard != nil, pickedCard == nil else { return }
            form.wrappedValue.pickCard(nil)
            // The list also ends with a request that was answered.
            if flow.notice == nil, !flow.isSending, viewModel.openSecretRequestIDs.contains(card.decisionID) { flow.notice = .cardGone }
        }
        .task(id: isReference && !route.isSealed) { if isReference, !route.isSealed { accounts = await viewModel.secretReferenceAccounts() } }
        .sheet(item: $step) { step in
            switch step {
            case .check(let model): DirectHostSasPinSheet(model: model, onChecked: recheck, onScan: scan(checkedID))
            case .setUp(let model): SealingSetupSheet(model: model, onRecheck: recheck, onPairAgain: scan(model.hubID))
            }
        }
    }

    // MARK: Private sending

    /// The machine that the open check is about.
    private var checkedID: String? {
        if case .checkCode(let id)? = SecretRouteStore.shared.way(routeKey) { return id }
        return nil
    }

    private func scan(_ environmentID: String?) -> (() -> Void)? { onScan.map { open in { open(environmentID) } } }

    private func recheck() { Task { await viewModel.checkSecretRoute(card) } }

    /// Without a scanner to open, that way is not offered.
    private var way: SecretPrivateWay? {
        let way = SecretRouteStore.shared.way(routeKey)
        if case .scan? = way, onScan == nil { return nil }
        return way
    }

    private func follow(_ way: SecretPrivateWay) {
        switch way {
        case .scan(let environmentID): onScan?(environmentID)
        case .checkCode(let environmentID): step = viewModel.machineCheck(environmentID, machine: machine).map(SecretConnectionStep.check)
        case .setUp(let hubID):
            var hub: String?
            if case .hubUnconfirmed(let name, _, _) = route { hub = name }
            step = viewModel.sealingSetup(hubID: hubID, hub: hub).map(SecretConnectionStep.setUp)
        }
    }

    // MARK: Sections

    private var checkedSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            heading(SecretVaultL10n.pick("GOAT가 확인한 정보", "Checked by GOAT"))
            VStack(alignment: .leading, spacing: 12) {
                fact(SecretVaultL10n.pick("종류", "Type", context: "kind"), kindName)
                if let origin = card.siteOrigin { fact(SecretVaultL10n.pick("사이트", "Site"), origin, isCode: true) }
                fact(SecretVaultL10n.pick("기기", "Machine"), machine)
                Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
                SecretRouteRow(
                    state: route, machine: machine, way: way, onRetry: recheck,
                    onTrustHub: { SecretRouteStore.shared.trustHub(routeKey) }, onWay: follow
                )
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
        let choices = route.isSealed ? [] : vault?.choices ?? []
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

    @ViewBuilder private var cardsSection: some View {
        if !savedCards.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                heading(SecretVaultL10n.pick("저장된 항목", "Saved"))
                ForEach(savedCards) { card in
                    row(symbol: "creditcard", title: card.name, subtitle: "", isPicked: pickedCard?.id == card.id) { form.wrappedValue.pickCard(card) }
                }
                row(symbol: "plus", title: SecretVaultL10n.pick("다른 카드 입력", "Enter another card"), subtitle: "", isPicked: pickedCard == nil) {
                    form.wrappedValue.pickCard(nil)
                }
            }
        }
        if SecretRouteStore.shared.cards(routeKey).lookAlike {
            note(SecretVaultL10n.pick("이름으로 구분할 수 없는 저장된 카드는 표시하지 않아요. 그 카드를 쓰려면 직접 입력해 주세요.",
                                      "Saved cards that look the same by name are not listed. To use one of them, type it here."))
        }
    }

    @ViewBuilder private var fieldsSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            heading(kind == .code ? SecretVaultL10n.pick("코드 입력", "Enter the code") : SecretVaultL10n.pick("이번 한 번만 입력", "Enter once"))
            SecretRequestFields(kind: kind, placeholder: card.placeholder, form: form)
                .disabled(isLocked || flow.isSending)
                .opacity(isLocked ? 0.5 : 1)
            if pickedCard != nil {
                note(SecretVaultL10n.pick("보안 코드는 금고에 저장되지 않아요. 카드에 적힌 코드를 입력해 주세요.", "The vault does not keep security codes. Type the one on this card."))
            }
            if OnePasswordReference.looksLikeOne(form.wrappedValue.value), kind == .value || kind == .code {
                if route.isSealed {
                    note(SecretVaultL10n.notice(.referenceRefused))
                } else if isReference {
                    SecretReferenceAccountRow(accounts: accounts, machine: machine, accountID: form.accountID, onManage: onAccounts)
                }
            }
            if route.allowsPhoneVaultSave, !isReference, kind == .value {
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

    /// Side by side, large text leaves no room for the names of the buttons. One above the other and fixed at the bottom, they and
    /// a long message would leave none for the form, so they scroll with it.
    private var stacks: Bool { typeSize.drawsAccessibilityText }

    private var footer: some View {
        VStack(spacing: 10) {
            if let notice = flow.notice {
                Text(SecretVaultL10n.notice(notice))
                    .goatScaledFont(size: 13)
                    .foregroundStyle(palette.danger.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .id(SecretFlowNotice.scrollID)
            }
            let layout = stacks ? AnyLayout(VStackLayout(spacing: 8)) : AnyLayout(HStackLayout(spacing: 8))
            layout {
                SecretPillButton(title: SecretVaultL10n.pick("거절", "Decline"), isDisabled: flow.isSending || !card.canRespond, fillsWidth: stacks) {
                    Task { if await flow.decline() { dismiss() } }
                }
                if let onTakeOver {
                    SecretPillButton(title: SecretVaultL10n.pick("직접 조작", "Take over"), isDisabled: flow.isSending, fillsWidth: stacks, action: onTakeOver)
                }
                SecretPillButton(title: sendTitle, isPrimary: true, isDisabled: isLocked || flow.isSending || !canSend, fillsWidth: true, action: send)
            }
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .background(palette.card.color.ignoresSafeArea())
        .overlay(alignment: .top) { Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth) }
    }

    private var canSend: Bool {
        guard form.wrappedValue.isComplete(kind) else { return false }
        if route.isSealed { return kind == .login || kind == .card || !OnePasswordReference.looksLikeOne(form.wrappedValue.value) }
        return !isReference || accounts.provider(chosen: form.wrappedValue.accountID) != nil
    }

    private var sendTitle: String {
        if flow.isSending { return SecretVaultL10n.pick("보내는 중", "Sending") }
        return savesToVault && route.allowsPhoneVaultSave && !isReference ? SecretVaultL10n.pick("저장하고 보내기", "Save and send") : SecretVaultL10n.pick("한 번 보내기", "Send once")
    }

    private func send() {
        if isReference, !route.isSealed {
            guard let provider = accounts.provider(chosen: form.wrappedValue.accountID) else { return }
            let reference = form.wrappedValue.value.trimmingCharacters(in: .whitespacesAndNewlines), seen = route
            Task { if await flow.send(VaultChoiceItem(id: reference, name: "1Password", provider: provider), seen: seen) { dismiss() } }
            return
        }
        if kind == .card, form.wrappedValue.savedCard != nil {
            guard let pickedCard, let code = form.wrappedValue.card["cvc"] else { return }
            // Two windows of an iPad share the form, so the other one can change it while this one sends.
            let seen = route, entry = form.wrappedValue
            Task { if await flow.send(card: pickedCard, code: code, seen: seen, isStillPicked: { form.wrappedValue == entry }) { dismiss() } }
            return
        }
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

    /// `isPicked` is for a row that stays selected, and shows its whole title. Two cards can differ in their last digits only.
    private func row(symbol: String, title: String, subtitle: String, isPicked: Bool? = nil, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 12) {
                Image(systemName: symbol).font(.system(size: 15, weight: .medium)).frame(width: 20).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).goatScaledFont(size: 15, weight: .medium).lineLimit(isPicked == nil ? 1 : nil).truncationMode(.middle)
                        .multilineTextAlignment(.leading)
                    if !subtitle.isEmpty {
                        Text(subtitle).goatScaledFont(size: 12).foregroundStyle(palette.foregroundMuted.color).lineLimit(2)
                    }
                }
                Spacer(minLength: 0)
                if let isPicked { Image(systemName: "checkmark").font(.system(size: 14, weight: .semibold)).opacity(isPicked ? 1 : 0).accessibilityHidden(true) }
            }
            .foregroundStyle(palette.foreground.color)
            .padding(.horizontal, 14)
            .padding(.vertical, isPicked == nil ? 0 : 10)
            .frame(maxWidth: .infinity, minHeight: 52)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(palette.card.color))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isPicked == true ? .isSelected : [])
        .disabled(isLocked || flow.isSending)
        .opacity(isLocked ? 0.5 : 1)
    }
}
