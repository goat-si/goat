import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 20 Wave-5A (`iOS-20-W5A`) red-first regression & parity suite covering:
/// - W5-P0-1: `$` Skills trigger, 30s TTL `rescanGlobalSkills` + provider + built-in skills, EN/KO copy
/// - W5-P0-3: `@` full mention menu (all 4 categories + capabilities + `@app:` + `@skill:` + `@thread:` + `@file:`)
/// - W5-P0-4: `ComposerContextSerializer` (`contextRecords` + `<goat_context version="1">`) on `send_input` & `create_side_chat` + chips
/// - W5-P0-6: `/` full slash menu (`HostFrame::Providers` `slashCommands` + `/skill:<name>` + `providerOffersPlan` + `reservesFork`)
/// - W5-P1-2: `prompt_suggestion` HostFrame + per-`sourceRunId` dismissal + 32pt chip gating + clipboard image paste
final class Build20ComposerTriggersW5ATests: XCTestCase {

    // MARK: - W5-P0-1: `$` Skills Trigger & 30s TTL Catalog

    @MainActor
    func testSkillCatalogCacheRespects30sTTLAndMergesProviderAndBuiltInSkills() async throws {
        var now = Date(timeIntervalSince1970: 1_700_000_000)
        var rpcCalls = 0
        let cache = ComposerSkillCatalogCache(ttlSeconds: 30, clock: { now })
        let providerSkills = [
            LiveProviderSkillRecord(
                name: "review-pr",
                displayName: "Review PR",
                description: "Inspect pull request diffs",
                shortDescription: "Review PR diffs",
                path: "/repo/.agents/skills/review-pr/SKILL.md",
                scope: "repo",
                enabled: true,
                userInvocable: true,
                providerInstanceID: "codex-1",
                driver: "codex"
            ),
            LiveProviderSkillRecord(
                name: "hidden-agent-only",
                displayName: "Hidden",
                description: "Agent only",
                shortDescription: nil,
                path: "/repo/.agents/skills/hidden/SKILL.md",
                scope: "repo",
                enabled: true,
                userInvocable: false,
                providerInstanceID: "codex-1",
                driver: "codex"
            ),
        ]

        let first = try await cache.loadSkills(
            environmentID: "env-1",
            cwd: "/workspace/goat",
            providerSkills: providerSkills,
            fetchGlobal: {
                rpcCalls += 1
                return [
                    GlobalSkillRecord(
                        name: "cxc-loop",
                        path: "/Users/jun/.agents/skills/cxc-loop/SKILL.md",
                        scope: "global",
                        enabled: true,
                        displayName: "CXC Loop",
                        description: "PABCD completion loop"
                    ),
                    GlobalSkillRecord(
                        name: "goat-discipline",
                        path: "/Users/jun/.agents/skills/goat-discipline/SKILL.md",
                        scope: "goat",
                        enabled: true,
                        displayName: "Custom Discipline",
                        description: "Override built-in discipline"
                    ),
                    GlobalSkillRecord(
                        name: "disabled-skill",
                        path: "/Users/jun/.agents/skills/disabled/SKILL.md",
                        scope: "global",
                        enabled: false,
                        displayName: "Disabled",
                        description: "Should be filtered"
                    ),
                ]
            }
        )

        XCTAssertEqual(rpcCalls, 1)
        let names = first.map(\.name)
        XCTAssertTrue(names.contains("cxc-loop"))
        XCTAssertTrue(names.contains("review-pr"))
        XCTAssertTrue(names.contains("goat-discipline"))
        XCTAssertTrue(names.contains("browser"), "Built-in provider skills must append after user/provider skills")
        XCTAssertFalse(names.contains("disabled-skill"), "Disabled skills must be excluded")
        XCTAssertFalse(names.contains("hidden-agent-only"), "userInvocable == false skills must be excluded")
        let discipline = try XCTUnwrap(first.first(where: { $0.name == "goat-discipline" }))
        XCTAssertEqual(discipline.description, "Override built-in discipline", "User/global skill must win over built-in duplicate")

        // Within 30s TTL -> cached, no second RPC.
        now = now.addingTimeInterval(15)
        _ = try await cache.loadSkills(
            environmentID: "env-1",
            cwd: "/workspace/goat",
            providerSkills: providerSkills,
            fetchGlobal: {
                rpcCalls += 1
                return []
            }
        )
        XCTAssertEqual(rpcCalls, 1, "Cache hit within 30s TTL must not trigger rescan_global_skills")

        // Past 30s TTL -> refreshes.
        now = now.addingTimeInterval(20)
        _ = try await cache.loadSkills(
            environmentID: "env-1",
            cwd: "/workspace/goat",
            providerSkills: providerSkills,
            fetchGlobal: {
                rpcCalls += 1
                return []
            }
        )
        XCTAssertEqual(rpcCalls, 2, "Expired 30s TTL must trigger fresh rescan_global_skills")
    }

    func testDollarTriggerDetectsSkillsIgnoresCurrencyAndFormatsEnKoCopy() throws {
        XCTAssertNil(ComposerSkillMenuLogic.skillTrigger(text: "costs $100 today", cursorUTF16: 10))
        XCTAssertNil(ComposerSkillMenuLogic.skillTrigger(text: "```\n$cxc\n```", cursorUTF16: 8))

        let trigger = try XCTUnwrap(ComposerSkillMenuLogic.skillTrigger(text: "run $cxc", cursorUTF16: 8))
        XCTAssertEqual(trigger.kind, .skill)
        XCTAssertEqual(trigger.query, "cxc")

        let entries = [
            ComposerSkillEntry(
                name: "cxc-loop",
                displayName: "CXC Loop",
                description: "PABCD loop",
                scope: "global",
                path: "/global/cxc-loop/SKILL.md"
            ),
            ComposerSkillEntry(
                name: "goat-discipline",
                displayName: "GOAT Discipline",
                description: "Proof before claiming",
                scope: "builtin",
                path: "goat:builtin/goat-discipline"
            ),
        ]

        let rows = ComposerSkillMenuLogic.rows(trigger: trigger, skills: entries, locale: Locale(identifier: "en_US"))
        XCTAssertEqual(rows.map(\.id), ["skill:cxc-loop"])
        XCTAssertEqual(rows.first?.action, .insert("$cxc-loop"))
        XCTAssertEqual(rows.first?.trailingBadge, "Global")

        let koRows = ComposerSkillMenuLogic.rows(
            trigger: ComposerTrigger(kind: .skill, query: "", rangeStart: 0, rangeEnd: 1),
            skills: entries,
            locale: Locale(identifier: "ko_KR")
        )
        XCTAssertEqual(koRows.first?.trailingBadge, "전역")
        XCTAssertEqual(koRows.last?.trailingBadge, "내장")

        let applied = applyComposerTriggerAction(try XCTUnwrap(rows.first?.action), trigger: trigger, text: "run $cxc")
        XCTAssertEqual(applied.text, "run $cxc-loop ")

        let source = try ComposerSourceScan.composerSources()
        XCTAssertTrue(source.contains("ComposerSkillMenu("), "ThreadComposerBarView must mount ComposerSkillMenu")
    }

    // MARK: - W5-P0-3: `@` Full Mention Menu

    func testBareAtShowsAllFourCategoriesAndThreeCapabilitiesWithCanonicalPhoneURI() throws {
        XCTAssertTrue(ComposerMentionSource.unsupportedCategoryIDs.isEmpty)

        let trigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: "@", cursorUTF16: 1))
        let candidates = ComposerMentionSource.capabilityCandidates(computerUnavailableReason: nil)
        let rows = ComposerMentionSource.rows(trigger: trigger, candidates: candidates)

        let capabilityIDs = rows.filter { $0.section == "Capabilities" }.map(\.id)
        let categoryIDs = rows.filter { $0.section == "Categories" }.map(\.id)
        XCTAssertEqual(capabilityIDs, ["capability:computer-use", "capability:browser", "capability:phone"])
        XCTAssertEqual(categoryIDs, ["category:skill", "category:app", "category:file", "category:thread"])
        XCTAssertEqual(
            candidates.first(where: { $0.id == "capability:phone" })?.action,
            .insert("[Phone](goat-context://v1/phone-capability/capability_phone)")
        )
    }

    func testAtAppNeverFetchesOnBareAtAndEncodesCanonicalHexAppContextID() throws {
        let bare = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: "@", cursorUTF16: 1))
        XCTAssertFalse(ComposerMentionSource.shouldFetchApps(for: bare), "Bare @ must NEVER fetch CUA desktop apps")

        let fileTrig = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: "@file:foo", cursorUTF16: 9))
        XCTAssertFalse(ComposerMentionSource.shouldFetchApps(for: fileTrig))

        let appTrig = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: "@app:", cursorUTF16: 5))
        XCTAssertTrue(ComposerMentionSource.shouldFetchApps(for: appTrig))

        let typed = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: "@saf", cursorUTF16: 4))
        XCTAssertTrue(ComposerMentionSource.shouldFetchApps(for: typed))

        let safari = ComposerDesktopAppItem(
            id: "com.apple.Safari",
            name: "Safari",
            bundleID: "com.apple.Safari",
            aliases: ["Safari", "사파리", "com.apple.Safari"],
            running: true,
            alwaysAllowed: true
        )
        let oversized = ComposerDesktopAppItem(
            id: String(repeating: "x", count: 80),
            name: "Oversized",
            bundleID: nil,
            aliases: [],
            running: true,
            alwaysAllowed: false
        )
        let candidates = ComposerMentionSource.appCandidates([safari, oversized])
        XCTAssertEqual(candidates.count, 1, "App IDs exceeding 61 UTF-8 bytes must be excluded")
        let expectedContextID = try XCTUnwrap(ComposerContextSerializer.appContextID(forAppID: "com.apple.Safari"))
        XCTAssertEqual(candidates[0].action, .insert("[Safari](goat-context://v1/capability/\(expectedContextID))"))
        XCTAssertEqual(ComposerContextSerializer.appID(fromContextID: expectedContextID), "com.apple.Safari")
    }

    // MARK: - W5-P0-4: `contextRecords` & `<goat_context version="1">` + Visible Chips

    func testContextSerializerProducesCanonicalRecordsAndEnvelopeOutsideCodeFences() throws {
        let safariCtxID = try XCTUnwrap(ComposerContextSerializer.appContextID(forAppID: "com.apple.Safari"))
        let draft = """
        Check [Computer](goat-context://v1/capability/capability_computer-use), \
        [Browser](goat-context://v1/capability/capability_browser), \
        [Phone](goat-context://v1/phone-capability/capability_phone), \
        [Safari](goat-context://v1/capability/\(safariCtxID)), \
        and [Fix Auth](goat-thread://v1/thr-abc).
        ```
        [Browser](goat-context://v1/capability/capability_browser)
        [Ignored](goat-thread://v1/thr-ignored)
        ```
        Inline `[Phone](goat-context://v1/phone-capability/capability_phone)` stays literal.
        """

        let prepared = ComposerContextSerializer.prepareForSend(text: draft, currentEnvironmentID: "env-local")

        // Structured Rust contextRecords carry app + thread (never capabilities, never fenced code).
        XCTAssertEqual(prepared.contextRecords.count, 2)
        let appRec = try XCTUnwrap(prepared.contextRecords.first { $0.kind == .app })
        XCTAssertEqual(appRec.appBundleID, "com.apple.Safari")
        XCTAssertEqual(appRec.name, "Safari")
        let threadRec = try XCTUnwrap(prepared.contextRecords.first { $0.kind == .thread })
        XCTAssertEqual(threadRec.threadID, "thr-abc")
        XCTAssertEqual(threadRec.title, "Fix Auth")
        XCTAssertNil(threadRec.machine, "Local thread record must omit machine field")

        // Wire JSON matches crates/goat2-contracts/src/context.rs
        let wire = prepared.wireContextRecords
        XCTAssertEqual(wire.count, 2)
        XCTAssertEqual(wire[0]["kind"] as? String, "app")
        XCTAssertEqual(wire[0]["appBundleId"] as? String, "com.apple.Safari")
        XCTAssertEqual(wire[1]["kind"] as? String, "thread")
        XCTAssertEqual(wire[1]["threadId"] as? String, "thr-abc")
        XCTAssertNil(wire[1]["machine"])

        // Capability markers & `<goat_context version="1">` envelope
        XCTAssertTrue(prepared.text.contains("[Capability: Computer; ref=capability_computer-use]"))
        XCTAssertTrue(prepared.text.contains("[Capability: Browser; ref=capability_browser]"))
        XCTAssertTrue(prepared.text.contains("[Capability: Phone; ref=capability_phone]"))
        XCTAssertTrue(prepared.text.contains("[@Safari](app:com.apple.Safari)"))
        XCTAssertTrue(prepared.text.contains("[Thread: Fix Auth](thread:thr-abc)"))
        XCTAssertTrue(prepared.text.contains(#"<goat_context version="1">"#))
        XCTAssertTrue(prepared.text.contains(#"<context kind="capability" id="capability_computer-use">"#))
        XCTAssertTrue(prepared.text.contains(#"<context kind="capability" id="capability_browser">"#))
        XCTAssertTrue(prepared.text.contains(#"<context kind="capability" id="capability_phone">"#))
        XCTAssertTrue(prepared.text.contains("</goat_context>"))
        // Fenced and inline code preserved verbatim
        XCTAssertTrue(prepared.text.contains("[Ignored](goat-thread://v1/thr-ignored)"))
        XCTAssertTrue(prepared.text.contains("Inline `[Phone](goat-context://v1/phone-capability/capability_phone)` stays literal."))
    }

    func testContextChipsExtractionAndRemovalUsesGoatContextChipIconKind() throws {
        let safariCtxID = try XCTUnwrap(ComposerContextSerializer.appContextID(forAppID: "com.apple.Safari"))
        let draft = "[Computer](goat-context://v1/capability/capability_computer-use) [Phone](goat-context://v1/phone-capability/capability_phone) [Safari](goat-context://v1/capability/\(safariCtxID)) [Auth](goat-thread://v1/thr-1) hello"
        let chips = ComposerContextSerializer.extractChips(from: draft)
        XCTAssertEqual(chips.map(\.iconKind), [.monitor, .smartphone, .monitor, .messagesSquare])
        XCTAssertEqual(chips.map(\.label), ["Computer", "Phone", "Safari", "Auth"])

        let afterRemoval = ComposerContextSerializer.removingChip(chips[1], from: draft)
        XCTAssertFalse(afterRemoval.contains("capability_phone"))
        XCTAssertTrue(afterRemoval.contains("capability_computer-use"))
        XCTAssertTrue(afterRemoval.contains("hello"))
    }

    // MARK: - W5-P0-6: `/` Full Slash Menu (`HostFrame::Providers` + `/skill:` + gates)

    func testProvidersFrameParsesSlashCommandsWorkspaceSnapshotsSkillsAndPlanFlag() throws {
        let store = LiveHostCatalogStore()
        let frame: [String: Any] = [
            "type": "providers",
            "providers": [
                [
                    "instanceId": "claude-1",
                    "driver": "claude",
                    "displayName": "Claude Code",
                    "enabled": true,
                    "showInteractionModeToggle": true,
                    "planMode": ["supported": true],
                    "slashCommands": [
                        ["name": "compact", "description": "Compact conversation"],
                        ["name": "cost", "description": "Show token cost"],
                    ],
                    "probe": [
                        "models": [
                            ["slug": "claude-sonnet-4-6", "name": "Sonnet 4.6"],
                        ],
                        "slashCommands": [
                            ["name": "review", "description": "Review changes"],
                        ],
                        "skills": [
                            ["name": "cxc-loop", "description": "Loop", "path": "/s/cxc-loop", "enabled": true],
                        ],
                    ],
                    "workspaceSnapshots": [
                        [
                            "cwd": "/repo/goat",
                            "checkedAt": "2026-12-21T00:00:00Z",
                            "slashCommands": [
                                ["name": "compact", "description": "Compact conversation"],
                                ["name": "ws-cmd", "description": "Workspace command"],
                            ],
                            "slashCommandsPending": false,
                            "skills": [
                                ["name": "goat2", "description": "GOAT 2 dev skill", "path": "/repo/goat/.agents/skills/goat2", "scope": "repo", "enabled": true],
                            ],
                        ],
                    ],
                ],
            ],
        ]

        let changed = store.updateProviders(from: frame, environmentID: "env-1")
        XCTAssertTrue(changed)

        let wsCommands = store.providerSlashCommands(
            environmentID: "env-1",
            providerInstanceID: "claude-1",
            driver: "claude",
            cwd: "/repo/goat"
        )
        XCTAssertEqual(wsCommands.map(\.name), ["compact", "ws-cmd"])

        let fallbackCommands = store.providerSlashCommands(
            environmentID: "env-1",
            providerInstanceID: "claude-1",
            driver: "claude",
            cwd: "/other/dir"
        )
        XCTAssertEqual(fallbackCommands.map(\.name), ["compact", "cost", "review"])

        let wsSkills = store.providerSkills(
            environmentID: "env-1",
            providerInstanceID: "claude-1",
            driver: "claude",
            cwd: "/repo/goat"
        )
        XCTAssertEqual(wsSkills.map(\.name), ["goat2"])
        XCTAssertTrue(store.providerOffersPlan(environmentID: "env-1", providerInstanceID: "claude-1", driver: "claude"))
    }

    func testSlashMenuAppendsSkillsDeduplicatesProviderCommandsAndRespectsReservesFork() {
        var ctx = ComposerSlashContext()
        ctx.canOpenStatus = true
        ctx.canOpenBoard = true
        ctx.offersFork = false
        ctx.reservesFork = true
        ctx.canClear = true
        ctx.atMessageStart = true
        ctx.providerCommands = [
            ComposerProviderSlashCommand(name: "fork", description: "Provider fork"),
            ComposerProviderSlashCommand(name: "compact", description: "Compact"),
            ComposerProviderSlashCommand(name: "cxc-loop", description: "Duplicate of skill"),
        ]
        ctx.skills = [
            ComposerSkillEntry(
                name: "cxc-loop",
                displayName: "CXC Loop",
                description: "PABCD loop",
                scope: "global",
                path: "/skills/cxc-loop"
            ),
        ]

        let allRows = ComposerSlashCommandCatalog.triggerRows(ctx, query: "")
        XCTAssertFalse(allRows.contains(where: { $0.id == "slash:fork" }), "reservesFork must suppress provider /fork")
        XCTAssertFalse(allRows.contains(where: { $0.id == "slash:cxc-loop" }), "Provider command matching a visible skill must be deduped")
        XCTAssertTrue(allRows.contains(where: { $0.id == "slash:compact" }))

        let skillRow = allRows.first(where: { $0.id == "skill:cxc-loop" })
        XCTAssertEqual(skillRow?.title, "/skill:cxc-loop")
        XCTAssertEqual(skillRow?.section, "Skills")
        XCTAssertEqual(skillRow?.action, .insert("$cxc-loop"))

        // `/sk` surfaces all skills (desktop/RN parity).
        let skRows = ComposerSlashCommandCatalog.triggerRows(ctx, query: "sk")
        XCTAssertTrue(skRows.contains(where: { $0.id == "skill:cxc-loop" }))

        // `/skill:cxc` filters to matching skills only.
        let explicitSkillRows = ComposerSlashCommandCatalog.triggerRows(ctx, query: "skill:cxc")
        XCTAssertEqual(explicitSkillRows.map(\.id), ["skill:cxc-loop"])
    }

    // MARK: - W5-P1-2: `prompt_suggestion` HostFrame & 32pt Chip + Clipboard Image Paste

    func testPromptSuggestionFrameStoresValidatesDismissesPerSourceRunIdAndClearsOnNull() throws {
        let store = ThreadPromptSuggestionStore()
        let frames = LiveGoatCoreClientFrames()
        frames.promptSuggestionStore = store

        // Valid frame stores suggestion.
        frames.handleInboundFrame(
            environmentID: "env-1",
            rawJSON: "",
            preParsedRoot: [
                "type": "prompt_suggestion",
                "subId": "sub-1",
                "threadId": "thr-1",
                "suggestion": [
                    "text": "Run the unit tests",
                    "sourceRunId": "run-10",
                    "generatedAt": "2026-12-21T19:00:00Z",
                ],
            ],
            machineNameLookup: { $0 }
        )
        let first = try XCTUnwrap(store.suggestion(environmentID: "env-1", threadID: "thr-1"))
        XCTAssertEqual(first.text, "Run the unit tests")
        XCTAssertEqual(first.sourceRunID, "run-10")

        // Dismiss for run-10 suppresses re-delivery of run-10.
        store.dismiss(environmentID: "env-1", threadID: "thr-1")
        XCTAssertNil(store.suggestion(environmentID: "env-1", threadID: "thr-1"))
        frames.handleInboundFrame(
            environmentID: "env-1",
            rawJSON: "",
            preParsedRoot: [
                "type": "prompt_suggestion",
                "subId": "sub-1",
                "threadId": "thr-1",
                "suggestion": [
                    "text": "Run the unit tests",
                    "sourceRunId": "run-10",
                    "generatedAt": "2026-12-21T19:00:01Z",
                ],
            ],
            machineNameLookup: { $0 }
        )
        XCTAssertNil(store.suggestion(environmentID: "env-1", threadID: "thr-1"))

        // New sourceRunId (run-11) appears cleanly.
        frames.handleInboundFrame(
            environmentID: "env-1",
            rawJSON: "",
            preParsedRoot: [
                "type": "prompt_suggestion",
                "subId": "sub-1",
                "threadId": "thr-1",
                "suggestion": [
                    "text": String(repeating: "가", count: 160),
                    "sourceRunId": "run-11",
                    "generatedAt": "2026-12-21T19:01:00Z",
                ],
            ],
            machineNameLookup: { $0 }
        )
        XCTAssertEqual(store.suggestion(environmentID: "env-1", threadID: "thr-1")?.sourceRunID, "run-11")

        // Invalid (>160 UTF-16 or multiline) is rejected without overwriting valid state.
        XCTAssertNil(ThreadPromptSuggestion.parse(from: ["text": "a\nb", "sourceRunId": "r", "generatedAt": "t"]))
        XCTAssertNil(ThreadPromptSuggestion.parse(from: ["text": String(repeating: "x", count: 161), "sourceRunId": "r", "generatedAt": "t"]))

        // Null suggestion clears active suggestion.
        frames.handleInboundFrame(
            environmentID: "env-1",
            rawJSON: "",
            preParsedRoot: [
                "type": "prompt_suggestion",
                "subId": "sub-1",
                "threadId": "thr-1",
                "suggestion": NSNull(),
            ],
            machineNameLookup: { $0 }
        )
        XCTAssertNil(store.suggestion(environmentID: "env-1", threadID: "thr-1"))

        // Chip gating matches RN ThreadPromptSuggestionChip.tsx:36
        XCTAssertTrue(ThreadPromptSuggestionChipLogic.shouldDisplay(
            hasSuggestion: true, isIdle: true, needsYou: false, isPlanMode: false, isDraftEmpty: true
        ))
        XCTAssertFalse(ThreadPromptSuggestionChipLogic.shouldDisplay(
            hasSuggestion: true, isIdle: false, needsYou: false, isPlanMode: false, isDraftEmpty: true
        ))
        XCTAssertFalse(ThreadPromptSuggestionChipLogic.shouldDisplay(
            hasSuggestion: true, isIdle: true, needsYou: true, isPlanMode: false, isDraftEmpty: true
        ))
        XCTAssertFalse(ThreadPromptSuggestionChipLogic.shouldDisplay(
            hasSuggestion: true, isIdle: true, needsYou: false, isPlanMode: true, isDraftEmpty: true
        ))
        XCTAssertFalse(ThreadPromptSuggestionChipLogic.shouldDisplay(
            hasSuggestion: true, isIdle: true, needsYou: false, isPlanMode: false, isDraftEmpty: false
        ))
    }

    @MainActor
    func testClipboardImagePasteStagesImageAttachmentAndRespectsTextPastePrecedence() throws {
        XCTAssertTrue(ComposerClipboardPastePolicy.shouldInterceptImagePaste(hasImages: true, hasPlainText: false))
        XCTAssertFalse(ComposerClipboardPastePolicy.shouldInterceptImagePaste(hasImages: true, hasPlainText: true))
        XCTAssertFalse(ComposerClipboardPastePolicy.shouldInterceptImagePaste(hasImages: false, hasPlainText: false))

        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("w5a-paste-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let vm = ThreadDetailViewModel(threadID: "thr-1", machineID: "env-1", client: PreviewGoatCoreClient())
        let pngData = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D])
        let stagedCount = vm.stagePastedImages(
            [ComposerPastedImagePayload(data: pngData, mimeType: "image/png", fileExtension: "png")],
            stagingDirectory: tempDir
        )
        XCTAssertEqual(stagedCount, 1)
        XCTAssertEqual(vm.stagedAttachments.count, 1)
        XCTAssertEqual(vm.stagedAttachments[0].mimeType, "image/png")
        let fileURL = try XCTUnwrap(URL(string: vm.stagedAttachments[0].localURI))
        XCTAssertTrue(FileManager.default.fileExists(atPath: fileURL.path))
    }

    func testLiveSendInputAndCreateSideChatEmitContextRecordsAndGoatContextEnvelope() async throws {
        let envID = "env-w5a-wire"
        let threadID = "thr-w5a-1"
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("w5a-wire-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let identity = GoatAppIdentity(
            bundleIdentifier: "si.goat.mobile.tests",
            displayName: "GOAT Tests",
            urlScheme: "goat2",
            keychainAccessGroup: "group.si.goat.tests",
            appGroupIdentifier: "group.si.goat.tests",
            penChannel: .dev
        )
        let store = NativePairedMachineStore(backend: keychain, accessGroup: identity.keychainAccessGroup)
        let phoneIdentity = try bridge.newPhoneIdentity()
        let keyRef = "goat.native.phone.identity.\(envID)"
        _ = keychain.upsert(NativeKeychainWriteItem(
            service: LegacyExpoSecureStoreReader.defaultNativeService,
            logicalKey: keyRef,
            valueData: Data(phoneIdentity.noiseKeyB64.utf8),
            accessGroup: identity.keychainAccessGroup,
            accessibility: .whenUnlockedThisDeviceOnly
        ))
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: "node-w5a",
                displayName: "Mac Studio",
                remoteNoisePubB64: "remote-pub",
                relays: ["https://relay.goat.test"],
                direct: [],
                hostAddress: "https://relay.goat.test",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue,
                phoneKeyRef: keyRef
            ),
        ])

        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: ProtectedDataGate(provider: MutableProtectedDataProvider(initial: true)),
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: keychain,
            cacheDirectoryOverride: tempDir,
            bridgeFactory: { _, _, _ in bridge }
        )
        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        let gated = try XCTUnwrap(bootstrap.coreClient as? CutoverGatedGoatCoreClient)
        _ = try await gated.loadWorkspaceSnapshot()

        let activeSocketID = bridge.openedSockets.last?.socketID ?? "sock-w5a"
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: activeSocketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "environmentId": envID,
                "label": "Mac Studio",
                "trustLevel": "owner",
                "platform": "darwin",
                "scopes": ["orchestration:read", "orchestration:operate"],
            ])
        )
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: activeSocketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "threadId": threadID,
                    "id": threadID,
                    "title": "W5A Thread",
                    "status": "idle",
                    "updatedAt": "2026-12-21T19:00:00Z",
                ],
            ])
        )

        bridge.rpcResponder = { method, _ in
            switch method {
            case "send_input":
                return (true, #"{"inputId":"in-w5a-1"}"#, nil)
            case "create_side_chat":
                return (true, #"{"threadId":"thr-side-w5a","title":"Side"}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let safariCtxID = try XCTUnwrap(ComposerContextSerializer.appContextID(forAppID: "com.apple.Safari"))
        let draft = "Use [Phone](goat-context://v1/phone-capability/capability_phone) with [Safari](goat-context://v1/capability/\(safariCtxID)) and [Ref](goat-thread://v1/thr-ref-9)"
        let scopedThreadID = HostScopedThreadID.format(environmentID: envID, threadID: threadID)

        _ = try await gated.dispatchMessage(
            threadID: scopedThreadID,
            text: draft,
            attachments: [],
            configuration: nil,
            dispatchMode: .auto
        )
        let sendRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "send_input" }))
        let sendParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sendRPC.paramsJSON))
        let sendText = try XCTUnwrap(sendParams["text"] as? String)
        XCTAssertTrue(sendText.contains("[Capability: Phone; ref=capability_phone]"))
        XCTAssertTrue(sendText.contains(#"<goat_context version="1">"#))
        let sendRecords = try XCTUnwrap(sendParams["contextRecords"] as? [[String: Any]])
        XCTAssertEqual(sendRecords.count, 2)
        XCTAssertEqual(sendRecords[0]["kind"] as? String, "app")
        XCTAssertEqual(sendRecords[0]["appBundleId"] as? String, "com.apple.Safari")
        XCTAssertEqual(sendRecords[1]["kind"] as? String, "thread")
        XCTAssertEqual(sendRecords[1]["threadId"] as? String, "thr-ref-9")

        _ = try await gated.startSideChat(threadID: scopedThreadID, prompt: draft)
        let sideRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "create_side_chat" }))
        let sideParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sideRPC.paramsJSON))
        let sidePrompt = try XCTUnwrap(sideParams["prompt"] as? String)
        XCTAssertTrue(sidePrompt.contains(#"<goat_context version="1">"#))
        let sideRecords = try XCTUnwrap(sideParams["contextRecords"] as? [[String: Any]])
        XCTAssertEqual(sideRecords.count, 2)
        XCTAssertEqual(sideRecords[0]["appBundleId"] as? String, "com.apple.Safari")
        XCTAssertEqual(sideRecords[1]["threadId"] as? String, "thr-ref-9")
    }
}
