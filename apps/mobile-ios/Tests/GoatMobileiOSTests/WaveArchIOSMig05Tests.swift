import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Wave-Arch-iOS-MIG05 Settings & Preferences Rust FFI Adapters")
struct WaveArchIOSMig05Tests {
    // MARK: - SettingsSuiteStoreHandle Adapter

    @Test func settingsSuiteStoreHydratesMergesNotificationsAndStripsWebhookSecrets() throws {
        let store = RustSettingsSuiteStore()
        #expect(store.schemaVersion() == 1)
        #expect(try store.revision(environmentID: "env-1") == 0)
        #expect(try store.listEnvironments().isEmpty)

        // Seed notification preferences with an unknown sibling key that must survive partial patches.
        let seeded = try store.mergeNotificationPreferencesJSON(
            environmentID: "env-1",
            patchJSON: #"{"agentScope":"owned_agents_only","phoneOnlyWhenAway":true,"awayAfterSecs":90,"heldEscalationSecs":45,"customSibling":"preserved"}"#
        )
        #expect(seeded.schemaVersion == 1)
        #expect(seeded.environmentID == "env-1")
        #expect(seeded.revision == 1)

        // Partial patch updates one field while preserving sibling keys and previous settings.
        let patched = try store.mergeNotificationPreferencesJSON(
            environmentID: "env-1",
            patchJSON: #"{"phoneOnlyWhenAway":false}"#
        )
        #expect(patched.revision == 2)
        let parsedNotif = try #require(
            try JSONSerialization.jsonObject(with: Data(patched.payloadJSON.utf8)) as? [String: Any]
        )
        let notifData = try #require(parsedNotif["data"] as? [String: Any])
        #expect(notifData["phoneOnlyWhenAway"] as? Bool == false)
        #expect(notifData["agentScope"] as? String == "owned_agents_only")
        #expect(notifData["awayAfterSecs"] as? Int == 90)
        #expect(notifData["heldEscalationSecs"] as? Int == 45)
        #expect(notifData["customSibling"] as? String == "preserved")

        let mapped = try #require(RustSettingsSuiteStore.decodeHostNotificationSettings(fromSectionPayloadJSON: patched.payloadJSON))
        #expect(mapped.agentScope == .ownedAgentsOnly)
        #expect(mapped.phoneOnlyWhenAway == false)
        #expect(mapped.awayAfterSecs == 90)
        #expect(mapped.heldEscalationSecs == 45)

        // Invalid range must fail closed without advancing revision.
        #expect(throws: (any Error).self) {
            _ = try store.mergeNotificationPreferencesJSON(
                environmentID: "env-1",
                patchJSON: #"{"awayAfterSecs":2}"#
            )
        }
        #expect(try store.revision(environmentID: "env-1") == 2)

        // Hydrate skills and verify environment snapshot preserves both sections.
        let skills = try store.hydrateSectionJSON(
            environmentID: "env-1",
            section: .skills,
            payloadJSON: #"{"globalSkills":{"globalSkillsDir":"/home/dev/.agents/skills","skills":[{"name":"goat-discipline"}]}}"#
        )
        #expect(skills.revision == 3)

        // Hydrating webhooks MUST strip one-time secrets and mark secretAlreadyRevealed + hasRotatedSecret.
        let syntheticSecret = ["whsec", "ephemeral", "never", "persist", "999"].joined(separator: "_")
        let webhookHydrated = try store.hydrateSectionJSON(
            environmentID: "env-1",
            section: .webhooks,
            payloadJSON: #"{"scheduledTaskWebhookRotation":{"task":{"scheduledTaskId":"sched_1"},"webhookSecretOnce":"\#(syntheticSecret)"}}"#
        )
        #expect(!webhookHydrated.payloadJSON.contains(syntheticSecret))
        #expect(webhookHydrated.payloadJSON.contains("secretAlreadyRevealed"))
        #expect(webhookHydrated.payloadJSON.contains("hasRotatedSecret"))

        let envSnap = try store.snapshotEnvironmentJSON(environmentID: "env-1")
        #expect(envSnap.revision == 4)
        #expect(!envSnap.payloadJSON.contains(syntheticSecret))

        let secSnap = try store.snapshotSectionJSON(environmentID: "env-1", section: .skills)
        #expect(secSnap.revision == 4)

        #expect(try store.listEnvironments() == ["env-1"])
        #expect(try store.removeEnvironment(environmentID: "env-1") == true)
        #expect(try store.listEnvironments().isEmpty)
    }

    @Test func buildHostNotificationPayloadIsReadOnlyAndHydrateConfirmedClearsNilFields() throws {
        let store = RustSettingsSuiteStore()
        _ = try store.mergeNotificationPreferencesJSON(
            environmentID: "env-ro",
            patchJSON: #"{"agentScope":"owned_agents_only","quietHours":{"enabled":true,"start":"22:00","end":"08:00"},"customSibling":"keep"}"#
        )
        #expect(try store.revision(environmentID: "env-ro") == 1)

        // Read-only outbound build preserves sibling keys without mutating cached revision or agentScope.
        let requested = HostNotificationSettings(
            quietHours: nil,
            turnCompleteMode: .always,
            phoneOnlyWhenAway: false,
            awayAfterSecs: 9999,
            heldEscalationSecs: -5,
            muteExemptNeedsYou: false,
            agentScope: .allAgents
        )
        let outbound = store.buildHostNotificationPayload(environmentID: "env-ro", settings: requested)
        #expect(try store.revision(environmentID: "env-ro") == 1)
        #expect(outbound["customSibling"] as? String == "keep")
        #expect(outbound["awayAfterSecs"] as? Int == 3600)
        #expect(outbound["heldEscalationSecs"] as? Int == 0)
        #expect(outbound["agentScope"] as? String == "all_agents")

        // Confirmed host reply dropping agentScope + quietHours clears both in Rust cache while keeping sibling.
        let confirmed = HostNotificationSettings(quietHours: nil, turnCompleteMode: .always, agentScope: nil)
        store.hydrateConfirmedHostNotificationSettings(environmentID: "env-ro", settings: confirmed)
        let snap = try store.snapshotSectionJSON(environmentID: "env-ro", section: .notifications)
        let decoded = try #require(RustSettingsSuiteStore.decodeHostNotificationSettings(fromSectionPayloadJSON: snap.payloadJSON))
        #expect(decoded.agentScope == nil)
        #expect(decoded.quietHours == nil)
        #expect(snap.payloadJSON.contains("customSibling"))
    }

    @Test func settingsSuiteStoreBuildsAll18ClosedSchemaFramesAndRejectsInvalidInputs() throws {
        let store = RustSettingsSuiteStore()
        let machine = RustSettingsMachineRef(nodeID: "mac-studio-1", name: "Mac Studio")

        let built: [(RustSettingsFrameEnvelope, String)] = [
            (try store.buildRotateWebhookToken(reqID: "r1", clientRequestID: "c1", scheduledTaskID: "sched_1"), "rotate_webhook_token"),
            (try store.buildListWebhookDeliveries(reqID: "r2", clientRequestID: "c2", scheduledTaskID: "sched_1", deliveryID: nil), "list_webhook_deliveries"),
            (try store.buildReplayWebhookDelivery(reqID: "r3", clientRequestID: "c3", scheduledTaskID: "sched_1", deliveryID: "whdel-1"), "replay_webhook_delivery"),
            (try store.buildTestWebhookTask(reqID: "r4", clientRequestID: "c4", scheduledTaskID: "sched_1", body: "{}"), "test_webhook_task"),
            (try store.buildListAppEventCatalog(reqID: "r5", clientRequestID: "c5"), "list_app_event_catalog"),
            (try store.buildListAppEventAttempts(reqID: "r6", clientRequestID: "c6", scheduledTaskID: "sched_1"), "list_app_event_attempts"),
            (try store.buildTestAppEventTask(reqID: "r7", clientRequestID: "c7", scheduledTaskID: "sched_1", text: "alert"), "test_app_event_task"),
            (try store.buildListComputerUseApps(reqID: "r8", clientRequestID: "c8", threadID: "t1", machine: machine), "list_computer_use_apps"),
            (try store.buildResumeComputerUse(reqID: "r9", clientRequestID: "c9", machine: machine), "resume_computer_use"),
            (try store.buildStopComputerUse(reqID: "r10", clientRequestID: "c10", reason: "Stopped", machine: machine), "stop_computer_use"),
            (try store.buildRevokeComputerUseApp(reqID: "r11", clientRequestID: "c11", threadID: "t1", app: "Notes", machine: machine), "revoke_computer_use_app"),
            (try store.buildComputerUsePermissions(reqID: "r12", clientRequestID: "c12", machine: machine), "computer_use_permissions"),
            (try store.buildRescanGlobalSkills(reqID: "r13", clientRequestID: "c13", threadID: "t1", machine: machine, cwd: "/tmp/ws", includeBuiltIn: true), "rescan_global_skills"),
            (try store.buildListBotNotes(reqID: "r14", clientRequestID: "c14", botID: "bot-1"), "list_bot_notes"),
            (try store.buildWriteBotNotes(reqID: "r15", clientRequestID: "c15", botID: "bot-1", text: "hello", expectedRevision: "rev-1"), "write_bot_notes"),
            (try store.buildFleetUpdateCheck(reqID: "r16", clientRequestID: "c16", includeRuntimes: true, force: true, hosts: ["local"]), "fleet_update_check"),
            (try store.buildReadAppearance(reqID: "r17", clientRequestID: "c17"), "read_appearance"),
            (try store.buildProactiveActionJSON(reqID: "r18", clientRequestID: "c18", actionJSON: #"{"action":"get_status"}"#), "proactive_action"),
        ]

        for (envelope, expectedType) in built {
            #expect(envelope.schemaVersion == 1)
            #expect(envelope.frameType == expectedType)
            let obj = try #require(
                try JSONSerialization.jsonObject(with: Data(envelope.frameJSON.utf8)) as? [String: Any]
            )
            #expect(obj["type"] as? String == expectedType)
            #expect(obj["reqId"] as? String == envelope.reqID)
            #expect(obj["clientRequestId"] as? String == envelope.clientRequestID)
        }

        // Empty reqID and unknown proactive action must be rejected.
        #expect(throws: (any Error).self) {
            _ = try store.buildReadAppearance(reqID: "   ", clientRequestID: "c19")
        }
        #expect(throws: (any Error).self) {
            _ = try store.buildProactiveActionJSON(reqID: "r20", clientRequestID: "c20", actionJSON: #"{"action":"unknown_op"}"#)
        }
        #expect(throws: (any Error).self) {
            _ = try store.revision(environmentID: "")
        }
    }

    // MARK: - PreferencesStoreHandle Adapter

    @Test func preferencesStoreEnforcesPrivacyDefaultsAtomicPatchesAndRoundTripsJSON() throws {
        let store = RustPreferencesStore()
        let defaults = try store.snapshot()
        #expect(defaults.theme == .system)
        #expect(defaults.agentVisibility == .ownedAgentsOnly)
        #expect(defaults.notificationPrivacy == .safeGeneric)
        #expect(defaults.compactDensity == false)
        #expect(defaults.hapticsEnabled == true)
        #expect(defaults.activeMachineID == nil)
        #expect(defaults.liveActivitiesEnabled == true)
        #expect(defaults.syncHostTheme == true)
        #expect(defaults.locale == "system")
        #expect(try store.revision() == 0)

        let updated = try store.applyPatchJSON(
            #"{"theme":"dark","agentVisibility":"all_workspace_agents","notification_privacy":"full_preview","activeMachineId":"mac-studio","syncHostTheme":false,"locale":"ko"}"#
        )
        #expect(updated.theme == .dark)
        #expect(updated.agentVisibility == .allWorkspaceAgents)
        #expect(updated.notificationPrivacy == .fullPreview)
        #expect(updated.activeMachineID == "mac-studio")
        #expect(updated.syncHostTheme == false)
        #expect(updated.locale == "ko")
        #expect(try store.revision() == 1)

        // Atomic failure on unknown key or invalid locale must not mutate state or revision.
        #expect(throws: (any Error).self) {
            _ = try store.applyPatchJSON(#"{"theme":"light","unknownKey":true}"#)
        }
        #expect(throws: (any Error).self) {
            _ = try store.applyPatchJSON(#"{"locale":"ko;rm -rf"}"#)
        }
        #expect(throws: (any Error).self) {
            _ = try store.applyPatchJSON(#"{"activeMachineId":"bad id with spaces"}"#)
        }
        #expect(try store.snapshot() == updated)
        #expect(try store.revision() == 1)

        // Round-trip via JSON serialization & fromJSON constructor.
        let encoded = try store.toJSON()
        let rehydrated = try RustPreferencesStore(fromJSON: encoded)
        #expect(try rehydrated.snapshot() == updated)

        // Clearing activeMachineId via explicit JSON null.
        let cleared = try store.applyPatchJSON(#"{"activeMachineId":null}"#)
        #expect(cleared.activeMachineID == nil)
        #expect(try store.revision() == 2)

        // Reset defaults restores privacy-first settings.
        let reset = try store.resetDefaults()
        #expect(reset == defaults)
        #expect(try store.revision() == 3)
    }

    // MARK: - Settings ViewModels -> Rust Preferences & Diagnostics Redaction Wiring

    @Test @MainActor func settingsModelsMirrorChangesIntoRustPreferencesStore() throws {
        let rustPrefs = RustPreferencesStore()
        let storage = MemoryPreferenceStorage()
        let prefs = SettingsPreferences(storage: storage)

        let appearance = SettingsAppearancePageModel(preferences: prefs, rustPreferences: rustPrefs)
        appearance.setThemeMode(.dark)
        appearance.setSyncHostTheme(false)

        let language = SettingsLanguagePageModel(preferences: prefs, rustPreferences: rustPrefs)
        language.select("ko")

        let snap = try rustPrefs.snapshot()
        #expect(snap.theme == .dark)
        #expect(snap.syncHostTheme == false)
        #expect(snap.locale == "ko")
    }

    @Test @MainActor func diagnosticsViewModelScrubsStreamReportOnCopy() async {
        @MainActor final class FakeStreams: StreamDiagnosticsSource {
            let report: String
            init(_ report: String) { self.report = report }
            func currentReport() -> String { report }
            func lines() -> [String] { [report] }
        }
        @MainActor final class CapturingCopier: SettingsReportCopying {
            var copied: String?
            func copy(_ text: String) -> Bool { copied = text; return true }
        }

        let syntheticToken = ["ghp", "StreamLeakSecretToken987654"].joined(separator: "_")
        let copier = CapturingCopier()
        let vm = SettingsDiagnosticsViewModel(
            crashes: nil,
            streams: FakeStreams("stream error Authorization: Bearer \(syntheticToken)"),
            copier: copier
        )
        await vm.perform("copy-stream")
        let copied = copier.copied ?? ""
        #expect(!copied.contains(syntheticToken))
        #expect(copied.contains(DiagnosticsRedactor.redactionMarker))
        #expect(!DiagnosticsRedactor.containsResidualSecret(copied))
    }
}
