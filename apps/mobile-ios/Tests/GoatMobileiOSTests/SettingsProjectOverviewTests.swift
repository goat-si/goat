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

    @Test func onlyCapableClientsRegisterTheOverviewRoute() {
        func pages(_ client: any GoatCoreClientProtocol) -> SettingsPageDestinations {
            .live(SettingsPageContext(client: client, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
                                      identity: .preview, machines: { [] }))
        }
        #expect(pages(PreviewGoatCoreClient()).canOpen(.settingsProjectOverview))
        #expect(!pages(UnconfiguredGoatCoreClient()).canOpen(.settingsProjectOverview))
        let gatedLocked = CutoverGatedGoatCoreClient(underlying: PreviewGoatCoreClient(), cutoverGate: makeCutoverGate(unlocked: false))
        #expect(!pages(gatedLocked).canOpen(.settingsProjectOverview))
    }

    @Test func capabilityIsExplicitAndPreviewCanServeOverview() {
        #expect(PreviewGoatCoreClient().canLoadProjectOverview)
        #expect(!UnconfiguredGoatCoreClient().canLoadProjectOverview)
        let live = LiveGoatCoreClient(bridge: FakeNativeClientBridge(), identity: .dev)
        #expect(!live.canLoadProjectOverview)
    }

    @Test func unconfiguredClientThrowsCoreBindingNotAttachedForAllOverviewCalls() async {
        let client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient()
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "loadProjectOverviewSnapshot")) {
            _ = try await client.loadProjectOverviewSnapshot()
        }
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "updateProjectOverviewMember")) {
            try await client.updateProjectOverviewMember(
                environmentID: "studio",
                projectID: "p1",
                update: SettingsProjectOverviewMemberUpdate(title: "Renamed")
            )
        }
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "deleteProjectOverviewMember")) {
            try await client.deleteProjectOverviewMember(environmentID: "studio", projectID: "p1", force: true)
        }
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "loadProjectOverviewActionsFile")) {
            _ = try await client.loadProjectOverviewActionsFile(environmentID: "studio", workspaceRoot: "/src/goat")
        }
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "updateProjectOverviewActions")) {
            try await client.updateProjectOverviewActions(environmentID: "studio", projectID: "p1", change: .turnOff)
        }
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "clearProjectOverviewComposerDrafts")) {
            try await client.clearProjectOverviewComposerDrafts(environmentID: "studio", projectID: "p1")
        }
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

    @Test func previewClientProvidesOverviewSnapshotAndAppliesMutations() async throws {
        let client = PreviewGoatCoreClient()
        let initial = try await client.loadProjectOverviewSnapshot()
        let group = try #require(initial.groups.first)
        let member = try #require(group.members.first)
        try await client.updateProjectOverviewMember(
            environmentID: member.environmentID,
            projectID: member.projectID,
            update: SettingsProjectOverviewMemberUpdate(title: "GOAT Core", pinned: true)
        )
        try await client.updateProjectOverviewActions(
            environmentID: member.environmentID,
            projectID: member.projectID,
            change: .turnOff
        )
        let updated = try await client.loadProjectOverviewSnapshot()
        let updatedMember = try #require(updated.groups.first(where: { $0.key == group.key })?.members.first(where: { $0.id == member.id }))
        #expect(updatedMember.title == "GOAT Core")
        #expect(updatedMember.hasCustomTitle)
        #expect(updatedMember.scriptOverride == .override([]))
        try await client.updateProjectOverviewActions(
            environmentID: member.environmentID,
            projectID: member.projectID,
            change: .inherit
        )
        let inherited = try await client.loadProjectOverviewSnapshot()
        let inheritedMember = try #require(inherited.groups.first(where: { $0.key == group.key })?.members.first(where: { $0.id == member.id }))
        #expect(inheritedMember.scriptOverride == .none)
        try await client.clearProjectOverviewComposerDrafts(environmentID: member.environmentID, projectID: member.projectID)
        try await client.deleteProjectOverviewMember(environmentID: member.environmentID, projectID: member.projectID, force: true)
        let afterDelete = try await client.loadProjectOverviewSnapshot()
        let stillThere = afterDelete.groups.flatMap(\.members).contains { $0.id == member.id }
        #expect(!stillThere)
    }

    @Test func deriveProjectGroupLabelMatchesRNProjectGroupingRules() {
        let rootMember = SettingsProjectOverviewMember(
            projectID: "p1", environmentID: "studio", title: "My GOAT", hasCustomTitle: true,
            workspaceRoot: "/src/goat", repositoryCanonicalKey: "repo:goat",
            repositoryDisplayName: "goat-si/goat", repositoryName: "goat"
        )
        let cloneMember = SettingsProjectOverviewMember(
            projectID: "p2", environmentID: "mini", title: "goat", hasCustomTitle: false,
            workspaceRoot: "/mini/goat", repositoryCanonicalKey: "repo:goat",
            repositoryDisplayName: "goat-si/goat", repositoryName: "goat"
        )
        #expect(deriveProjectGroupLabel(groupKey: "repo:goat", representative: cloneMember, members: [cloneMember, rootMember]) == "My GOAT")

        let subfolderRenamed = SettingsProjectOverviewMember(
            projectID: "p3", environmentID: "mini", title: "Subfolder Name", hasCustomTitle: true,
            workspaceRoot: "/mini/goat/apps/web", repositoryCanonicalKey: "repo:goat",
            repositoryDisplayName: "goat-si/goat", repositoryName: "goat",
            repositoryRelativePath: "apps/web"
        )
        #expect(deriveProjectGroupLabel(groupKey: "repo:goat", representative: cloneMember, members: [cloneMember, subfolderRenamed]) == "goat-si/goat")

        let unrenamedA = SettingsProjectOverviewMember(
            projectID: "p4", environmentID: "studio", title: "GOAT", hasCustomTitle: false,
            workspaceRoot: "/src/GOAT", repositoryCanonicalKey: "repo:goat",
            repositoryDisplayName: "goat-si/goat", repositoryName: "goat"
        )
        let unrenamedB = SettingsProjectOverviewMember(
            projectID: "p5", environmentID: "mini", title: "goat", hasCustomTitle: false,
            workspaceRoot: "/mini/goat", repositoryCanonicalKey: "repo:goat",
            repositoryDisplayName: "goat-si/goat", repositoryName: "goat"
        )
        #expect(deriveProjectGroupLabel(groupKey: "repo:goat", representative: unrenamedA, members: [unrenamedA, unrenamedB]) == "goat-si/goat")
    }

    @Test func unloadedListedThreadCountMatchesRNOlderSettledShelfAndP15C08() {
        let member = SettingsProjectOverviewMember(
            projectID: "p1", environmentID: "studio", title: "goat", hasCustomTitle: false,
            workspaceRoot: "/src/goat"
        )
        #expect(readUnloadedListedThreadCount(members: [member], threads: [], olderSettledByEnvironment: nil) == .unknown)

        let legacyTotals = [
            "studio": SettingsProjectOlderSettledState(
                environmentID: "studio", beforeMs: 1_000, countsByProjectID: ["p1": 4], sideChatCountsByProjectID: nil
            )
        ]
        #expect(readUnloadedListedThreadCount(members: [member], threads: [], olderSettledByEnvironment: legacyTotals) == .unknown)

        let exactTotals = [
            "studio": SettingsProjectOlderSettledState(
                environmentID: "studio", beforeMs: 1_000,
                countsByProjectID: ["p1": 5], sideChatCountsByProjectID: ["p1": 1]
            )
        ]
        let loadedThreads = [
            SettingsProjectOverviewThread(environmentID: "studio", projectID: "p1", isSubagent: false, isSideChat: false, settledOverride: "settled", settledAtMs: 500),
            SettingsProjectOverviewThread(environmentID: "studio", projectID: "p1", isSubagent: false, isSideChat: true, settledOverride: "settled", settledAtMs: 500),
            SettingsProjectOverviewThread(environmentID: "studio", projectID: "p1", isSubagent: false, isSideChat: false, settledOverride: "settled", settledAtMs: 1_500),
        ]
        // 5 total - 1 sideChat = 4 listed older settled; 1 non-sideChat settled top-level thread has settledAtMs < 1000 => 3 unloaded.
        #expect(readUnloadedListedThreadCount(members: [member], threads: loadedThreads, olderSettledByEnvironment: exactTotals) == .known(3))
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

    @Test func scriptConfigurationAndMenuLabelMatchRNProjectScripts() {
        let setup = SettingsProjectActionScript(
            id: "s1", name: "Bootstrap", command: "pnpm install", icon: "play",
            runOnWorktreeCreate: true, runOnSettle: false, runAsCheck: true
        )
        #expect(setup.menuLabel == "Bootstrap (setup, check)")

        let env = SettingsProjectOverviewEnvironment(
            id: "studio", label: "Studio", displayURL: "studio.local",
            isConnected: true, canOperate: true, canReadFilesystem: true, canWriteSettings: true,
            supportsProjectOrganization: true, supportsProjectSettingsOverrides: true,
            defaultProjectScripts: [], projectSettingsFolded: true
        )
        let member = SettingsProjectOverviewMember(
            projectID: "p1", environmentID: "studio", title: "goat", hasCustomTitle: false,
            workspaceRoot: "/src/goat", storedScripts: [], scriptOverride: .none
        )
        let base = resolveProjectScriptConfiguration(environment: env, member: member)
        #expect(base.source == .unconfigured)
        #expect(projectScriptsInheritDefaults(environment: env, member: member))

        let file = SettingsProjectFileResult(status: .valid, relativePath: "goat.json", setupScript: setup)
        let effective = resolveProjectSetupScriptConfiguration(configuration: base, file: file)
        #expect(effective.source == .projectFile)
        #expect(effective.scripts.map(\.command) == ["pnpm install"])

        var optedOutMember = member
        optedOutMember.scriptOverride = .override([])
        let optedOutConfig = resolveProjectScriptConfiguration(environment: env, member: optedOutMember)
        #expect(optedOutConfig.source == .projectOverride)
        #expect(optedOutConfig.scripts.isEmpty)
        #expect(!projectScriptsInheritDefaults(environment: env, member: optedOutMember))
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

    @Test func appDestinationsAndScopeMenuWireProjectOverviewOnlyWhenCapable() {
        let previewWorkspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: previewWorkspace.navigator.registry, workspace: previewWorkspace)
        #expect(previewWorkspace.navigator.canOpen(.settingsProjectOverview))

        let unconfiguredWorkspace = WorkspaceViewModel(client: UnconfiguredGoatCoreClient(), identity: .dev)
        GoatAppDestinations.register(into: unconfiguredWorkspace.navigator.registry, workspace: unconfiguredWorkspace)
        #expect(!unconfiguredWorkspace.navigator.canOpen(.settingsProjectOverview))

        let store = SettingsScopeStore()
        let groups = [SettingsProjectGroup(key: "repo:goat", label: "goat-si/goat", archived: false)]
        let source = SettingsPageScopeSource(store: store, machines: { [] }, projectGroups: { groups })
        #expect(source.projectGroups == groups)
    }
}
