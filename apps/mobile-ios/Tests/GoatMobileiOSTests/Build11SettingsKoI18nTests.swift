import Foundation
import SwiftUI
import Testing
@testable import GoatMobileiOSCore

/// Focused Build 11 regression tests for P0-5 (Korean i18n & typography) and P1-6 (Settings NSNull & stuck spinners).
@Suite("Build 11 Settings Korean i18n, typography, NSNull & spinners", .serialized)
struct Build11SettingsKoI18nTests {
    // MARK: - P0-5: System locale default & Korean localization

    @Test func unsetLanguagePreferenceResolvesToSystemAndHonorsKoreanSystemLocale() {
        let unset = SettingsPreferenceDocument()
        #expect(unset.resolvedLanguage == "system")
        let resolvedKo = GoatL10n.resolveAppLocale(
            preference: unset.resolvedLanguage,
            systemLocales: ["ko-KR", "en-US"]
        )
        #expect(resolvedKo.identifier == "ko")

        let resolvedEn = GoatL10n.resolveAppLocale(
            preference: unset.resolvedLanguage,
            systemLocales: ["en-US"]
        )
        #expect(resolvedEn.identifier == "en")

        var blank = SettingsPreferenceDocument()
        blank.language = "   "
        #expect(blank.resolvedLanguage == "system")

        var explicitEn = SettingsPreferenceDocument()
        explicitEn.language = "en"
        #expect(explicitEn.resolvedLanguage == "en")
        #expect(
            GoatL10n.resolveAppLocale(
                preference: explicitEn.resolvedLanguage,
                systemLocales: ["ko-KR"]
            ).identifier == "en"
        )
    }

    @Test @MainActor func languagePageSelectsSystemDefaultWhenUnsetAndLocalizesInKorean() {
        let previous = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(previous) }

        let prefs = SettingsPreferences(storage: MemoryPreferenceStorage())
        let model = SettingsLanguagePageModel(preferences: prefs)

        GoatL10n.setActiveLocale(Locale(identifier: "en"))
        #expect(model.choices.first?.id == "system")
        #expect(model.choices.first?.label == "System default")
        #expect(model.choices.first?.isSelected == true)
        #expect(model.choices.first(where: { $0.id == "en" })?.isSelected == false)

        GoatL10n.setActiveLocale(Locale(identifier: "ko"))
        #expect(model.choices.first?.label == "시스템 기본값")
        #expect(model.choices.first?.isSelected == true)
    }

    @Test @MainActor func settingsRouteTitlesAndSharedErrorRetryResolveKoreanL10nKeys() {
        let previous = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(previous) }

        GoatL10n.setActiveLocale(Locale(identifier: "ko"))
        #expect(SettingsRouteName.settings.title == "설정")
        #expect(SettingsRouteName.settingsAccount.title == "계정")
        #expect(SettingsRouteName.settingsEnvironments.title == "기기")
        #expect(SettingsRouteName.settingsNotifications.title == "알림")
        #expect(SettingsRouteName.settingsAppearance.title == "모양")
        #expect(SettingsRouteName.settingsLanguage.title == "언어")
        #expect(SettingsRouteName.settingsArchive.title == "보관된 스레드")
        #expect(SettingsRouteName.settingsMemory.title == "메모리")
        #expect(SettingsRouteName.settingsDiagnostics.title == "진단")
        #expect(SettingsRouteName.settingsUsage.title == "사용량")
        #expect(SettingsRouteName.settingsScheduledTasks.title == "예약된 작업")

        let errorView = GoatErrorStateView(title: "오류", message: "실패", onRetry: {})
        #expect(errorView.retryTitle == "다시 시도")

        GoatL10n.setActiveLocale(Locale(identifier: "en"))
        #expect(SettingsRouteName.settings.title == "Settings")
        #expect(SettingsRouteName.settingsEnvironments.title == "Machines")
        #expect(SettingsRouteName.settingsAppearance.title == "Appearance")
        #expect(SettingsRouteName.settingsLanguage.title == "Language")
    }

    // MARK: - P0-5: Korean typography floor, weight & tracking bypass checks

    @Test func koreanTypographyHelpersFollowActiveLocaleAndEnforceTwelvePointFloor() {
        let previous = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(previous) }

        #expect(GoatL10n.clampedFontSize(.nan) == 12)
        #expect(GoatL10n.clampedFontSize(-.infinity) == 12)
        #expect(GoatL10n.clampedFontSize(9.5) == 12)
        #expect(GoatL10n.clampedFontSize(14) == 14)

        GoatL10n.setActiveLocale(Locale(identifier: "ko"))
        #expect(GoatTypography.resolvedWeight(for: .rowTitle) == .semibold)
        #expect(GoatTypography.resolvedWeight(for: .pill) == .semibold)
        #expect(GoatTypography.tracking(0.9) == 0)
        #expect(GoatTypography.tracking(.nan) == 0)
        #expect(GoatL10n.emphasisWeight() == .semibold)
        #expect(GoatL10n.tracking(for: 0.9) == 0)

        GoatL10n.setActiveLocale(Locale(identifier: "en"))
        #expect(GoatTypography.resolvedWeight(for: .rowTitle) == .medium)
        #expect(GoatTypography.resolvedWeight(for: .pill) == .medium)
        #expect(GoatTypography.tracking(0.9) == 0.9)
        #expect(GoatL10n.emphasisWeight() == .medium)
        #expect(GoatL10n.tracking(for: 0.9) == 0.9)

        // Effective typography locale: unoverridden sheets inherit activeLocale; explicit overrides win.
        let enUS = Locale(identifier: "en_US")
        let koKR = Locale(identifier: "ko_KR")
        let ko = Locale(identifier: "ko")
        let en = Locale(identifier: "en")
        #expect(GoatL10n.effectiveTypographyLocale(environmentLocale: enUS, activeLocale: ko, systemLocale: enUS).identifier == "ko")
        #expect(GoatL10n.effectiveTypographyLocale(environmentLocale: koKR, activeLocale: en, systemLocale: koKR).identifier == "en")
        #expect(GoatL10n.effectiveTypographyLocale(environmentLocale: ko, activeLocale: en, systemLocale: enUS).identifier == "ko")
        #expect(GoatL10n.effectiveTypographyLocale(environmentLocale: en, activeLocale: ko, systemLocale: koKR).identifier == "en")
    }

    @Test func designSystemChromeAndBrandGlyphHaveZeroTypographyOrTrackingBypass() throws {
        let mobileIOSRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()

        let chromeSource = try String(
            contentsOf: mobileIOSRoot.appendingPathComponent("Sources/DesignSystem/GoatChromeComponents.swift"),
            encoding: .utf8
        )
        #expect(!chromeSource.contains(".font(GoatTokens.Typography.pill)"))
        #expect(!chromeSource.contains(".font(GoatTokens.Typography.badge)"))
        #expect(!chromeSource.contains(".font(GoatTokens.Typography.caption)"))
        #expect(!chromeSource.contains(".font(GoatTokens.Typography.rowTitle)"))
        #expect(!chromeSource.contains(".font(GoatTokens.Typography.body)"))

        let brandSource = try String(
            contentsOf: mobileIOSRoot.appendingPathComponent("Sources/DesignSystem/GoatBrandGlyph.swift"),
            encoding: .utf8
        )
        #expect(!brandSource.contains(".tracking(0.9)"))
    }

    // MARK: - P1-6: NSNull frame decoding in LiveGoatCoreClientFrames+BotSettingsParsing

    @Test func fleetParsingHandlesNSNullLinkDeltaFieldsAndArrayElements() throws {
        let localRowJSON = Data("""
        {
          "nodeId": "hub-1",
          "name": "Mac Studio",
          "penNodeId": null,
          "status": {
            "state": "online",
            "link": null
          },
          "classes": ["macos", null, "arm64"],
          "facts": ["M2 Ultra", null],
          "missingClis": [null, "gh"],
          "routes": ["lan", null]
        }
        """.utf8)
        let localRow = try #require(JSONSerialization.jsonObject(with: localRowJSON) as? [String: Any])
        let parsedRow = try #require(
            LiveGoatCoreClientBotSettingsStore.parseFleetMachineRow(localRow, homeID: nil)
        )
        #expect(parsedRow.isHub == true)
        #expect(parsedRow.removable == false)
        #expect(parsedRow.classBadges == ["macos", "arm64"])
        #expect(parsedRow.facts == ["M2 Ultra"])
        #expect(parsedRow.missingCLIs == ["gh"])
        #expect(parsedRow.routesSummary == "lan")

        let snapshotJSON = Data("""
        {
          "type": "fleet_snapshot",
          "updated": null,
          "removed": null,
          "machines": [
            {
              "nodeId": "hub-1",
              "name": "Mac Studio",
              "status": { "state": "online", "link": null }
            },
            null
          ]
        }
        """.utf8)
        let snapshotRoot = try #require(JSONSerialization.jsonObject(with: snapshotJSON) as? [String: Any])
        let parsedPeers = try #require(
            LiveGoatCoreClientBotSettingsStore.parseFleetPeers(from: snapshotRoot, existing: [])
        )
        #expect(parsedPeers.count == 1)
        #expect(parsedPeers.first?.nodeID == "hub-1")
        #expect(parsedPeers.first?.isHub == true)

        let poolOwnerJSON = Data("""
        {
          "poolOwner": {
            "v": 1,
            "phase": "ready",
            "clusterId": "cluster-1",
            "nodeId": "hub-1",
            "generation": "2",
            "rosterRevision": "3",
            "roster": {
              "primary": "bot-1",
              "retired": null
            }
          }
        }
        """.utf8)
        let poolRoot = try #require(JSONSerialization.jsonObject(with: poolOwnerJSON) as? [String: Any])
        let owner = try #require(LiveBotPoolOwner.parse(from: poolRoot))
        #expect(owner.roster == ["primary": "bot-1"])
    }

    // MARK: - P1-6: SettingsHubNodesViewModel & SettingsScheduledTasksModel stuck spinners

    @Test @MainActor func hubNodesViewModelAlwaysClearsLoadingOnHubSwitchErrorAndDismissFailure() async {
        struct FakeHubError: LocalizedError {
            var errorDescription: String? { "hub rpc failed" }
        }

        @MainActor
        final class ControlledHubService: SettingsHubNodesServing {
            var targets: [SettingsHubTarget] = []
            var snapshotGate: CheckedContinuation<SettingsHubNodesSnapshot, any Error>?
            var shouldFailDismiss = false
            var shouldFailLoad = false

            func loadTargets() async -> [SettingsHubTarget] { targets }
            func loadSnapshot(hubID: String, hubLabel: String, hubConnected: Bool) async throws -> SettingsHubNodesSnapshot {
                if shouldFailLoad { throw FakeHubError() }
                return try await withCheckedThrowingContinuation { cont in
                    snapshotGate = cont
                }
            }
            func setAutoJoinCloudMachines(hubID: String, enabled: Bool) async throws {}
            func setAttachDisposableMachines(hubID: String, enabled: Bool) async throws {}
            func refreshDisposableMachines(hubID: String) async throws {}
            func setConnectProxy(hubID: String, enabled: Bool) async throws {}
            func checkAll(hubID: String) async throws {}
            func checkNode(hubID: String, nodeID: String) async throws {}
            func removeNode(hubID: String, nodeID: String) async throws {}
            func dismissNotice(hubID: String, noticeID: String) async throws {
                if shouldFailDismiss { throw FakeHubError() }
            }
            func setChildOptIn(hubID: String, nodeID: String, enabled: Bool) async throws {}
            func triggerChildSetup(hubID: String, nodeID: String) async throws {}
        }

        let hubA = SettingsHubTarget(id: "hub-a", label: "Hub A", connected: true)
        let hubB = SettingsHubTarget(id: "hub-b", label: "Hub B", connected: false)
        let service = ControlledHubService()
        service.targets = [hubA, hubB]

        let vm = SettingsHubNodesViewModel(service: service)
        let loadTask = Task { await vm.load() }
        while service.snapshotGate == nil { await Task.yield() }
        #expect(vm.loading == true)

        // Switching to a disconnected hub while Hub A's snapshot RPC is still in flight must clear loading immediately.
        await vm.selectHub(hubB.id)
        #expect(vm.loading == false)
        #expect(vm.snapshot == nil)

        // When Hub A finishes late, stale response must not overwrite state or leave loading stuck.
        service.snapshotGate?.resume(returning: SettingsHubNodesSnapshot(
            hubID: hubA.id,
            hubLabel: hubA.label,
            hubConnected: true,
            importNotices: [SettingsHubImportNotice(id: "n1", text: "Imported")]
        ))
        service.snapshotGate = nil
        await loadTask.value
        #expect(vm.loading == false)
        #expect(vm.snapshot == nil)

        // Failing initial load clears loading and populates actionError.
        service.shouldFailLoad = true
        await vm.selectHub(hubA.id)
        #expect(vm.loading == false)
        #expect(vm.actionError == "hub rpc failed")

        // Failing dismissNotice surfaces actionError and restores the notice instead of silently dropping errors.
        service.shouldFailLoad = false
        let reloadTask = Task { await vm.selectHub(hubA.id) }
        while service.snapshotGate == nil { await Task.yield() }
        service.snapshotGate?.resume(returning: SettingsHubNodesSnapshot(
            hubID: hubA.id,
            hubLabel: hubA.label,
            hubConnected: true,
            importNotices: [SettingsHubImportNotice(id: "n1", text: "Imported")]
        ))
        service.snapshotGate = nil
        await reloadTask.value
        #expect(vm.snapshot?.importNotices.count == 1)

        service.shouldFailDismiss = true
        await vm.dismissNotice("n1")
        #expect(vm.actionError == "hub rpc failed")
        #expect(vm.snapshot?.importNotices.count == 1)
    }

    @Test @MainActor func scheduledTasksModelNeverLeavesLoadingStuckOnCancelOrBatchCancel() async {
        let target = SettingsScheduledTasksTarget(id: "env-1", label: "Studio")
        @MainActor final class CancelBox { var shouldCancel = true }
        let cancelBox = CancelBox()
        let model = SettingsScheduledTasksModel(
            targets: [target],
            hasAvailableTargets: true,
            load: { _ in
                if cancelBox.shouldCancel { throw CancellationError() }
                return GoatScheduledTasksResult(tasks: [], timeZone: "UTC", canToggle: true, canRunNow: true)
            },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in }
        )

        // CancellationError during initial load must not strand state in .loading forever.
        await model.refresh(target)
        if case .loading = model.states[target.id] {
            Issue.record("state remained stuck in .loading after CancellationError")
        }
        if case .failed = model.states[target.id] {
            // Expected explicit recoverable failure state.
        } else {
            Issue.record("expected .failed state after CancellationError, got \(String(describing: model.states[target.id]))")
        }

        // Retry after cancellation recovers cleanly.
        cancelBox.shouldCancel = false
        await model.refresh(target)
        if case .loaded = model.states[target.id] {
            // Expected recovery.
        } else {
            Issue.record("expected .loaded state on retry, got \(String(describing: model.states[target.id]))")
        }

        // Batch cancellation across > maxConcurrentRefreshes targets must clear un-enqueued trailing targets too.
        let targets = (1...6).map { SettingsScheduledTasksTarget(id: "env-\($0)", label: "Host \($0)") }
        @MainActor final class BatchGate {
            var continuations: [CheckedContinuation<GoatScheduledTasksResult, any Error>] = []
        }
        let gate = BatchGate()
        let batchModel = SettingsScheduledTasksModel(
            targets: targets,
            hasAvailableTargets: true,
            load: { _ in
                try await withTaskCancellationHandler {
                    try await withCheckedThrowingContinuation { cont in
                        gate.continuations.append(cont)
                    }
                } onCancel: {
                    Task { @MainActor in
                        let pending = gate.continuations
                        gate.continuations.removeAll()
                        for cont in pending {
                            cont.resume(throwing: CancellationError())
                        }
                    }
                }
            },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in }
        )
        let batchTask = Task { await batchModel.refreshAll(targets) }
        while gate.continuations.count < 4 { await Task.yield() }
        batchTask.cancel()
        await batchTask.value

        for item in targets {
            if case .loading = batchModel.states[item.id] {
                Issue.record("batch target \(item.id) remained stuck in .loading after batch cancellation")
            }
        }

        // Disconnect while .loading must clear out of .loading into a recoverable .failed state.
        let disconnectTarget = SettingsScheduledTasksTarget(id: "env-disc", label: "Disconnect Host")
        let discGate = BatchGate()
        let discModel = SettingsScheduledTasksModel(
            targets: [disconnectTarget],
            hasAvailableTargets: true,
            load: { _ in
                try await withCheckedThrowingContinuation { cont in
                    discGate.continuations.append(cont)
                }
            },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in }
        )
        let discTask = Task { await discModel.refresh(disconnectTarget) }
        while discGate.continuations.isEmpty { await Task.yield() }
        #expect(discModel.states[disconnectTarget.id] == .loading)
        discModel.handleDisconnect(environmentID: disconnectTarget.id)
        if case .failed = discModel.states[disconnectTarget.id] {
            // Expected non-loading state after disconnect.
        } else {
            Issue.record("expected .failed after disconnect during loading, got \(String(describing: discModel.states[disconnectTarget.id]))")
        }
        let pending = discGate.continuations
        discGate.continuations.removeAll()
        pending.forEach { $0.resume(throwing: CancellationError()) }
        await discTask.value
    }
}
