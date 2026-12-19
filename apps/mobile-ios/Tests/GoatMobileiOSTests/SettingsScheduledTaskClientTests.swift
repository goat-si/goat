import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Red-first client contract & Preview CRUD tests for R16-12/13/14 (shapes from RN
/// `apps/mobile/src/state/hostRoutineCrud.ts:21-143` and
/// `packages/client-runtime/src/goat2/scheduledTasksMethods.ts:655-813`).
@Suite("Scheduled tasks client protocol and preview CRUD")
struct SettingsScheduledTaskClientTests {
    @Test func unconfiguredClientThrowsCoreBindingNotAttachedForCrudCalls() async {
        let client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient()
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "readHostRoutineCrud")) {
            _ = try await client.readHostRoutineCrud(environmentID: "env-1")
        }
        let create = GoatScheduledTaskCreateInput(
            projectID: "project",
            title: "Morning review",
            prompt: "Summarize overnight PRs",
            schedule: .fixedTime(timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5]),
            enabled: true,
            notificationPolicy: "all_runs"
        )
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "createScheduledTask")) {
            _ = try await client.createScheduledTask(environmentID: "env-1", input: create)
        }
        let update = GoatScheduledTaskUpdateInput(id: "t1", title: "Renamed")
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "updateScheduledTask")) {
            _ = try await client.updateScheduledTask(environmentID: "env-1", input: update)
        }
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "deleteScheduledTask")) {
            try await client.deleteScheduledTask(environmentID: "env-1", taskID: "t1")
        }
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "rotateScheduledTaskWebhookSecret")) {
            _ = try await client.rotateScheduledTaskWebhookSecret(environmentID: "env-1", taskID: "hook")
        }
    }

    @Test func cutoverGatedClientForwardsScheduledTaskCrudCalls() async throws {
        let protectedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: InMemoryKeychainBackend(),
            protectedDataGate: protectedData
        )
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData))
        let preview = PreviewGoatCoreClient()
        let gated = CutoverGatedGoatCoreClient(underlying: preview, cutoverGate: gate)

        let flag = try await gated.readHostRoutineCrud(environmentID: "preview")
        #expect(flag == true)

        let loaded = try await gated.loadScheduledTasks(environmentID: "preview")
        #expect(loaded.mobileRoutineCrud == true)
        #expect(loaded.canWrite == true)
        #expect(!loaded.projects.isEmpty)

        let created = try await gated.createScheduledTask(
            environmentID: "preview",
            input: GoatScheduledTaskCreateInput(
                projectID: "project",
                title: "Check docs",
                prompt: "Verify links",
                schedule: .interval(everyMilliseconds: 900_000),
                enabled: true,
                notificationPolicy: "failed_runs_only"
            )
        )
        #expect(created.title == "Check docs")
        #expect(created.prompt == "Verify links")
        #expect(created.notificationPolicy == "failed_runs_only")

        let updated = try await gated.updateScheduledTask(
            environmentID: "preview",
            input: GoatScheduledTaskUpdateInput(id: created.id, title: "Check all docs")
        )
        #expect(updated.title == "Check all docs")
        #expect(updated.prompt == "Verify links")

        try await gated.deleteScheduledTask(environmentID: "preview", taskID: created.id)
        let afterDelete = try await gated.loadScheduledTasks(environmentID: "preview")
        #expect(!afterDelete.tasks.contains { $0.id == created.id })

        let rotated = try await gated.rotateScheduledTaskWebhookSecret(environmentID: "preview", taskID: "hook")
        let secret = try #require(rotated.webhookSecretOnce)
        #expect(!secret.isEmpty)
        #expect(rotated.secretAlreadyRevealed == false)
        // Never leak the plaintext secret through description/debugDescription.
        #expect(!String(describing: rotated).contains(secret))
        #expect(!String(reflecting: rotated).contains(secret))
    }

    @Test func changedUpdateFieldsSendsOnlyChangedKeysAndNeverResendsRedactedTeamPrompt() {
        let baseline = GoatScheduledTask(
            id: "team-1",
            projectID: "project",
            title: "Team standup",
            prompt: GoatScheduledTaskUpdateInput.teamRoutineRedactedPrompt,
            enabled: true,
            schedule: .fixedTime(timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5]),
            notificationPolicy: "all_runs"
        )
        let unchanged = GoatScheduledTaskUpdateInput.changedFields(
            from: baseline,
            title: "Team standup",
            prompt: GoatScheduledTaskUpdateInput.teamRoutineRedactedPrompt,
            schedule: .fixedTime(timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5]),
            enabled: true,
            notificationPolicy: "all_runs"
        )
        #expect(!unchanged.hasChanges)
        #expect(unchanged.title == nil)
        #expect(unchanged.prompt == nil)
        #expect(unchanged.schedule == nil)
        #expect(unchanged.enabled == nil)
        #expect(unchanged.notificationPolicy == nil)

        let titleAndEnabledOnly = GoatScheduledTaskUpdateInput.changedFields(
            from: baseline,
            title: "Team standup (EU)",
            prompt: GoatScheduledTaskUpdateInput.teamRoutineRedactedPrompt,
            schedule: .fixedTime(timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5]),
            enabled: false,
            notificationPolicy: "all_runs"
        )
        #expect(titleAndEnabledOnly.hasChanges)
        #expect(titleAndEnabledOnly.title == "Team standup (EU)")
        #expect(titleAndEnabledOnly.prompt == nil)
        #expect(titleAndEnabledOnly.schedule == nil)
        #expect(titleAndEnabledOnly.enabled == false)
        #expect(titleAndEnabledOnly.notificationPolicy == nil)
    }
}
