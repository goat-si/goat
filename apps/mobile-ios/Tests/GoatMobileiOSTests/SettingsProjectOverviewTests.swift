import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings project overview")
struct SettingsProjectOverviewTests {
    private func makeCutoverGate(unlocked: Bool) -> BootstrapCutoverGate {
        let provider = FakeProtectedDataProvider(available: unlocked)
        let protectedData = ProtectedDataGate(provider: provider)
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: InMemoryKeychainBackend(),
            protectedDataGate: protectedData
        )
        return BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData))
    }

    @Test func lockedCutoverBlocksAllOverviewCallsBeforeUnderlyingRuns() async throws {
        let preview = PreviewGoatCoreClient()
        let locked = CutoverGatedGoatCoreClient(underlying: preview, cutoverGate: makeCutoverGate(unlocked: false))
        #expect(!locked.canLoadProjectOverview)
        do {
            _ = try await locked.loadProjectOverviewSnapshot()
            Issue.record("Locked cutover must block loadProjectOverviewSnapshot")
        } catch {
            #expect(error.localizedDescription.contains("Unlock your iPhone"))
        }
        do {
            try await locked.updateProjectOverviewMember(
                environmentID: "studio", projectID: "p-goat-studio",
                update: SettingsProjectOverviewMemberUpdate(pinned: true)
            )
            Issue.record("Locked cutover must block updateProjectOverviewMember")
        } catch {
            #expect(error.localizedDescription.contains("Unlock your iPhone"))
        }
        do {
            try await locked.deleteProjectOverviewMember(environmentID: "studio", projectID: "p-goat-studio", force: true)
            Issue.record("Locked cutover must block deleteProjectOverviewMember")
        } catch {
            #expect(error.localizedDescription.contains("Unlock your iPhone"))
        }
        do {
            _ = try await locked.loadProjectOverviewActionsFile(environmentID: "studio", workspaceRoot: "/Users/dev/src/goat")
            Issue.record("Locked cutover must block loadProjectOverviewActionsFile")
        } catch {
            #expect(error.localizedDescription.contains("Unlock your iPhone"))
        }
        do {
            try await locked.updateProjectOverviewActions(environmentID: "studio", projectID: "p-goat-studio", change: .turnOff)
            Issue.record("Locked cutover must block updateProjectOverviewActions")
        } catch {
            #expect(error.localizedDescription.contains("Unlock your iPhone"))
        }
        do {
            try await locked.clearProjectOverviewComposerDrafts(environmentID: "studio", projectID: "p-goat-studio")
            Issue.record("Locked cutover must block clearProjectOverviewComposerDrafts")
        } catch {
            #expect(error.localizedDescription.contains("Unlock your iPhone"))
        }

        let unlockedGate = makeCutoverGate(unlocked: true)
        _ = await unlockedGate.awaitMigration(waitForUnlock: false)
        let open = CutoverGatedGoatCoreClient(underlying: preview, cutoverGate: unlockedGate)
        #expect(open.canLoadProjectOverview)
        let snapshot = try await open.loadProjectOverviewSnapshot()
        #expect(!snapshot.groups.isEmpty)
    }

    @Test func removalCountExcludesSubagentsAndNonSettledOldThreadsAndUsesUnknownWordingWhenMissing() {
        let member = SettingsProjectOverviewMember(
            projectID: "p1", environmentID: "studio", title: "goat", hasCustomTitle: false,
            workspaceRoot: "/src/goat"
        )
        let env = SettingsProjectOverviewEnvironment(
            id: "studio", label: "Studio", displayURL: nil,
            isConnected: true, canOperate: true, canReadFilesystem: true, canWriteSettings: true,
            supportsProjectOrganization: true, supportsProjectSettingsOverrides: true,
            defaultProjectScripts: [], projectSettingsFolded: true
        )
        let oneUnloaded = [
            "studio": SettingsProjectOlderSettledState(
                environmentID: "studio", beforeMs: 1_000,
                countsByProjectID: ["p1": 1], sideChatCountsByProjectID: ["p1": 0]
            )
        ]

        // Reviewer's example: 1 unloaded top-level thread + 1 loaded old subagent => expect 1 (not 0).
        let oldSubagent = SettingsProjectOverviewThread(
            environmentID: "studio", projectID: "p1", isSubagent: true, isSideChat: false,
            settledOverride: "settled", settledAtMs: 500
        )
        #expect(!isOlderSettledThreadShell(oldSubagent, beforeMs: 1_000))
        let subagentUnloaded = readUnloadedListedThreadCount(
            members: [member], threads: [oldSubagent], olderSettledByEnvironment: oneUnloaded
        )
        #expect(subagentUnloaded == .known(1))
        let subagentPlan = SettingsProjectOverviewRemovalPlanner.plan(
            members: [member], environments: [env], groupMemberCount: 1, hasOtherMembers: false,
            displayName: "goat", threads: [oldSubagent], unloadedThreadCount: subagentUnloaded
        )
        #expect(subagentPlan.threadCount == 1)
        #expect(subagentPlan.confirmationMessage.hasPrefix("Remove project \"goat\" and delete its 1 thread?"))

        // Non-settled old threads (settledAtMs < beforeMs, settledOverride nil or "active") are not subtracted.
        let unsetOverrideOldThread = SettingsProjectOverviewThread(
            environmentID: "studio", projectID: "p1", isSubagent: false, isSideChat: false,
            settledOverride: nil, settledAtMs: 500
        )
        let activeOverrideOldThread = SettingsProjectOverviewThread(
            environmentID: "studio", projectID: "p1", isSubagent: false, isSideChat: false,
            settledOverride: "active", settledAtMs: 500
        )
        #expect(!isOlderSettledThreadShell(unsetOverrideOldThread, beforeMs: 1_000))
        #expect(!isOlderSettledThreadShell(activeOverrideOldThread, beforeMs: 1_000))
        let nonSettledUnloaded = readUnloadedListedThreadCount(
            members: [member],
            threads: [unsetOverrideOldThread, activeOverrideOldThread],
            olderSettledByEnvironment: oneUnloaded
        )
        #expect(nonSettledUnloaded == .known(1))

        // A settled top-level old thread IS subtracted.
        let settledOldThread = SettingsProjectOverviewThread(
            environmentID: "studio", projectID: "p1", isSubagent: false, isSideChat: false,
            settledOverride: "settled", settledAtMs: 500
        )
        #expect(isOlderSettledThreadShell(settledOldThread, beforeMs: 1_000))
        #expect(readUnloadedListedThreadCount(
            members: [member], threads: [settledOldThread], olderSettledByEnvironment: oneUnloaded
        ) == .known(0))

        // Unknown-count wording when the host gives no older-settled count.
        let missingCount = readUnloadedListedThreadCount(
            members: [member], threads: [], olderSettledByEnvironment: nil
        )
        #expect(missingCount == .unknown)
        let missingPlan = SettingsProjectOverviewRemovalPlanner.plan(
            members: [member], environments: [env], groupMemberCount: 1, hasOtherMembers: false,
            displayName: "goat", threads: [], unloadedThreadCount: missingCount
        )
        #expect(missingPlan.threadCount == nil)
        #expect(missingPlan.confirmationMessage.hasPrefix("Remove project \"goat\" and delete its threads?"))
        #expect(missingPlan.confirmationMessage.contains("Those threads and any archived threads are deleted from GOAT. Provider sessions are kept."))
    }

    @Test func removalPlannerRequiresExplicitCountAndMatchesExactRNCopy() {
        let member = SettingsProjectOverviewMember(
            projectID: "p1", environmentID: "studio", title: "goat", hasCustomTitle: false,
            workspaceRoot: "/src/goat"
        )
        let env = SettingsProjectOverviewEnvironment(
            id: "studio", label: "Studio", displayURL: nil,
            isConnected: true, canOperate: true, canReadFilesystem: true, canWriteSettings: true,
            supportsProjectOrganization: true, supportsProjectSettingsOverrides: true,
            defaultProjectScripts: [], projectSettingsFolded: true
        )
        let unknownPlan = SettingsProjectOverviewRemovalPlanner.plan(
            members: [member], environments: [env], groupMemberCount: 1, hasOtherMembers: false,
            displayName: "goat", threads: [], unloadedThreadCount: .unknown
        )
        #expect(unknownPlan.targetKind == .project)
        #expect(unknownPlan.confirmationMessage == [
            "Remove project \"goat\" and delete its threads?",
            "Path: /src/goat",
            "Environment: Studio",
            "Those threads and any archived threads are deleted from GOAT. Provider sessions are kept.",
            "This removes only the project entries, not the files on disk.",
            "This action cannot be undone.",
        ].joined(separator: "\n"))

        let threads = [
            SettingsProjectOverviewThread(environmentID: "studio", projectID: "p1", isSubagent: false, isSideChat: false, settledAtMs: nil),
            SettingsProjectOverviewThread(environmentID: "studio", projectID: "p1", isSubagent: true, isSideChat: false, settledAtMs: nil),
            SettingsProjectOverviewThread(environmentID: "studio", projectID: "p1", isSubagent: false, isSideChat: true, settledAtMs: nil),
        ]
        let knownPlan = SettingsProjectOverviewRemovalPlanner.plan(
            members: [member], environments: [env], groupMemberCount: 1, hasOtherMembers: false,
            displayName: "goat", threads: threads, unloadedThreadCount: .known(2)
        )
        #expect(knownPlan.confirmationMessage.hasPrefix("Remove project \"goat\" and delete its 3 threads?"))
    }
}
