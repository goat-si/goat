import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build20NewTaskBotMenusW5BTests: XCTestCase {
    // MARK: - Helpers

    private static var iosSourcesRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources", isDirectory: true)
    }

    private static func readSource(_ relativePath: String) throws -> String {
        try String(
            contentsOf: iosSourcesRoot.appendingPathComponent(relativePath),
            encoding: .utf8
        )
    }

    // MARK: - 1. W5-P0-1/4/9: New Task Composer & contextRecords on start_thread

    func testNewTaskComposerTriggerLogicSupportsSkillsMentionsAndSlashCommands() throws {
        let skills = [
            GlobalSkillRecord(
                name: "review",
                path: "/skills/review",
                scope: "global",
                enabled: true,
                displayName: "Code Review",
                description: "Run structured code review"
            ),
            GlobalSkillRecord(
                name: "disabled-skill",
                path: "/skills/disabled",
                scope: "global",
                enabled: false,
                displayName: "Disabled",
                description: "Should be filtered out"
            ),
        ]
        let skillTrigger = try XCTUnwrap(detectComposerTrigger(text: "Please $rev", cursorUTF16: 11))
        let skillRows = NewTaskComposerTriggerLogic.skillRows(trigger: skillTrigger, skills: skills)
        XCTAssertEqual(skillRows.map(\.title), ["review"])
        XCTAssertEqual(skillRows.first?.action, .insert("$review"))

        // Currency guard: $100 must NOT trigger skills
        XCTAssertNil(detectComposerTrigger(text: "Budget is $100", cursorUTF16: 14))

        // Bare @ includes Capabilities with canonical phone URI (never phone-capability) + all 4 categories
        let bareAt = try XCTUnwrap(detectComposerTrigger(text: "@", cursorUTF16: 1))
        let bareRows = NewTaskComposerTriggerLogic.mentionRows(
            trigger: bareAt,
            skills: skills,
            apps: [],
            files: [],
            threads: [],
            computerUnavailableReason: nil
        )
        let phoneRow = try XCTUnwrap(bareRows.first { $0.id == "capability:phone" })
        XCTAssertEqual(phoneRow.action, .insert("[Phone](goat-context://v1/capability/capability_phone)"))
        let categoryIDs = Set(bareRows.map(\.id))
        XCTAssertTrue(categoryIDs.contains("category:skill"))
        XCTAssertTrue(categoryIDs.contains("category:app"))
        XCTAssertTrue(categoryIDs.contains("category:file"))
        XCTAssertTrue(categoryIDs.contains("category:thread"))

        // @app: and @skill: and @thread:
        XCTAssertFalse(NewTaskComposerTriggerLogic.needsDesktopApps(for: bareAt), "Must never fetch desktop apps on bare @")
        let appTrigger = try XCTUnwrap(detectComposerTrigger(text: "@app:Saf", cursorUTF16: 8))
        XCTAssertTrue(NewTaskComposerTriggerLogic.needsDesktopApps(for: appTrigger))
        let parsedListing = LiveGoatCoreClient.parseDesktopAppsListing(
            from: #"{"desktopApps":{"computerUseEnabled":true,"apps":[{"id":"com.apple.Safari","name":"Safari","aliases":["사파리"]}]}}"#
        )
        XCTAssertEqual(parsedListing.apps, [NewTaskMentionApp(bundleID: "com.apple.Safari", name: "Safari", aliases: ["사파리"])])
        XCTAssertTrue(parsedListing.computerUseEnabled)
        let appRows = NewTaskComposerTriggerLogic.mentionRows(
            trigger: appTrigger,
            skills: skills,
            apps: parsedListing.apps,
            files: [],
            threads: [],
            computerUnavailableReason: parsedListing.unavailableReason
        )
        XCTAssertEqual(appRows.map(\.title), ["Safari"])
        XCTAssertEqual(appRows.first?.action, .insert("[Safari](goat-context://v1/app/com.apple.Safari)"))

        // / slash commands include /model, /status, and /skill:<name>
        let slashTrigger = try XCTUnwrap(detectComposerTrigger(text: "/rev", cursorUTF16: 4))
        let slashRows = NewTaskComposerTriggerLogic.slashRows(
            trigger: slashTrigger,
            skills: skills,
            providerCommands: []
        )
        XCTAssertTrue(slashRows.contains { $0.title == "/skill:review" && $0.action == .insert("$review") })

        let bareSlash = try XCTUnwrap(detectComposerTrigger(text: "/", cursorUTF16: 1))
        let bareSlashRows = NewTaskComposerTriggerLogic.slashRows(
            trigger: bareSlash,
            skills: skills,
            providerCommands: []
        )
        XCTAssertTrue(bareSlashRows.contains { $0.title == "/model" })
        XCTAssertTrue(bareSlashRows.contains { $0.title == "/status" })
    }

    func testNewTaskComposerMountsCaretTrackingAndFloatingMenus() throws {
        let source = try Self.readSource("Features/Threads/NewTask/NewTaskDraftComposer.swift")
        XCTAssertTrue(source.contains("onSelectionChange"), "NewTaskDraftComposer must track editor caret")
        XCTAssertTrue(source.contains("cursorRequest"), "NewTaskDraftComposer must restore caret after trigger insertion")
        XCTAssertTrue(source.contains("composerFloatingMenus"), "NewTaskDraftComposer must mount floating trigger menus")
    }

    func testNewTaskContextWireSerializesCanonicalRecordsAndCapabilityEnvelope() throws {
        let raw = """
        Check [Fix parser](goat-thread://v1/thr-1) and [Safari](goat-context://v1/app/com.apple.Safari) with [Phone](goat-context://v1/capability/capability_phone) and `[Ignored](goat-thread://v1/thr-ignored)`
        ```
        [Browser](goat-context://v1/capability/capability_browser)
        ```
        """
        let prepared = ComposerContextWireSerializer.prepareForSend(
            text: raw,
            remoteMachineForThread: { threadID in
                threadID == "thr-1" ? ComposerContextWireMachine(nodeID: "mac-studio-1", name: "Mac Studio") : nil
            }
        )

        // Zero goat-context:// URIs leak into wire text outside code
        XCTAssertFalse(prepared.text.contains("goat-context://v1/app/"))
        XCTAssertFalse(prepared.text.contains("goat-context://v1/capability/capability_phone"))
        XCTAssertTrue(prepared.text.contains("[Capability: Phone; ref=capability_phone]"))
        XCTAssertTrue(prepared.text.contains("<goat_context version=\"1\">"))
        XCTAssertTrue(prepared.text.contains("id=\"capability_phone\""))
        // Code spans and fences stay untouched
        XCTAssertTrue(prepared.text.contains("`[Ignored](goat-thread://v1/thr-ignored)`"))
        XCTAssertTrue(prepared.text.contains("[Browser](goat-context://v1/capability/capability_browser)"))

        // Canonical contextRecords (thread + app, excluding code-span thread)
        XCTAssertEqual(prepared.contextRecords.count, 2)
        let threadRec = try XCTUnwrap(prepared.contextRecords.first { ($0["kind"] as? String) == "thread" })
        XCTAssertEqual(threadRec["threadId"] as? String, "thr-1")
        XCTAssertEqual(threadRec["title"] as? String, "Fix parser")
        let machine = try XCTUnwrap(threadRec["machine"] as? [String: Any])
        XCTAssertEqual(machine["nodeId"] as? String, "mac-studio-1")
        XCTAssertEqual(machine["name"] as? String, "Mac Studio")

        let appRec = try XCTUnwrap(prepared.contextRecords.first { ($0["kind"] as? String) == "app" })
        XCTAssertEqual(appRec["appBundleId"] as? String, "com.apple.Safari")
        XCTAssertEqual(appRec["name"] as? String, "Safari")

        // All mentionIds satisfy Rust ASCII [A-Za-z0-9_-] <= 128 contract
        for rec in prepared.contextRecords {
            let mentionID = try XCTUnwrap(rec["mentionId"] as? String)
            XCTAssertFalse(mentionID.isEmpty)
            XCTAssertLessThanOrEqual(mentionID.count, 128)
            XCTAssertTrue(mentionID.unicodeScalars.allSatisfy {
                ("a"..."z").contains($0) || ("A"..."Z").contains($0) || ("0"..."9").contains($0) || $0 == "_" || $0 == "-"
            })
        }
    }

    func testNewTaskContextWireCapsAt32AndOmitsMachineForLocalThreads() throws {
        let links = (0..<40).map { "[T\($0)](goat-thread://v1/thr-\($0))" }.joined(separator: " ")
        let prepared = ComposerContextWireSerializer.prepareForSend(text: links)
        XCTAssertEqual(prepared.contextRecords.count, 32)
        XCTAssertNil(prepared.contextRecords.first?["machine"])
    }

    func testLiveStartThreadWireHelperAttachesContextRecords() throws {
        var params: [String: Any] = ["kind": "user", "text": "Look at [Main](goat-thread://v1/thr-99)"]
        LiveGoatCoreClient.applyStartThreadContextWire(
            to: &params,
            text: "Look at [Main](goat-thread://v1/thr-99) [Computer](goat-context://v1/capability/capability_computer-use)",
            remoteMachineForThread: { _ in nil }
        )
        let records = try XCTUnwrap(params["contextRecords"] as? [[String: Any]])
        XCTAssertEqual(records.count, 1)
        XCTAssertEqual(records[0]["kind"] as? String, "thread")
        XCTAssertEqual(records[0]["threadId"] as? String, "thr-99")
        let wireText = try XCTUnwrap(params["text"] as? String)
        XCTAssertTrue(wireText.contains("<goat_context version=\"1\">"))
        XCTAssertFalse(wireText.contains("goat-context://"))
    }

    // MARK: - 2. W5-P1-1: Bot Chat Composer Parity & contextRecords on goatBotSend

    func testBotComposerSupportsSkillsBotsModelSlashAndProviderCommands() throws {
        let sources = GoatBotTriggerSources(
            machines: [GoatBotTriggerMachine(id: "m1", label: "Mac Studio")],
            threads: [GoatBotTriggerThread(id: "t1", title: "Release QA", machine: nil)],
            skills: [
                GoatBotTriggerSkill(name: "dev-design", description: "UI polish skill"),
                GoatBotTriggerSkill(name: "dev-design", description: "Duplicate ignored"),
                GoatBotTriggerSkill(name: "hidden", description: "Not invocable", userInvocable: false),
            ],
            bots: [
                GoatBotTriggerBot(botID: "bot-shuffle", name: "셔플", isMain: false, purpose: "Music & summary"),
                GoatBotTriggerBot(botID: "bot-main", name: "GOAT Bot", isMain: true, purpose: "Main assistant"),
            ],
            providerCommands: [
                GoatBotTriggerProviderCommand(name: "goal", description: "Run goal loop"),
                GoatBotTriggerProviderCommand(name: "fork", description: "Coding-only must be filtered"),
                GoatBotTriggerProviderCommand(name: "compact", description: "Coding-only must be filtered"),
            ]
        )

        // $ skills
        let skillTrigger = try XCTUnwrap(goatBotExtractTrigger(text: "$dev", cursorUTF16: 4))
        let skillItems = goatBotSuggestions(trigger: skillTrigger, sources: sources, canClear: true, canOpenModel: true)
        XCTAssertEqual(skillItems.map(\.label), ["$dev-design"])
        XCTAssertEqual(skillItems.first?.kind, .skill)
        XCTAssertEqual(skillItems.first?.insert, "$dev-design")

        // @ bare lists bots first, then machines, then threads
        let bareAt = try XCTUnwrap(goatBotExtractTrigger(text: "@", cursorUTF16: 1))
        let atItems = goatBotSuggestions(trigger: bareAt, sources: sources, canClear: true, canOpenModel: true)
        XCTAssertEqual(atItems.first?.kind, .bot)
        XCTAssertEqual(atItems.first?.botID, "bot-shuffle")
        XCTAssertEqual(atItems.first?.label, "@셔플")

        // / includes /clear, /model, non-coding provider command /goal (excludes /fork, /compact)
        let bareSlash = try XCTUnwrap(goatBotExtractTrigger(text: "/", cursorUTF16: 1))
        let slashItems = goatBotSuggestions(trigger: bareSlash, sources: sources, canClear: true, canOpenModel: true)
        XCTAssertEqual(slashItems.map(\.label), ["/clear", "/model", "/goal"])

        // / query also surfaces matching skills as $name
        let slashSkillTrigger = try XCTUnwrap(goatBotExtractTrigger(text: "/dev", cursorUTF16: 4))
        let slashSkillItems = goatBotSuggestions(trigger: slashSkillTrigger, sources: sources, canClear: true, canOpenModel: true)
        XCTAssertEqual(slashSkillItems.first?.kind, .skill)
        XCTAssertEqual(slashSkillItems.first?.insert, "$dev-design")
    }

    func testBotPickingBotSetsToChipAndUnknownTypedHandleRefusesSend() async throws {
        let shuffle = GoatBotFullBot(
            id: "env-1::bot-shuffle",
            name: "셔플",
            machineName: "Studio",
            machineID: "env-1",
            isConnected: true,
            chats: [GoatBotChat(id: "chat-shuffle", title: "셔플")],
            isMain: false
        )
        let main = GoatBotFullBot(
            id: "env-1::bot-main",
            name: "GOAT Bot",
            machineName: "Studio",
            machineID: "env-1",
            isConnected: true,
            chats: [GoatBotChat(id: "chat-main", title: "GOAT Bot")],
            isMain: true,
            modelState: GoatBotModelState(
                providerID: "claude",
                configuration: ComposerConfiguration(modelID: "claude-4", modelLabel: "Claude 4"),
                availableModels: [],
                canChange: true
            )
        )
        let service = ScriptedGoatBotService(bots: [main, shuffle])
        let viewModel = await GoatBotFullTestHarness.loaded(service)

        // Picking @셔플 sets "To 셔플" chip and strips @셔플 from text
        viewModel.composerText = "@셔"
        let botItem = try XCTUnwrap(viewModel.composerSuggestions.first { $0.kind == .bot && $0.botID == shuffle.id })
        viewModel.pickSuggestion(botItem)
        XCTAssertEqual(viewModel.addressedBotTarget?.botID, shuffle.id)
        XCTAssertEqual(viewModel.addressedBotTarget?.name, "셔플")
        XCTAssertEqual(viewModel.composerText, "")

        // Picking /model presents model picker and clears /model token
        viewModel.clearAddressedBotTarget()
        viewModel.composerText = "/mo"
        let modelItem = try XCTUnwrap(viewModel.composerSuggestions.first { $0.action == .model })
        viewModel.pickSuggestion(modelItem)
        XCTAssertTrue(viewModel.isModelPickerPresented)
        XCTAssertEqual(viewModel.composerText, "")

        // Unknown typed leading @ghost refuses send and sets unknownBotHandle
        viewModel.composerText = "@ghost hello"
        viewModel.sendWithComposerTriggers()
        XCTAssertEqual(viewModel.unknownBotHandle, "@ghost")
        let sentCount = await service.count("send")
        XCTAssertEqual(sentCount, 0)
    }

    func testBotSuggestTraySectionsAndVideoPickerParity() throws {
        let items = [
            GoatBotSuggestion(id: "bot:1", label: "@셔플", description: "Music", kind: .bot, insert: "@셔플", action: nil, botID: "bot-1"),
            GoatBotSuggestion(id: "machine:m1", label: "Studio", description: "Machine", kind: .machine, insert: "@Studio", action: nil),
            GoatBotSuggestion(id: "skill:rev", label: "$review", description: "Review", kind: .skill, insert: "$review", action: nil),
        ]
        let sections = GoatBotSuggestTray.groupedSections(items)
        XCTAssertEqual(sections.map(\.title), ["Bots", "Machines", "Skills"])

        let bot = GoatBotFullBot(
            id: "b1", name: "GOAT Bot", machineName: "Studio", machineID: "m1",
            isConnected: true, chats: [GoatBotChat(id: "c1", title: "GOAT Bot")],
            acceptsAttachments: true
        )
        let vm = GoatBotFullViewModel(service: ScriptedGoatBotService(bots: [bot]))
        vm.open(bot: bot)
        XCTAssertTrue(GoatBotComposerBar.allowsVideoSelection(for: vm))

        let composerSource = try Self.readSource("Features/Bots/Chat/GoatBotComposerViews.swift")
        XCTAssertFalse(
            composerSource.contains(".photosPicker(isPresented: $showsPhotos, selection: $photoSelection, matching: .images)"),
            "GoatBotComposerViews must allow videos alongside photos"
        )
        XCTAssertTrue(composerSource.contains("onDismiss"), "GoatBotComposerViews must wire dismissible suggest tray")
    }

    func testLiveGoatBotSendPayloadEmitsBotAndThreadContextRecords() throws {
        let payload = LiveGoatCoreClient.buildGoatBotSendPayload(
            chatID: "chat-main",
            text: "Summarize [Deploy PR](goat-thread://v1/thr-42)",
            remoteMachine: nil,
            expectedPoolOwner: nil,
            uploadedAttachments: [],
            botTarget: GoatBotComposerTarget(botID: "env-1::bot-shuffle", name: "셔플")
        )
        let records = try XCTUnwrap(payload["contextRecords"] as? [[String: Any]])
        XCTAssertEqual(records.count, 2)
        XCTAssertEqual(records[0]["kind"] as? String, "bot")
        XCTAssertEqual(records[0]["mentionId"] as? String, "bot-target")
        XCTAssertEqual(records[0]["botId"] as? String, "bot-shuffle")
        XCTAssertEqual(records[0]["name"] as? String, "셔플")
        XCTAssertEqual(records[1]["kind"] as? String, "thread")
        XCTAssertEqual(records[1]["threadId"] as? String, "thr-42")
    }

    // MARK: - 3. W5-P1-3: Thread Header ... Menu

    func testThreadChromeDestinationsWiresComputerUseHistoryAndFollowActions() async throws {
        let registry = GoatDestinationRegistry()
        for name: GoatRouteName in [.thread, .settingsEnvironmentAgentBehavior, .goatBot] {
            registry.register(name) { _ in AnyView(EmptyView()) }
        }
        let navigator = GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
        let spy = W5BHeaderActionSpyClient()
        let ref = GoatThreadRef(environmentId: "env-1", threadId: "env-1::thr-1")
        var alerts: [ThreadChromeAlert] = []

        let destinations = ThreadChromeDestinations.routed(
            through: navigator,
            thread: ref,
            client: spy,
            onAlert: { alerts.append($0) }
        )

        let openCUA = try XCTUnwrap(destinations.openComputerUseHistory)
        let follow = try XCTUnwrap(destinations.followThread)
        let stopFollow = try XCTUnwrap(destinations.stopFollowing)

        // Open Computer Use history navigates to settingsEnvironmentAgentBehavior with threadId & computerUse section
        openCUA()
        guard case .settingsPage(.settingsEnvironmentAgentBehavior, let params)? = navigator.path.last else {
            return XCTFail("Expected navigation to settingsEnvironmentAgentBehavior, got \(String(describing: navigator.path.last))")
        }
        XCTAssertEqual(params["environmentId"], "env-1")
        XCTAssertEqual(params["threadId"], "env-1::thr-1")
        XCTAssertEqual(params["section"], "computerUse")

        // Follow thread sends follow request to bot chat
        follow()
        try await waitUntil { spy.sentBotMessages.count == 1 }
        XCTAssertEqual(spy.sentBotMessages.first?.botID, "env-1::bot-main")
        XCTAssertTrue(spy.sentBotMessages.first?.text.contains("goat-thread://v1/thr-1") == true)

        // Stop following sends stop-following request to bot chat
        stopFollow()
        try await waitUntil { spy.sentBotMessages.count == 2 }
        XCTAssertTrue(spy.sentBotMessages.last?.text.lowercased().contains("stop following") == true)
        XCTAssertTrue(alerts.isEmpty)

        // ThreadHeaderLogic entries carry symbols for all 3 actions
        let snap = ThreadChromeSnapshot(
            threadID: "env-1::thr-1",
            canReadComputerUseHistory: true,
            followAvailable: true
        )
        let entries = ThreadHeaderLogic.threadActionEntries(
            snapshot: snap,
            layout: .phone,
            available: [.openComputerUseHistory, .followThread, .stopFollowing]
        )
        XCTAssertEqual(entries.map(\.id), ["input-history", "bot-follow", "bot-stop-following"])
        XCTAssertTrue(entries.allSatisfy { ($0.symbol?.isEmpty == false) })
    }

    // MARK: - 4. W5-P1-6: Message Menu & Bot Visual Reply Actions

    func testThreadMessagesAndBotVisualRepliesHaveTheirMenu() throws {
        let msgSource = try Self.readSource("Features/Threads/Detail/ThreadMessageComponents.swift")
        // A menu on a bubble takes the long press that selects words (Build 32).
        XCTAssertFalse(msgSource.contains(".contextMenu"), "A message must leave the long press to its text")
        XCTAssertTrue(msgSource.contains("MessageMoreMenu {"), "The actions are in the ellipsis menu")
        XCTAssertTrue(msgSource.contains("Select text"), "The menu must include Select text")

        let userActions = ThreadMessageContextMenuSpec.actions(
            role: .user,
            text: "Deploy build 20",
            hasFork: false,
            canRead: false,
            hasEditQueued: true,
            hasPromoteQueued: true,
            hasCancelQueued: true
        )
        XCTAssertTrue(userActions.contains(.copy))
        XCTAssertTrue(userActions.contains(.selectText))
        XCTAssertTrue(userActions.contains(.share))
        XCTAssertTrue(userActions.contains(.copyPromptLink))
        XCTAssertTrue(userActions.contains(.editQueued))
        XCTAssertTrue(userActions.contains(.promoteQueued))
        XCTAssertTrue(userActions.contains(.cancelQueued))

        let assistantActions = ThreadMessageContextMenuSpec.actions(
            role: .assistant,
            text: "Build 20 passed all gates.",
            hasFork: true,
            canRead: true,
            hasEditQueued: false,
            hasPromoteQueued: false,
            hasCancelQueued: false
        )
        XCTAssertTrue(assistantActions.contains(.copy))
        XCTAssertTrue(assistantActions.contains(.selectText))
        XCTAssertTrue(assistantActions.contains(.share))
        XCTAssertTrue(assistantActions.contains(.fork))
        XCTAssertTrue(assistantActions.contains(.read))

        let botFeedSource = try Self.readSource("Features/Bots/Chat/GoatBotChatFeedViews.swift")
        let cardReplyStart = try XCTUnwrap(botFeedSource.range(of: "if let parts = viewModel.cardReplies[row.id]"))
        let elseRange = try XCTUnwrap(botFeedSource.range(of: "} else {", range: cardReplyStart.upperBound..<botFeedSource.endIndex))
        let visualReplyBranch = String(botFeedSource[cardReplyStart.lowerBound..<elseRange.lowerBound])
        XCTAssertTrue(
            visualReplyBranch.contains(".goatBotMessageActions("),
            "Bot visual card replies must attach .goatBotMessageActions"
        )
        XCTAssertEqual(GoatBotBotReplyView.visualReplyActionText(rowText: "  Card summary  "), "Card summary")
    }

    // MARK: - 5. W5-P1-8 & W5-P2-2: Settings Mount & Dead-View Cleanup

    func testSettingsPageRegistryMountsComputerUseAndSkillsView() throws {
        let spy = W5BHeaderActionSpyClient()
        let context = SettingsPageContext(
            client: spy,
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .preview,
            machines: { [SettingsMachineRecord(id: "env-1", label: "Studio", status: .online)] }
        )
        let destinations = SettingsPageDestinations.live(context)
        XCTAssertTrue(destinations.canOpen(.settingsEnvironmentAgentBehavior))
        XCTAssertNotNil(
            SettingsPageDestinations.makeComputerUseAndSkillsViewModel(
                context: context,
                request: SettingsRouteRequest(
                    .settingsEnvironmentAgentBehavior,
                    params: ["environmentId": "env-1", "threadId": "env-1::thr-1", "section": "computerUse"]
                )
            )
        )
        let registrySource = try Self.readSource("Features/Settings/SettingsPageRegistry.swift")
        XCTAssertTrue(
            registrySource.contains("SettingsComputerUseAndSkillsView"),
            "SettingsPageRegistry must mount SettingsComputerUseAndSkillsView"
        )
    }

    func testDeadQueuedMessageStatusViewRemovedWhileLiveHelpersRemain() throws {
        let source = try Self.readSource("Features/Threads/Detail/QueuedMessageStatusView.swift")
        XCTAssertFalse(
            source.contains("struct QueuedMessageStatusView"),
            "Truly unreferenced dead QueuedMessageStatusView must be removed"
        )
        XCTAssertTrue(source.contains("enum QueuedMessagePresentation"))
        XCTAssertTrue(source.contains("struct QueuedMessageWaitReasonView"))
    }

    // MARK: - 6. C-Gate Round 1 Regression Proofs (P0-1..P2-3)

    func testCGateP01RemoteTargetLocalThreadOmitsMachine() {
        // Thread living on remote machine M relayed via paired host P must omit `machine` when targeting M
        XCTAssertNil(
            ComposerContextWireSerializer.resolveRemoteMachine(
                remoteMachineNodeID: "mac-remote",
                remoteMachineName: "Mac Remote",
                transportEnvironmentID: "mac-paired",
                transportLabel: "Mac Paired",
                targetEnvironmentID: "mac-remote"
            )
        )
        // Thread living on paired host P when targeting M DOES emit machine P
        let resolved = ComposerContextWireSerializer.resolveRemoteMachine(
            remoteMachineNodeID: nil,
            remoteMachineName: nil,
            transportEnvironmentID: "mac-paired",
            transportLabel: "Mac Paired",
            targetEnvironmentID: "mac-remote"
        )
        XCTAssertEqual(resolved, ComposerContextWireMachine(nodeID: "mac-paired", name: "Mac Paired"))
    }

    func testCGateP02BotTargetBridgeRetainsAcrossRetryAndClearsSourceBubbleOnSuccess() async throws {
        let target = GoatBotComposerTarget(botID: "env-1::bot-shuffle", name: "셔플")
        let key = "test-retry-\(UUID().uuidString)"
        GoatBotPendingSendTargetBridge.shared.register(target, clientKey: key)
        XCTAssertEqual(GoatBotPendingSendTargetBridge.shared.peek(clientKey: key), target)
        // Second peek (simulated retry after transient failure) still finds the target!
        XCTAssertEqual(GoatBotPendingSendTargetBridge.shared.peek(clientKey: key), target)
        GoatBotPendingSendTargetBridge.shared.remove(clientKey: key)
        XCTAssertNil(GoatBotPendingSendTargetBridge.shared.peek(clientKey: key))

        // Cross-bot send removes temporary optimistic bubble from source chat upon success
        let main = GoatBotFullBot(
            id: "env-1::bot-main", name: "GOAT Bot", machineName: "Studio", machineID: "env-1",
            isConnected: true, chats: [GoatBotChat(id: "chat-main", title: "GOAT Bot")], isMain: true
        )
        let shuffle = GoatBotFullBot(
            id: "env-1::bot-shuffle", name: "셔플", machineName: "Studio", machineID: "env-1",
            isConnected: true, chats: [GoatBotChat(id: "chat-shuffle", title: "셔플")], isMain: false
        )
        let service = ScriptedGoatBotService(bots: [main, shuffle])
        let vm = await GoatBotFullTestHarness.loaded(service)
        let initialRowIDs = vm.rows.map(\.id)
        vm.composerText = "@셔플 요약해줘"
        vm.sendWithComposerTriggers()
        try await waitUntil { vm.rows.map(\.id) == initialRowIDs }
        let sentCount = await service.count("send")
        XCTAssertEqual(sentCount, 1)
    }

    func testCGateP11SerializerDisambiguatesMentionIDsValidatesMachineRefAndStripsUnknownContext() throws {
        // Colliding bundle IDs: com.foo.bar vs com_foo_bar must get distinct mentionIds
        let text = "[App1](goat-context://v1/app/com.foo.bar) [App2](goat-context://v1/app/com_foo_bar) [Secret](goat-context://v1/unknown/xyz)"
        let prepared = ComposerContextWireSerializer.prepareForSend(text: text)
        XCTAssertEqual(prepared.typedRecords.count, 2)
        XCTAssertNotEqual(prepared.typedRecords[0].mentionID, prepared.typedRecords[1].mentionID)
        XCTAssertFalse(prepared.text.contains("goat-context://"))
        XCTAssertTrue(prepared.text.contains("[@App1](app:com.foo.bar)"))
        XCTAssertTrue(prepared.text.contains("[@App2](app:com_foo_bar)"))
        XCTAssertTrue(prepared.text.contains("Secret"))

        // MachineRef rejects non-alphanumeric leading char and strips U+2028/U+2029
        XCTAssertNil(ComposerContextWireMachine(nodeID: "-bad-leading", name: "Bad").wireObject)
        XCTAssertNil(ComposerContextWireMachine(nodeID: ".bad-dot", name: "Bad").wireObject)
        let cleanMachine = try XCTUnwrap(ComposerContextWireMachine(nodeID: "mac-1", name: "Studio\u{2028}Pro").wireObject)
        XCTAssertEqual(cleanMachine["name"] as? String, "StudioPro")

        // Title seed strips raw goat-context:// app link to plain label
        XCTAssertEqual(
            ComposerContextWireSerializer.plainTextForTitleSeed("Check [Safari](goat-context://v1/app/com.apple.Safari)"),
            "Check Safari"
        )

        // App candidate escapes parentheses in bundle ID
        let parenApp = NewTaskComposerTriggerLogic.appCandidates([NewTaskMentionApp(bundleID: "App(1)", name: "MyApp")])
        XCTAssertEqual(parenApp.first?.action, .insert("[MyApp](goat-context://v1/app/App%281%29)"))
    }

    func testCGateP12SingleBotUnknownHandleAndSlashSkillPrefix() async throws {
        let singleMain = GoatBotFullBot(
            id: "env-1::bot-main", name: "GOAT Bot", machineName: "Studio", machineID: "env-1",
            isConnected: true, chats: [GoatBotChat(id: "chat-main", title: "GOAT Bot")], isMain: true
        )
        let service = ScriptedGoatBotService(bots: [singleMain])
        let vm = await GoatBotFullTestHarness.loaded(service)
        vm.composerText = "@ghost hello"
        vm.sendWithComposerTriggers()
        XCTAssertEqual(vm.unknownBotHandle, "@ghost")
        let sentCount = await service.count("send")
        XCTAssertEqual(sentCount, 0)

        // /skill: and /skill:dev match skills
        let sources = GoatBotTriggerSources(
            machines: [],
            threads: [],
            skills: [GoatBotTriggerSkill(name: "dev-design", description: "UI polish")]
        )
        let slashSkill = try XCTUnwrap(goatBotExtractTrigger(text: "/skill:", cursorUTF16: 7))
        let items = goatBotSuggestions(trigger: slashSkill, sources: sources, canClear: true)
        XCTAssertEqual(items.map(\.insert), ["$dev-design"])
    }

    func testCGateP13AndP14SameMachineFollowOnlyAndPerSectionSettingsErrors() async throws {
        // Cross-machine bot must never be chosen when thread's machine has no bot
        let registry = GoatDestinationRegistry()
        for name: GoatRouteName in [.thread, .goatBot] { registry.register(name) { _ in AnyView(EmptyView()) } }
        let nav = GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
        let spy = W5BHeaderActionSpyClient()
        let otherMachineRef = GoatThreadRef(environmentId: "env-other", threadId: "env-other::thr-9")
        var alerts: [ThreadChromeAlert] = []
        let dest = ThreadChromeDestinations.routed(through: nav, thread: otherMachineRef, client: spy, onAlert: { alerts.append($0) })
        let follow = try XCTUnwrap(dest.followThread)
        follow()
        try await waitUntil { !alerts.isEmpty }
        XCTAssertEqual(spy.sentBotMessages.count, 0)

        // SettingsSecondaryOpsViewModel: rescanGlobalSkills must NOT clobber computerUseError
        let failingClient = W5BSectionErrorSpyClient()
        let opsVM = SettingsSecondaryOpsViewModel(environmentID: "env-1", threadID: "thr-1", client: failingClient)
        await opsVM.loadComputerUseApps()
        XCTAssertNotNil(opsVM.computerUseError)
        await opsVM.rescanGlobalSkills()
        XCTAssertNotNil(opsVM.computerUseError, "rescanGlobalSkills must never wipe computerUseError")
        XCTAssertNil(opsVM.globalSkillsError)
    }

    func testCGateR2DesktopAppsUnavailableReasonEnumAndFailedCrossBotLifecycle() async throws {
        // Exact Rust DesktopAppsUnavailableReason wire values map to human copy (never leak snake_case)
        let reasons: [(String, String)] = [
            ("computer_use_disabled", "turned off"),
            ("unsupported_platform", "not supported"),
            ("permissions_needed", "Screen Recording"),
            ("helper_unavailable", "helper is unavailable"),
        ]
        for (wire, expectedFragment) in reasons {
            let listing = LiveGoatCoreClient.parseDesktopAppsListing(
                from: #"{"desktopApps":{"computerUseEnabled":true,"unavailableReason":"\#(wire)","apps":[]}}"#
            )
            let message = try XCTUnwrap(listing.unavailableReason)
            XCTAssertFalse(message.contains("_"), "Must never leak raw snake_case wire token \(wire)")
            XCTAssertTrue(message.contains(expectedFragment), "Expected \(expectedFragment) in \(message)")
        }

        // Failed cross-bot send: Edit restores "To <bot>" chip & removes bridge entry; Discard clears bridge entry
        let main = GoatBotFullBot(
            id: "env-1::bot-main", name: "GOAT Bot", machineName: "Studio", machineID: "env-1",
            isConnected: true, chats: [GoatBotChat(id: "chat-main", title: "GOAT Bot")], isMain: true
        )
        let shuffle = GoatBotFullBot(
            id: "env-1::bot-shuffle", name: "셔플", machineName: "Studio", machineID: "env-1",
            isConnected: true, chats: [GoatBotChat(id: "chat-shuffle", title: "셔플")], isMain: false
        )
        let service = ScriptedGoatBotService(bots: [main, shuffle])
        await service.setError("send", GoatCoreError.rpcFailure(message: "temporary error"))
        let vm = await GoatBotFullTestHarness.loaded(service)
        vm.composerText = "@셔플 다시 보내기"
        vm.sendWithComposerTriggers()
        func hasFailedLocalBotRow() -> Bool {
            vm.rows.contains { row in
                guard row.id.hasPrefix("local-bot-") else { return false }
                if case .failed = row.delivery { return true }
                return false
            }
        }
        try await waitUntil { hasFailedLocalBotRow() }
        let failedRow = try XCTUnwrap(vm.rows.first(where: { $0.id.hasPrefix("local-bot-") }))
        XCTAssertNotNil(GoatBotPendingSendTargetBridge.shared.peek(clientKey: failedRow.id))

        // Edit restores "To 셔플" chip and clears bridge
        vm.editTriggerAware(rowID: failedRow.id)
        XCTAssertEqual(vm.addressedBotTarget?.name, "셔플")
        XCTAssertEqual(vm.composerText, "다시 보내기")
        XCTAssertNil(GoatBotPendingSendTargetBridge.shared.peek(clientKey: failedRow.id))

        // Retry after failure removes temporary bubble cleanly once service recovers
        let initialRowIDs = vm.rows.map(\.id)
        vm.sendWithComposerTriggers()
        try await waitUntil { hasFailedLocalBotRow() }
        let failedForRetry = try XCTUnwrap(vm.rows.first(where: { $0.id.hasPrefix("local-bot-") }))
        await service.setError("send", nil)
        vm.retryTriggerAware(rowID: failedForRetry.id)
        try await waitUntil { vm.rows.map(\.id) == initialRowIDs }
        XCTAssertNil(GoatBotPendingSendTargetBridge.shared.peek(clientKey: failedForRetry.id))

        // Discard clears pending bridge entry
        await service.setError("send", GoatCoreError.rpcFailure(message: "offline"))
        vm.composerText = "@셔플 버리기"
        vm.sendWithComposerTriggers()
        try await waitUntil { hasFailedLocalBotRow() }
        let failedForDiscard = try XCTUnwrap(vm.rows.first(where: { $0.id.hasPrefix("local-bot-") }))
        XCTAssertNotNil(GoatBotPendingSendTargetBridge.shared.peek(clientKey: failedForDiscard.id))
        vm.discardTriggerAware(rowID: failedForDiscard.id)
        XCTAssertNil(GoatBotPendingSendTargetBridge.shared.peek(clientKey: failedForDiscard.id))
    }

    private func waitUntil(
        timeout: Duration = .seconds(2),
        condition: @escaping @MainActor () -> Bool
    ) async throws {
        let deadline = ContinuousClock.now + timeout
        while !condition() {
            if ContinuousClock.now >= deadline {
                XCTFail("Timed out waiting for condition")
                return
            }
            await Task.yield()
        }
    }
}

private final class W5BHeaderActionSpyClient: GoatCoreClientForwarding, GoatSecondarySettingsClientProtocol, GoatBotClientCalls, @unchecked Sendable {
    private let base = PreviewGoatCoreClient()
    private let spyLock = NSLock()
    private var _sentBotMessages: [(botID: String, chatID: String, text: String)] = []

    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }

    var sentBotMessages: [(botID: String, chatID: String, text: String)] {
        spyLock.withLock { _sentBotMessages }
    }

    func rotateWebhookToken(environmentID: String, scheduledTaskID: String) async throws -> GoatScheduledTaskWebhookRotationResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "rotateWebhookToken")
    }
    func listWebhookDeliveries(environmentID: String, scheduledTaskID: String, deliveryID: String?) async throws -> [WebhookDeliveryRecord] { [] }
    func replayWebhookDelivery(environmentID: String, scheduledTaskID: String, deliveryID: String) async throws -> WebhookDeliveryActionResult {
        WebhookDeliveryActionResult(deliveryID: deliveryID)
    }
    func testWebhookTask(environmentID: String, scheduledTaskID: String, body: String?) async throws -> WebhookDeliveryActionResult {
        WebhookDeliveryActionResult(deliveryID: "d1")
    }
    func listAppEventCatalog(environmentID: String) async throws -> [AppEventCatalogRecord] { [] }
    func listAppEventAttempts(environmentID: String, scheduledTaskID: String) async throws -> [AppEventAttemptRecord] { [] }
    func testAppEventTask(environmentID: String, scheduledTaskID: String, text: String?) async throws -> AppEventAttemptRecord {
        AppEventAttemptRecord(id: "a1", taskID: scheduledTaskID, provider: "test", eventType: "test", receivedAt: "", outcome: "ok", summary: text)
    }
    func listComputerUseApps(threadID: String) async throws -> ComputerUseAppsSnapshot {
        ComputerUseAppsSnapshot(threadID: threadID, apps: ["Safari"])
    }
    func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot {
        ComputerUseControlSnapshot(emergencyStopped: false, reason: nil, stoppedAtMs: nil)
    }
    func revokeComputerUseApp(threadID: String, app: String) async throws -> ComputerUseAppsSnapshot {
        ComputerUseAppsSnapshot(threadID: threadID, apps: [])
    }
    func rescanGlobalSkills(environmentID: String, threadID: String?, cwd: String?, includeBuiltIn: Bool?) async throws -> GlobalSkillsInventorySnapshot {
        GlobalSkillsInventorySnapshot(globalSkillsDir: "/skills", skills: [])
    }
    func listBotNotes(environmentID: String, botID: String) async throws -> BotNotesSnapshot {
        BotNotesSnapshot(revision: "1", notes: [], truncated: false)
    }
    func writeBotNotes(environmentID: String, botID: String, text: String, expectedRevision: String?) async throws -> BotNotesSnapshot {
        BotNotesSnapshot(revision: "2", notes: [], truncated: false)
    }
    func fleetUpdateCheck(environmentID: String, includeRuntimes: Bool?, force: Bool?, hosts: [String]?) async throws -> FleetUpdateCheckSnapshot {
        FleetUpdateCheckSnapshot(checkedAt: "", checkingMore: false, timedOutHosts: [], hostErrorCount: 0, serverUpdateCount: 0, runtimeUpdateCount: 0)
    }

    func goatBotList() async throws -> [GoatBotFullBot] {
        [
            GoatBotFullBot(
                id: "env-1::bot-main",
                name: "GOAT Bot",
                machineName: "Studio",
                machineID: "env-1",
                isConnected: true,
                chats: [GoatBotChat(id: "chat-main", title: "GOAT Bot")],
                isMain: true
            ),
        ]
    }

    func goatBotSend(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String) async throws {
        spyLock.withLock {
            _sentBotMessages.append((botID: botID, chatID: chatID, text: text))
        }
    }
}

private final class W5BSectionErrorSpyClient: GoatSecondarySettingsClientProtocol, Sendable {
    func rotateWebhookToken(environmentID: String, scheduledTaskID: String) async throws -> GoatScheduledTaskWebhookRotationResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "rotateWebhookToken")
    }
    func listWebhookDeliveries(environmentID: String, scheduledTaskID: String, deliveryID: String?) async throws -> [WebhookDeliveryRecord] { [] }
    func replayWebhookDelivery(environmentID: String, scheduledTaskID: String, deliveryID: String) async throws -> WebhookDeliveryActionResult {
        WebhookDeliveryActionResult(deliveryID: deliveryID)
    }
    func testWebhookTask(environmentID: String, scheduledTaskID: String, body: String?) async throws -> WebhookDeliveryActionResult {
        WebhookDeliveryActionResult(deliveryID: "d1")
    }
    func listAppEventCatalog(environmentID: String) async throws -> [AppEventCatalogRecord] { [] }
    func listAppEventAttempts(environmentID: String, scheduledTaskID: String) async throws -> [AppEventAttemptRecord] { [] }
    func testAppEventTask(environmentID: String, scheduledTaskID: String, text: String?) async throws -> AppEventAttemptRecord {
        AppEventAttemptRecord(id: "a1", taskID: scheduledTaskID, provider: "test", eventType: "test", receivedAt: "", outcome: "ok", summary: text)
    }
    func listComputerUseApps(threadID: String) async throws -> ComputerUseAppsSnapshot {
        throw GoatCoreError.rpcFailure(message: "Computer Use unavailable")
    }
    func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot {
        ComputerUseControlSnapshot(emergencyStopped: false, reason: nil, stoppedAtMs: nil)
    }
    func revokeComputerUseApp(threadID: String, app: String) async throws -> ComputerUseAppsSnapshot {
        ComputerUseAppsSnapshot(threadID: threadID, apps: [])
    }
    func rescanGlobalSkills(environmentID: String, threadID: String?, cwd: String?, includeBuiltIn: Bool?) async throws -> GlobalSkillsInventorySnapshot {
        GlobalSkillsInventorySnapshot(globalSkillsDir: "/skills", skills: [])
    }
    func listBotNotes(environmentID: String, botID: String) async throws -> BotNotesSnapshot {
        BotNotesSnapshot(revision: "1", notes: [], truncated: false)
    }
    func writeBotNotes(environmentID: String, botID: String, text: String, expectedRevision: String?) async throws -> BotNotesSnapshot {
        BotNotesSnapshot(revision: "2", notes: [], truncated: false)
    }
    func fleetUpdateCheck(environmentID: String, includeRuntimes: Bool?, force: Bool?, hosts: [String]?) async throws -> FleetUpdateCheckSnapshot {
        FleetUpdateCheckSnapshot(checkedAt: "", checkingMore: false, timedOutHosts: [], hostErrorCount: 0, serverUpdateCount: 0, runtimeUpdateCount: 0)
    }
}
