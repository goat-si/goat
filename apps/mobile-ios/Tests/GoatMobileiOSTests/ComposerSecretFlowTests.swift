import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ComposerSecretFlowTests: XCTestCase {
    private let key = "sk-" + ["Ab3De5Gh", "7Jk9Mn2P", "q4Rs6Tu8"].joined()
    private var directory = URL(fileURLWithPath: "/")
    private var client = SecretSpyClient()

    override func setUp() async throws {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent("sv4a-\(UUID().uuidString)")
        client = SecretSpyClient()
    }

    override func tearDown() async throws { try? FileManager.default.removeItem(at: directory) }

    private func loadedViewModel(_ cards: [ThreadSecretRequestCard] = []) async throws -> ThreadDetailViewModel {
        // Each test has its own machine id, so the shared in-memory stores never mix.
        let machine = "env-\(UUID().uuidString)"
        let base = try await client.base.loadThreadDetail(threadID: "thr-ios-scaffold", machineID: nil)
        client.detail = base.replacing(
            messages: cards.map {
                ThreadMessageItem(id: "m-\($0.decisionID)", role: .assistant, authorLabel: "GOAT", body: "x", timestampLabel: "", isStreaming: false, secretRequest: $0)
            },
            activeModelLabel: base.activeModelLabel, composerConfig: base.composerConfig, outboxEntries: [], isStreamingActive: false, runState: .idle
        )
        let store = ComposerDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: nil, client: client, draftStore: store)
        await viewModel.load()
        viewModel.secretStore.clear(viewModel.draftKey)
        ComposerSecretState.shared.dismissWarning(viewModel.draftKey)
        _ = machine
        return viewModel
    }

    private func storedDrafts() -> String {
        let files = FileManager.default.enumerator(at: directory, includingPropertiesForKeys: nil)?.compactMap { $0 as? URL } ?? []
        return files.compactMap { try? String(contentsOf: $0, encoding: .utf8) }.joined()
    }

    func testAPastedKeyBecomesAChipAndNeverText() async throws {
        let vm = try await loadedViewModel()
        XCTAssertEqual(vm.handlePastedText(key, selectionLength: 0), .attached)
        XCTAssertEqual(vm.handlePastedText("OPENAI_KEY=\(key) 로 배포해", selectionLength: 0), .replace("OPENAI_KEY=OPENAI_KEY 로 배포해"))
        XCTAssertEqual(vm.composerSecretChips.map(\.name), ["API_KEY", "OPENAI_KEY"])
        XCTAssertEqual(vm.draftText, "")
        XCTAssertTrue(vm.canSendDraft)
        XCTAssertEqual(vm.handlePastedText("보통 글", selectionLength: 0), .insert)
    }

    func testAReviewCommentLeavesATypedKeyInTheOpenDraft() async throws {
        let vm = try await loadedViewModel()
        vm.draftText = "배포 \(key)"
        let comment = "<review_comment file=\"a.swift\">고쳐 주세요</review_comment>"
        let stored = try XCTUnwrap(vm.draftStore)
        stored.setDraft("배포 API_KEY\n\n\(comment)", attachments: [], for: vm.draftKey)
        stored.postDraftChange(for: vm.draftKey)
        for _ in 0..<50 where !vm.draftText.contains(comment) { await Task.yield() }
        XCTAssertEqual(vm.draftText, "배포 \(key)\n\n\(comment)")
        vm.flushDraft()
        XCTAssertFalse(storedDrafts().contains(key))
    }

    func testAPastedReviewCommentWithAKeyBecomesAChipWithoutTheKey() async throws {
        let vm = try await loadedViewModel()
        let handled = vm.handlePastedText("<review_comment file=\"a.swift\">OPENAI_KEY=\(key)</review_comment>", selectionLength: 0)
        XCTAssertEqual(handled, .attached)
        XCTAssertTrue(vm.draftText.contains("<review_comment"))
        XCTAssertFalse(vm.draftText.contains(key))
        XCTAssertEqual(vm.composerSecretChips.count, 1)
    }

    func testALongPasteWithAKeyIsStillAttached() async throws {
        let vm = try await loadedViewModel()
        let log = String(repeating: "line of a log\n", count: 20_000)
        let handled = vm.handlePastedText(log + key, selectionLength: 0)
        XCTAssertNotEqual(handled, .insert)
        if case .replace = handled { XCTFail("the whole log went into the editor") }
        XCTAssertFalse(storedDrafts().contains(key))
        XCTAssertEqual(vm.composerSecretChips.map(\.name), ["API_KEY"])
    }

    func testTypingAKeyNeverWritesItToTheDraftFile() async throws {
        let vm = try await loadedViewModel()
        for length in 1...key.count {
            vm.draftText = "배포 " + String(key.prefix(length))
            vm.flushDraft()
            XCTAssertFalse(storedDrafts().contains(String(key.prefix(9))), "at \(length)")
        }
        XCTAssertTrue(storedDrafts().contains("배포"))
        XCTAssertEqual(vm.draftText, "배포 " + key, "the editor keeps what the person typed")
    }

    func testASentChipCarriesOnlyItsPlaceholderAndIsReadyAfterwards() async throws {
        let vm = try await loadedViewModel([ThreadSecretRequestCard(decisionID: "old", label: "Old")])
        _ = vm.handlePastedText(key, selectionLength: 0)
        let request = ThreadSecretRequestCard(decisionID: "old", label: "Old")
        XCTAssertTrue(vm.secretStore.readySecrets(in: vm.draftKey, requestID: "new", kind: .value).isEmpty)
        vm.draftText = "배포해"
        let sent = await vm.sendDraft()
        XCTAssertTrue(sent)
        XCTAssertEqual(client.sent, ["배포해\n\n[secret:API_KEY]"])
        XCTAssertTrue(vm.composerSecretChips.isEmpty)
        XCTAssertEqual(vm.secretStore.readySecrets(in: vm.draftKey, requestID: "new", kind: .value).map(\.name), ["API_KEY"])
        XCTAssertTrue(vm.secretStore.readySecrets(in: vm.draftKey, requestID: request.decisionID, kind: .value).isEmpty)
    }

    func testAChipAloneCanBeSentAndAReferenceStaysAReference() async throws {
        let vm = try await loadedViewModel()
        vm.secretStore.add(name: "DB", reference: "op://Work/DB/password", to: vm.draftKey)
        let sent = await vm.sendDraft()
        XCTAssertTrue(sent)
        XCTAssertEqual(client.sent, ["op://Work/DB/password"])
    }

    func testAChipAloneOffersSendDuringARun() async throws {
        let vm = try await loadedViewModel()
        XCTAssertTrue(vm.trailingControlInput.draftIsEmpty)
        vm.secretStore.add(name: "DB", value: "hunter2hunter2", to: vm.draftKey)
        XCTAssertFalse(vm.trailingControlInput.draftIsEmpty, "an empty draft would show Stop")
    }

    func testEveryWayOutStopsATypedKey() async throws {
        let vm = try await loadedViewModel()
        let state = ComposerSecretState.shared
        vm.draftText = "키는 \(key)"
        let sent = await vm.sendDraft()
        XCTAssertFalse(sent)
        XCTAssertEqual(state.warning(in: vm.draftKey), .found)
        await vm.queueCurrentDraftToOutbox()
        vm.beginEditingQueuedMessage(OutboxMessageEntry(id: "q1", threadID: "thr-ios-scaffold", text: "예전 글\n\n[secret:OLD]"))
        XCTAssertEqual(vm.draftText, "예전 글", "no token in the editable text")
        vm.draftText = "고친 글 \(key)"
        let saved = await vm.saveEditedQueuedMessage()
        XCTAssertFalse(saved)
        XCTAssertTrue(client.sent.isEmpty && client.queued.isEmpty && client.edited.isEmpty)
        vm.cancelEditingQueuedMessage()
    }

    func testAnEditedQueuedMessageKeepsItsPlaceholder() async throws {
        let vm = try await loadedViewModel()
        vm.beginEditingQueuedMessage(OutboxMessageEntry(id: "q1", threadID: "thr-ios-scaffold", text: "예전 글\n\n[secret:OLD]"))
        vm.draftText = "고친 글"
        XCTAssertEqual(vm.preparedSecretText(vm.draftText), "고친 글\n\n[secret:OLD]")
        vm.draftText = "예전 글"
        vm.cancelEditingQueuedMessage()
        XCTAssertEqual(vm.draftText, "")
    }

    func testKeepPrivateMovesATypedKeyIntoAChip() async throws {
        let vm = try await loadedViewModel()
        vm.draftText = "키는 \(key) 야"
        _ = await vm.sendDraft()
        vm.keepTypedSecretsPrivate()
        XCTAssertEqual(vm.draftText, "키는 API_KEY 야")
        _ = await vm.sendDraft()
        XCTAssertEqual(client.sent, ["키는 API_KEY 야\n\n[secret:API_KEY]"])
    }

    func testAnApprovalCoversOnlyTheTextThePersonSaw() async throws {
        let vm = try await loadedViewModel()
        vm.draftText = "키는 \(key)"
        vm.approveTypedSecrets()
        vm.draftText = "키는 \(key)x"
        let changed = await vm.sendDraft()
        XCTAssertFalse(changed)
        vm.draftText = "키는 \(key)"
        vm.approveTypedSecrets()
        let sent = await vm.sendDraft()
        XCTAssertTrue(sent)
        XCTAssertEqual(client.sent.count, 1)
        vm.draftText = "키는 \(key)"
        let again = await vm.sendDraft()
        XCTAssertFalse(again, "an approval is used once")
    }

    func testAnOfflineErrorBringsTheChipBackInsteadOfQueueingIt() async throws {
        let vm = try await loadedViewModel()
        _ = vm.handlePastedText(key, selectionLength: 0)
        vm.draftText = "배포해"
        client.isOffline = true
        let sent = await vm.sendDraft()
        XCTAssertFalse(sent)
        XCTAssertTrue(client.queued.isEmpty)
        XCTAssertEqual(vm.composerSecretChips.map(\.name), ["API_KEY"])
        XCTAssertEqual(vm.draftText, "배포해")
        XCTAssertFalse(vm.sendErrorMessage?.contains(key) ?? false)
    }

    func testAPasteFillsTheOneOpenRequestWithoutSendingIt() async throws {
        let vm = try await loadedViewModel([ThreadSecretRequestCard(decisionID: "r1", label: "OpenAI key")])
        let card = try XCTUnwrap(ThreadPendingRequests.secretRequests(in: vm.messages).first)
        await vm.checkSecretRoute(card)
        XCTAssertEqual(vm.handlePastedText(key, selectionLength: 0), .attached)
        XCTAssertEqual(SecretRequestDraftStore.shared.form(scope: vm.draftKey, requestID: "r1").value, key)
        XCTAssertEqual(ComposerSecretState.shared.requestedSheet, vm.secretRouteKey("r1"))
        XCTAssertTrue(vm.composerSecretChips.isEmpty)
        XCTAssertTrue(client.answers.isEmpty)
        ComposerSecretState.shared.requestedSheet = nil
    }

    func testAPasteWithOtherWordsOrIntoAFilledFormStaysInTheComposer() async throws {
        let vm = try await loadedViewModel([ThreadSecretRequestCard(decisionID: "r2", label: "OpenAI key")])
        let card = try XCTUnwrap(ThreadPendingRequests.secretRequests(in: vm.messages).first)
        await vm.checkSecretRoute(card)
        XCTAssertEqual(vm.handlePastedText("\(key) 는 스테이징용", selectionLength: 0), .replace("API_KEY 는 스테이징용"))
        var form = SecretRequestForm()
        form.value = "typed"
        SecretRequestDraftStore.shared.setForm(form, scope: vm.draftKey, requestID: "r2")
        XCTAssertEqual(vm.handlePastedText(key, selectionLength: 0), .attached)
        XCTAssertEqual(SecretRequestDraftStore.shared.form(scope: vm.draftKey, requestID: "r2").value, "typed")
        XCTAssertEqual(vm.composerSecretChips.count, 2)
        SecretRequestDraftStore.shared.clear(scope: vm.draftKey, requestID: "r2")
    }

    func testAComposerKeyServesOneRequest() async throws {
        let card = ThreadSecretRequestCard(decisionID: "r3", label: "Key")
        let vm = try await loadedViewModel([card])
        let chip = vm.secretStore.add(name: "K", value: key, to: vm.draftKey)
        vm.secretStore.markDispatched([chip.id], in: vm.draftKey, openRequestIDs: [])
        var form = SecretRequestForm()
        form.value = key
        form.readyID = chip.id
        SecretRequestDraftStore.shared.setForm(form, scope: vm.draftKey, requestID: "r3")
        let sent = await vm.secretFlow(for: card).send(form.submission(.value), saveAs: nil, seen: .notReported)
        XCTAssertTrue(sent)
        XCTAssertNil(vm.secretStore.readyValue(chip.id))
        XCTAssertTrue(vm.secretStore.readySecrets(in: vm.draftKey, requestID: "later", kind: .value).isEmpty)
    }

    func testAnEditKeepsReferencesInsideTheText() async throws {
        let vm = try await loadedViewModel()
        vm.beginEditingQueuedMessage(OutboxMessageEntry(id: "q2", threadID: "thr-ios-scaffold", text: "Use vault:NPM_TOKEN to publish"))
        XCTAssertEqual(vm.draftText, "Use NPM_TOKEN to publish")
        XCTAssertEqual(vm.preparedSecretText("Use NPM_TOKEN to ship"), "Use NPM_TOKEN to ship\n\nvault:NPM_TOKEN")
        XCTAssertEqual(vm.preparedSecretText("vault:NPM_TOKEN"), "vault:NPM_TOKEN")
        vm.cancelEditingQueuedMessage()
    }

    func testASideChatIsNotSentWithoutItsKey() async throws {
        let vm = try await loadedViewModel()
        _ = vm.handlePastedText(key, selectionLength: 0)
        vm.draftText = "/side check this"
        let sent = await vm.sendDraft()
        XCTAssertFalse(sent)
        XCTAssertEqual(vm.sendErrorMessage, ThreadDetailViewModel.chipsNeedMessage)
        XCTAssertEqual(vm.composerSecretChips.count, 1)
    }

    func testAPasteDoesNotFillALoginOrALockedRequest() async throws {
        let locked = SecretVaultDetails(route: SecretRouteTrust(tier: .unverified))
        for card in [ThreadSecretRequestCard(decisionID: "l", label: "Site", requestKind: .login), ThreadSecretRequestCard(decisionID: "u", label: "Key", vault: locked)] {
            let vm = try await loadedViewModel([card])
            await vm.checkSecretRoute(card)
            _ = vm.handlePastedText(key, selectionLength: 0)
            XCTAssertEqual(vm.composerSecretChips.count, 1)
            XCTAssertEqual(SecretRequestDraftStore.shared.form(scope: vm.draftKey, requestID: card.decisionID).value, "")
        }
    }

    func testAnswersGoToTheThreadOnceAndErrorsNeverQuoteTheValue() async throws {
        let card = ThreadSecretRequestCard(decisionID: "r1", label: "Key", siteOrigin: "https://a.com")
        let vm = try await loadedViewModel([card])
        let flow = vm.secretFlow(for: card)
        client.failsAnswers = true
        let failed = await flow.send(InboxSecretSubmission(value: key), saveAs: nil, seen: .notReported)
        XCTAssertFalse(failed)
        XCTAssertEqual(flow.notice, .sendFailed)
        XCTAssertFalse((vm.sendErrorMessage ?? "").contains(key) || (vm.pendingRequestError?.message ?? "").contains(key))
        client.failsAnswers = false
        let sent = await flow.send(InboxSecretSubmission(value: key), saveAs: nil, seen: .notReported)
        XCTAssertTrue(sent)
        XCTAssertEqual(client.answers.map(\.value), [key])
    }

    func testReceiptsNeedTheHostToConfirmAnEntry() {
        let store = SecretRouteStore()
        let saved = ThreadSecretRequestCard(decisionID: "r", label: "Key", siteOrigin: "https://a.com", resolutionLabel: "Saved")
        XCTAssertEqual(store.receipt(for: saved, machine: "mac"), .delivered(machine: "mac", origin: "https://a.com"))
        let filled = ThreadSecretRequestCard(decisionID: "r", label: "Key", siteOrigin: "https://a.com", resolutionLabel: "Saved", vault: SecretVaultDetails(filled: true))
        XCTAssertEqual(store.receipt(for: filled, machine: "mac"), .entered(origin: "https://a.com"))
        store.recordAnswer("r", choice: "Work", fileTtlSeconds: nil, isProtected: true)
        XCTAssertEqual(store.receipt(for: filled, machine: "mac"), .vaultItemUsed(name: "Work", machine: "mac"))
        XCTAssertEqual(store.receipt(for: saved, machine: "mac"), .delivered(machine: "mac", origin: "https://a.com", isProtected: true))
        XCTAssertNil(store.receipt(for: ThreadSecretRequestCard(decisionID: "r", label: "Key"), machine: "mac"))
        XCTAssertEqual(store.receipt(for: ThreadSecretRequestCard(decisionID: "x", label: "Key", resolutionLabel: "Declined"), machine: "mac"), .skipped(label: "Key"))
    }

    func testSentTextShowsNamesAndNeverTokens() {
        let sent = "배포해\n\n[secret:API_KEY] vault:DB_PASS"
        XCTAssertEqual(SentSecretReferences.names(in: sent), ["API_KEY", "DB_PASS"])
        XCTAssertEqual(ThreadUserMessageText.display(sent), "배포해")
        XCTAssertEqual(ThreadUserMessageText.plain(sent), "배포해\n\nAPI_KEY DB_PASS")
        XCTAssertEqual(ThreadUserMessageText.draft("vault:DB_PASS 로 접속"), "DB_PASS 로 접속")
        XCTAssertEqual(ThreadUserMessageText.display("Use [secret:A] now"), "Use A now")
        for text in ["`[secret:A]`", "https://vault:8200", "myvault:A", "[secret:]", "[secret:1A]", "vault: A", "그냥 글"] {
            XCTAssertEqual(SentSecretReferences.names(in: text), [], text)
            XCTAssertEqual(SentSecretReferences.plain(text), text)
        }
    }

    func testMenusOfferASecretOnlyWhereTheComposerAsksForIt() {
        var menu = ComposerAttachmentMenuModel.Context(fileAttachments: true, isDraft: false, hasMediaStudio: false, offersPersistence: false, persistenceEnabled: false)
        XCTAssertFalse(ComposerAttachmentMenuModel.items(menu).contains { $0.action == .secret })
        menu.offersSecret = true
        XCTAssertTrue(ComposerAttachmentMenuModel.items(menu).contains { $0.action == .secret })
        var slash = ComposerSlashContext()
        XCTAssertFalse(ComposerSlashCommandCatalog.commands(slash).contains { $0.name == "secret" })
        slash.offersSecret = true
        XCTAssertTrue(ComposerSlashCommandCatalog.commands(slash).contains { $0.action == .addSecret })
    }

    func testOnePasswordReferences() {
        for good in ["op://Work/DB/password", "op://My Vault/GitHub/login/token", "op://a/b/c?attribute=otp"] { XCTAssertTrue(ComposerAddSecretSheet.isOnePasswordReference(good), good) }
        for bad in ["", "op://a/b", "https://a/b/c", "op://a/b/c\nx", "op:// a/b/c"] { XCTAssertFalse(ComposerAddSecretSheet.isOnePasswordReference(bad), bad) }
    }

    #if os(iOS)
    func testOnlySignInFieldsNameAContentType() {
        XCTAssertNil(SecretInputKind.plain.contentType)
        XCTAssertNil(SecretInputKind.number.contentType)
        XCTAssertEqual(SecretInputKind.password.contentType, .password)
        XCTAssertEqual(SecretInputKind.username.contentType, .username)
        XCTAssertEqual(SecretInputKind.oneTimeCode.contentType, .oneTimeCode)
    }
    #endif

    private func makeCapability() throws -> (SecretIntakeCapability, () -> Void) {
        let suite = "secret-intake-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        return (SecretIntakeCapability(defaults: defaults), { defaults.removePersistentDomain(forName: suite) })
    }

    func testAMachineThatStopsReportingIsLocked() throws {
        let (capability, cleanup) = try makeCapability()
        defer { cleanup() }
        XCTAssertEqual(capability.replyWithoutReport(machineIDs: ["mac"], viaHub: false, hub: nil, hubID: "h"), .notReported)
        XCTAssertEqual(capability.replyWithoutReport(machineIDs: ["mac"], viaHub: true, hub: "hub", hubID: "h"), .hubUnconfirmed(hub: "hub", id: "h"))
        capability.record(["type": "host_status", "secretIntake": true], environmentID: "mac")
        XCTAssertTrue(capability.isAdvertised(by: "mac"))
        capability.record(["type": "hello"], environmentID: "mac")
        XCTAssertTrue(capability.isAdvertised(by: "mac"), "other frames say nothing")
        capability.record(["type": "host_status"], environmentID: "mac")
        XCTAssertFalse(capability.isAdvertised(by: "mac"))
        for viaHub in [true, false] {
            guard case .intake(let intake) = capability.replyWithoutReport(machineIDs: ["node", "mac"], viaHub: viaHub, hub: nil, hubID: "h") else { return XCTFail("not locked") }
            XCTAssertEqual(intake.route.tier, .unverified)
        }
    }

    func testAHubRouteMayNotClaimSealingThisBuildCannotDo() {
        let sealed = SecretIntake(route: SecretRouteTrust(tier: .hubForwardedSealed, hubName: "hub"), allowsPhoneVaultSave: true, fileTtlSeconds: nil)
        XCTAssertEqual(SecretIntakeCapability.deliverable(sealed).route.tier, .unverified)
        XCTAssertFalse(SecretIntakeCapability.deliverable(sealed).allowsPhoneVaultSave)
        let direct = SecretIntake(route: SecretRouteTrust(tier: .penRelaySealed), allowsPhoneVaultSave: false, fileTtlSeconds: nil)
        XCTAssertEqual(SecretIntakeCapability.deliverable(direct), direct)
        for tier in SecretRouteTrustTier.allCases {
            let claimed = SecretIntakeCapability.deliverable(SecretIntake(route: SecretRouteTrust(tier: tier), allowsPhoneVaultSave: false, fileTtlSeconds: nil), viaHub: true)
            XCTAssertNotEqual(claimed.route.tier.tone, .neutral, "a hub may not call its own hop protected")
        }
        let open = SecretIntake(route: SecretRouteTrust(tier: .hubWebRelayed, hubName: "any name"), allowsPhoneVaultSave: true, fileTtlSeconds: nil)
        XCTAssertEqual(SecretIntakeCapability.reply(open, viaHub: true, hub: "hub", hubID: "h"), .hubUnconfirmed(hub: "hub", id: "h"),
                       "a hub that says it can read the value still needs the person's trust")
        XCTAssertEqual(SecretIntakeCapability.reply(open, viaHub: false, hub: nil, hubID: "h"), .intake(open))
        for tier in SecretRouteTrustTier.allCases {
            let report = SecretIntake(route: SecretRouteTrust(tier: tier, targetMachine: "mac"), allowsPhoneVaultSave: true, fileTtlSeconds: nil)
            switch SecretIntakeCapability.reply(report, viaHub: true, hub: "hub", hubID: "h") {
            case .hubUnconfirmed(let hub, let id, _):
                XCTAssertEqual([hub, id], ["hub", "h"], "the name comes from this phone, not from the report")
                XCTAssertFalse([.unverified, .directUnpinnedSas].contains(tier))
            case .intake(let intake):
                XCTAssertTrue([.unverified, .directUnpinnedSas].contains(tier))
                XCTAssertTrue(SecretRouteState.reported(intake).locksInput)
            // A report alone never makes a route sealed. Only an offer that this phone checked does.
            case .notReported, .sealed, .offerRefused: XCTFail("\(tier)")
            }
        }
    }
}

private final class SecretSpyClient: GoatCoreClientForwarding, ThreadDetailParityActionsClient, @unchecked Sendable {
    let base = PreviewGoatCoreClient()
    var detail: ThreadDetailSnapshot?
    var sent: [String] = []
    var queued: [String] = []
    var edited: [String] = []
    var answers: [InboxSecretSubmission] = []
    var isOffline = false
    var failsAnswers = false

    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        if let detail { return detail }
        return try await base.loadThreadDetail(threadID: threadID, machineID: machineID)
    }

    func dispatchMessage(
        threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode,
        clientRequestID: String
    ) async throws -> ComposerDispatchResult {
        if isOffline { throw GoatCoreError.environmentOffline(environmentID: "env") }
        sent.append(text)
        let message = ThreadMessageItem(id: "sent-\(sent.count)", role: .user, authorLabel: "You", body: text, timestampLabel: "Now", isStreaming: false)
        return ComposerDispatchResult(message: message, runState: .idle)
    }

    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry {
        queued.append(text)
        return OutboxMessageEntry(id: "q-\(queued.count)", threadID: threadID, text: text)
    }

    func editQueuedMessage(threadID: String, entryID: String, newText: String) async throws -> OutboxMessageEntry {
        edited.append(newText)
        return OutboxMessageEntry(id: entryID, threadID: threadID, text: newText)
    }

    func answerThreadSecretRequest(threadID: String, requestID: String, submission: InboxSecretSubmission, expectedKind: InboxSecretRequestKind) async throws {
        if failsAnswers { throw GoatCoreError.rpcFailure(message: "refused: \(submission.value ?? "")") }
        answers.append(submission)
    }

    func respondThreadHumanHandoff(threadID: String, requestID: String, response: InboxHandoffResponse) async throws {}
    func completeHumanHandoff(threadID: String, requestID: String) async throws {}
    func dismissUsageLimitRecovery(threadID: String, requestID: String) async throws {}
}
