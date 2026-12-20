import Foundation
import SwiftUI
import Testing
import XCTest
@testable import GoatMobileiOSCore

/// Focused Build 11 regression tests for P0-5 (Korean i18n & typography) and P1-6 (Settings NSNull & stuck spinners).
/// All Swift Testing cases pass explicit `Locale` values without mutating process-global `GoatL10n.activeLocale`,
/// avoiding cross-suite races when Swift Testing runs suites in parallel.
@Suite("Build 11 Settings Korean i18n, typography, NSNull & spinners")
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

    @Test @MainActor func languagePageSelectsSystemDefaultWhenUnsetAndLocalizesForExplicitLocale() {
        let prefs = SettingsPreferences(storage: MemoryPreferenceStorage())
        let model = SettingsLanguagePageModel(preferences: prefs)

        let enChoices = model.choices(locale: Locale(identifier: "en"))
        #expect(enChoices.first?.id == "system")
        #expect(enChoices.first?.label == "System default")
        #expect(enChoices.first?.isSelected == true)
        #expect(enChoices.first(where: { $0.id == "en" })?.isSelected == false)

        let koChoices = model.choices(locale: Locale(identifier: "ko"))
        #expect(koChoices.first?.label == "시스템 기본값")
        #expect(koChoices.first?.isSelected == true)
    }

    @Test func settingsRouteTitlesResolveKoreanEnglishAndAllCatalogLocales() {
        let ko = Locale(identifier: "ko")
        let en = Locale(identifier: "en")
        let ja = Locale(identifier: "ja")

        #expect(SettingsRouteName.settings.localizedTitle(locale: ko) == "설정")
        #expect(SettingsRouteName.settingsAccount.localizedTitle(locale: ko) == "계정")
        #expect(SettingsRouteName.settingsEnvironments.localizedTitle(locale: ko) == "기기")
        #expect(SettingsRouteName.settingsNotifications.localizedTitle(locale: ko) == "알림")
        #expect(SettingsRouteName.settingsAppearance.localizedTitle(locale: ko) == "모양")
        #expect(SettingsRouteName.settingsLanguage.localizedTitle(locale: ko) == "언어")
        #expect(SettingsRouteName.settingsArchive.localizedTitle(locale: ko) == "보관된 스레드")
        #expect(SettingsRouteName.settingsMemory.localizedTitle(locale: ko) == "메모리")
        #expect(SettingsRouteName.settingsDiagnostics.localizedTitle(locale: ko) == "진단")
        #expect(SettingsRouteName.settingsUsage.localizedTitle(locale: ko) == "사용량")
        #expect(SettingsRouteName.settingsScheduledTasks.localizedTitle(locale: ko) == "예약된 작업")

        #expect(SettingsRouteName.settings.localizedTitle(locale: en) == "Settings")
        #expect(SettingsRouteName.settingsEnvironments.localizedTitle(locale: en) == "Machines")
        #expect(SettingsRouteName.settingsAppearance.localizedTitle(locale: en) == "Appearance")
        #expect(SettingsRouteName.settingsLanguage.localizedTitle(locale: en) == "Language")
        #expect(SettingsRouteName.settingsScheduledTasks.localizedTitle(locale: en) == "Scheduled Tasks")
        #expect(SettingsRouteName.settingsScheduledTasks.localizedTitle(locale: ja) == GoatL10n.string(.fleetScheduledTasks, locale: ja))
    }

    // MARK: - P0-5: Korean typography floor, weight & tracking bypass checks

    @Test func koreanTypographyHelpersEnforceTwelvePointFloorWeightAndTracking() {
        #expect(GoatL10n.clampedFontSize(.nan) == 12)
        #expect(GoatL10n.clampedFontSize(-.infinity) == 12)
        #expect(GoatL10n.clampedFontSize(9.5) == 12)
        #expect(GoatL10n.clampedFontSize(14) == 14)

        let ko = Locale(identifier: "ko")
        let en = Locale(identifier: "en")
        let enUS = Locale(identifier: "en_US")
        let koKR = Locale(identifier: "ko_KR")

        #expect(GoatTypography.resolvedWeight(for: .rowTitle, locale: ko) == .semibold)
        #expect(GoatTypography.resolvedWeight(for: .pill, locale: ko) == .semibold)
        #expect(GoatTypography.tracking(0.9, locale: ko) == 0)
        #expect(GoatTypography.tracking(.nan, locale: en) == 0)
        #expect(GoatL10n.emphasisWeight(for: ko) == .semibold)
        #expect(GoatL10n.tracking(for: 0.9, locale: ko) == 0)

        #expect(GoatTypography.resolvedWeight(for: .rowTitle, locale: en) == .medium)
        #expect(GoatTypography.resolvedWeight(for: .pill, locale: en) == .medium)
        #expect(GoatTypography.tracking(0.9, locale: en) == 0.9)
        #expect(GoatL10n.emphasisWeight(for: en) == .medium)
        #expect(GoatL10n.tracking(for: 0.9, locale: en) == 0.9)

        // Effective typography locale: unoverridden sheets inherit activeLocale; explicit overrides win.
        #expect(GoatL10n.effectiveTypographyLocale(environmentLocale: enUS, activeLocale: ko, systemLocale: enUS).identifier == "ko")
        #expect(GoatL10n.effectiveTypographyLocale(environmentLocale: koKR, activeLocale: en, systemLocale: koKR).identifier == "en")
        #expect(GoatL10n.effectiveTypographyLocale(environmentLocale: ko, activeLocale: en, systemLocale: enUS).identifier == "ko")
        #expect(GoatL10n.effectiveTypographyLocale(environmentLocale: en, activeLocale: ko, systemLocale: koKR).identifier == "en")
    }

    @Test func designSystemChromeBrandGlyphAndSettingsViewsObserveLocaleWithoutTypographyBypass() throws {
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
        #expect(chromeSource.contains("@Environment(\\.locale)"))

        let brandSource = try String(
            contentsOf: mobileIOSRoot.appendingPathComponent("Sources/DesignSystem/GoatBrandGlyph.swift"),
            encoding: .utf8
        )
        #expect(!brandSource.contains(".tracking(0.9)"))

        for relativePath in [
            "Sources/Features/Settings/SettingsHubView.swift",
            "Sources/Features/Settings/Pages/SettingsChoicePages.swift",
            "Sources/Features/Settings/Pages/SettingsAppearancePage.swift",
            "Sources/Features/Settings/Machines/SettingsHubNodesPage.swift",
            "Sources/Features/Settings/ScheduledTasks/SettingsScheduledTasksPage.swift",
        ] {
            let source = try String(contentsOf: mobileIOSRoot.appendingPathComponent(relativePath), encoding: .utf8)
            #expect(source.contains("@Environment(\\.locale)"), "\(relativePath) must observe @Environment(\\.locale)")
        }
    }

    // MARK: - P1-6: NSNull frame decoding in LiveGoatCoreClientFrames+BotSettingsParsing

    @Test func fleetAndCapabilitiesParsingHandlesNSNullLinkDeltaFieldsAndArrayElements() throws {
        let capsJSON = Data(#"["host_memory", null, "goatBotHome", "bot_model_policy/1"]"#.utf8)
        let rawCaps = try JSONSerialization.jsonObject(with: capsJSON)
        let parsedCaps = LiveGoatCoreClientBotSettingsStore.parseHelloCapabilities(rawCaps)
        #expect(parsedCaps.hostMemory == true)
        #expect(parsedCaps.goatBotHome == true)
        #expect(parsedCaps.botModelPolicy == true)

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

    @Test @MainActor func hubNodesViewModelClearsLoadingClearsStaleSnapshotAndSurfacesErrors() async {
        struct FakeHubError: LocalizedError {
            var errorDescription: String? { "hub rpc failed" }
        }

        @MainActor
        final class ControlledHubService: SettingsHubNodesServing {
            var targets: [SettingsHubTarget] = []
            var snapshotGate: CheckedContinuation<SettingsHubNodesSnapshot, any Error>?
            var shouldFailDismiss = false
            var failingHubIDs: Set<String> = []

            func loadTargets() async -> [SettingsHubTarget] { targets }
            func loadSnapshot(hubID: String, hubLabel: String, hubConnected: Bool) async throws -> SettingsHubNodesSnapshot {
                if failingHubIDs.contains(hubID) { throw FakeHubError() }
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
        let hubC = SettingsHubTarget(id: "hub-c", label: "Hub C", connected: true)
        let service = ControlledHubService()
        service.targets = [hubA, hubB, hubC]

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

        // Load Hub A cleanly, then switch to failing connected Hub C: stale Hub A snapshot must be cleared.
        let loadHubA = Task { await vm.selectHub(hubA.id) }
        while service.snapshotGate == nil { await Task.yield() }
        service.snapshotGate?.resume(returning: SettingsHubNodesSnapshot(
            hubID: hubA.id,
            hubLabel: hubA.label,
            hubConnected: true,
            importNotices: [SettingsHubImportNotice(id: "n1", text: "Imported")]
        ))
        service.snapshotGate = nil
        await loadHubA.value
        #expect(vm.snapshot?.hubID == hubA.id)

        service.failingHubIDs = [hubC.id]
        await vm.selectHub(hubC.id)
        #expect(vm.loading == false)
        #expect(vm.snapshot == nil)
        #expect(vm.actionError == "hub rpc failed")

        // Failing dismissNotice surfaces actionError and restores the notice instead of silently dropping errors.
        service.failingHubIDs = []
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

    @Test @MainActor func scheduledTasksModelClearsLoadingRespectsCooldownAndHandlesBatchCancel() async {
        let target = SettingsScheduledTasksTarget(id: "env-1", label: "Studio")
        @MainActor final class CancelBox {
            var shouldCancel = true
            var loadCount = 0
        }
        let cancelBox = CancelBox()
        let model = SettingsScheduledTasksModel(
            targets: [target],
            hasAvailableTargets: true,
            load: { _ in
                cancelBox.loadCount += 1
                if cancelBox.shouldCancel { throw CancellationError() }
                return GoatScheduledTasksResult(tasks: [], timeZone: "UTC", canToggle: true, canRunNow: true)
            },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in }
        )
        model.connectionDebounceNanoseconds = 0
        model.transientFailureRetryCooldownSeconds = 60

        // Prime machine digest, then trigger a cancelling refresh.
        let onlineMachine = SettingsMachineRecord(id: target.id, label: target.label, status: .online)
        await model.syncConnectionStates([onlineMachine])
        #expect(cancelBox.loadCount == 1)
        if case let .failed(detail) = model.states[target.id] {
            #expect(detail != GoatL10n.string(.fleetLoadTasksFailed))
        } else {
            Issue.record("expected .failed state after CancellationError, got \(String(describing: model.states[target.id]))")
        }

        // Unchanged workspace churn within cooldown window must NOT trigger a retry storm.
        model.connectionChanged([onlineMachine])
        await model.waitForPendingConnectionRefreshesForTesting()
        #expect(cancelBox.loadCount == 1)

        // Manual retry after cancellation recovers cleanly.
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

/// Serialized XCTest coverage for process-global `GoatL10n.activeLocale` default-parameter propagation.
final class Build11SettingsKoI18nGlobalLocaleTests: XCTestCase {
    @MainActor
    func testActiveLocaleDefaultPropagationForTypographyRouteTitlesAndErrorRetry() {
        let previous = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(previous) }

        GoatL10n.setActiveLocale(Locale(identifier: "ko"))
        XCTAssertEqual(SettingsRouteName.settings.title, "설정")
        XCTAssertEqual(GoatTypography.resolvedWeight(for: .rowTitle), .semibold)
        XCTAssertEqual(GoatTypography.resolvedWeight(for: .pill), .semibold)
        XCTAssertEqual(GoatTypography.tracking(0.9), 0)
        XCTAssertEqual(GoatL10n.emphasisWeight(), .semibold)
        XCTAssertEqual(GoatL10n.tracking(for: 0.9), 0)

        let errorView = GoatErrorStateView(title: "오류", message: "실패", onRetry: {})
        XCTAssertEqual(errorView.retryTitle, "다시 시도")

        let prefs = SettingsPreferences(storage: MemoryPreferenceStorage())
        let languageModel = SettingsLanguagePageModel(preferences: prefs)
        XCTAssertEqual(languageModel.choices.first?.label, "시스템 기본값")

        GoatL10n.setActiveLocale(Locale(identifier: "en"))
        XCTAssertEqual(SettingsRouteName.settings.title, "Settings")
        XCTAssertEqual(GoatTypography.resolvedWeight(for: .rowTitle), .medium)
        XCTAssertEqual(GoatTypography.tracking(0.9), 0.9)
    }
}
