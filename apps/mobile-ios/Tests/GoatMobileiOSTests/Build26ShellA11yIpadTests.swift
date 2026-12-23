import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26 lane I8: AP-12, D3-NEW-03, D3-NEW-06, TH-11, TH-12, DM-05 and PL-03. AP-07 is in `CutoverTargetsIdentityTests`.
@MainActor
final class Build26ShellA11yIpadTests: XCTestCase {
    private nonisolated static let root = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    private static func source(_ path: String) throws -> String {
        try String(contentsOf: root.appendingPathComponent(path), encoding: .utf8)
    }

    private static let palettes: [GoatColorPalette] = GoatThemePaletteID.allCases.flatMap { [$0.lightPalette, $0.darkPalette] }

    // MARK: - AP-12 accessibility colors

    func testEachDiffColorChoiceShowsItsOwnColorsWhicheverIsOn() {
        for scheme in [ColorScheme.light, .dark] {
            var document = SettingsPreferenceDocument()
            let redGreen = document.rootPalette(host: nil, scheme: scheme)
            document.diffColorScheme = .blueOrange
            let blueOrange = document.rootPalette(host: nil, scheme: scheme)
            XCTAssertNotEqual(redGreen.diffAddForeground, blueOrange.diffAddForeground)
            XCTAssertEqual(document.diffSample(.redGreen, on: blueOrange, colorScheme: scheme).diffAddForeground, redGreen.diffAddForeground)
            XCTAssertEqual(document.diffSample(.blueOrange, on: blueOrange, colorScheme: scheme).diffAddForeground, blueOrange.diffAddForeground)
            document.diffColorScheme = nil
            XCTAssertEqual(document.diffSample(.redGreen, on: redGreen, colorScheme: scheme).diffRemoveForeground, redGreen.diffRemoveForeground)
            XCTAssertEqual(document.diffSample(.blueOrange, on: redGreen, colorScheme: scheme).diffRemoveForeground, blueOrange.diffRemoveForeground)
        }
    }

    func testAccessibilityColorsAreSavedUnderWebsNamesAndDefaultsAreAbsent() throws {
        let storage = MemoryPreferenceStorage()
        let model = SettingsAppearancePageModel(preferences: SettingsPreferences(storage: storage))
        XCTAssertFalse(model.highContrast)
        XCTAssertEqual(model.diffColorScheme, .redGreen)

        model.setHighContrast(true)
        model.setDiffColorScheme(.blueOrange)
        var saved = try XCTUnwrap(JSONSerialization.jsonObject(with: XCTUnwrap(storage.data)) as? [String: Any])
        XCTAssertEqual(saved["appearanceContrast"] as? Int, 135)
        XCTAssertEqual(saved["diffColorScheme"] as? String, "blue-orange")

        let reopened = SettingsPreferenceDocument(jsonObject: saved)
        XCTAssertTrue(reopened.resolvedHighContrast)
        XCTAssertEqual(reopened.resolvedDiffColorScheme, .blueOrange)

        model.setHighContrast(false)
        model.setDiffColorScheme(.redGreen)
        saved = try XCTUnwrap(JSONSerialization.jsonObject(with: XCTUnwrap(storage.data)) as? [String: Any])
        XCTAssertNil(saved["appearanceContrast"])
        XCTAssertNil(saved["diffColorScheme"])
    }

    func testUnknownAccessibilityValuesReadAsTheDefault() {
        let document = SettingsPreferenceDocument(jsonObject: ["appearanceContrast": "loud", "diffColorScheme": "pink"])
        XCTAssertFalse(document.resolvedHighContrast)
        XCTAssertEqual(document.resolvedDiffColorScheme, .redGreen)
    }

    func testHighContrastReachesSevenToOneTextAndThreeToOneBordersOnEveryTheme() {
        for palette in Self.palettes {
            let strong = palette.accessible(highContrast: true, diffColors: .redGreen)
            let surfaces = [strong.screen, strong.card, strong.groupedCard, strong.sheet, strong.recessedTray, strong.rowSelected]
            XCTAssertEqual(surfaces, [palette.screen, palette.card, palette.groupedCard, palette.sheet, palette.recessedTray, palette.rowSelected])
            for surface in surfaces {
                for ink in [strong.foreground, strong.foregroundMuted, strong.iconMuted, strong.focus, strong.warning, strong.danger, strong.statusOnline] {
                    XCTAssertGreaterThanOrEqual(ink.contrastRatio(against: surface), 7, "\(ink.hexString) on \(surface.hexString)")
                }
                XCTAssertGreaterThanOrEqual(strong.border.contrastRatio(against: surface), 3)
            }
            XCTAssertGreaterThanOrEqual(strong.diffAddForeground.contrastRatio(against: strong.diffAddSurface), 7)
            XCTAssertGreaterThanOrEqual(strong.diffRemoveForeground.contrastRatio(against: strong.diffRemoveSurface), 7)
            XCTAssertGreaterThanOrEqual(strong.terminalMuted.contrastRatio(against: strong.terminalCanvas), 7)
        }
    }

    func testBlueOrangeDiffsUseNoRedOrGreenAndStayReadable() {
        for palette in Self.palettes {
            let safe = palette.accessible(highContrast: false, diffColors: .blueOrange)
            XCTAssertGreaterThan(safe.diffAddForeground.blue, safe.diffAddForeground.red, "added lines are blue")
            XCTAssertGreaterThan(safe.diffAddForeground.blue, safe.diffAddForeground.green)
            XCTAssertGreaterThan(safe.diffRemoveForeground.red, safe.diffRemoveForeground.blue, "removed lines are orange")
            XCTAssertGreaterThan(safe.diffAddSurface.blue, safe.diffAddSurface.red)
            XCTAssertGreaterThan(safe.diffRemoveSurface.red, safe.diffRemoveSurface.blue)
            XCTAssertGreaterThanOrEqual(safe.diffAddForeground.contrastRatio(against: safe.diffAddSurface), 4.5)
            XCTAssertGreaterThanOrEqual(safe.diffRemoveForeground.contrastRatio(against: safe.diffRemoveSurface), 4.5)
            XCTAssertGreaterThanOrEqual(safe.diffHunkForeground.contrastRatio(against: safe.diffHunkSurface), 4.5)
            XCTAssertNotEqual(safe.diffHunkForeground, safe.diffAddForeground, "a hunk header must not look like an added line")
            XCTAssertEqual(safe.danger, palette.danger, "only diff colors change")
        }
    }

    func testTheAppRootDrawsWithTheAccessibilityColorsOverThePhonesAndTheComputersTheme() throws {
        var document = SettingsPreferenceDocument()
        document.darkThemeId = "ocean"
        let ocean = GoatThemePaletteID.ocean.darkPalette
        let host = GoatThemePaletteID.ember.darkPalette
        XCTAssertEqual(document.rootPalette(host: nil, scheme: .dark), ocean)
        XCTAssertEqual(document.rootPalette(host: host, scheme: .dark), host)

        document.appearanceContrast = SettingsAppearanceContrast.high
        document.diffColorScheme = .blueOrange
        XCTAssertEqual(document.rootPalette(host: nil, scheme: .dark), ocean.accessible(highContrast: true, diffColors: .blueOrange))
        XCTAssertEqual(document.rootPalette(host: host, scheme: .dark), host.accessible(highContrast: true, diffColors: .blueOrange))
        XCTAssertNotEqual(document.rootPalette(host: host, scheme: .dark), host)
        XCTAssertTrue(try Self.source("Sources/App/GoatAppRootView.swift").contains(".rootPalette("))
        XCTAssertTrue(try Self.source("Sources/Features/Settings/Pages/SettingsAppearancePage.swift").contains("SettingsAppearanceAccessibilitySection("))
    }

    // MARK: - D3-NEW-03 Date operators

    func testNoSourceFileHasDateLessOrEqualOrGreaterOrEqual() throws {
        let result = try DateComparisonScan.violations(under: Self.root, paths: ["Extensions", "Sources"])
        XCTAssertGreaterThan(result.scannedFiles, 1_000)
        // Numbers with a date's name: milliseconds, uptime seconds and counters.
        let numbers = [
            "if let row, row.updatedAt >= envelope.updatedAt {",
            "guard let last = lastTouchEnd, now >= last, now - last <= Self.window else { return false }",
            "if let deadline = approvalDeadline, now() >= deadline.at {",
            "deadline.requestID == pending.requestId, now() >= deadline.at else { return }",
            "if requestedAt >= lastAppliedOutboxRequest {",
            "guard isValidSessionID(d.sessionId), validID(d.epoch) != nil, d.expiresAt > 0, d.expiresAt <= maxSafeWireInteger,",
            "if let opensAt, now >= opensAt { isOpen = true }",
        ]
        XCTAssertEqual(result.violations.filter { !numbers.contains($0.text) }.map(\.description), [])
        XCTAssertEqual(Set(result.violations.map(\.text)), Set(numbers), "take a line out of the list when it is gone")
    }

    func testTheDateScanFindsDatesAndLeavesNumbersAlone() {
        let dates = ["now >= expiresAt", "if now >= snapshot.expiresAt, let activity {", "until <= now", "x.map { $0.updatedAt >= cutoff }",
                     "guard Date() <= limit else { return }", "a.snoozedUntil! <= b", "if now() >= deadline.at {",
                     "precondition(startedAt <= limit)", "isValid(startedAt <= limit)", "min(count, (startedAt >= limit) ? 1 : 0)"]
        for line in dates { XCTAssertEqual(DateComparisonScan.violations(in: line).count, 1, line) }
        let fine = ["count >= 2", "!(now < expiresAt)", "// now >= expiresAt", "let s = \"now >= expiresAt\"", "expiresAtMs >= nowMs", "width <= maxWidth",
                    "elapsed(since: lastPushedAt) >= minInterval", "now.timeIntervalSince(entry.startedAt) >= cutoff", "updatedAt >= 0",
                    "nowMs <= entry.expiresAt"]
        for line in fine { XCTAssertEqual(DateComparisonScan.violations(in: line), [], line) }
    }

    func testAWidgetSnapshotExpiresAtItsDeadline() {
        let deadline = Date(timeIntervalSince1970: 1_000)
        let snapshot = WidgetSharedActivitySnapshot(updatedAt: deadline.addingTimeInterval(-60), expiresAt: deadline, activity: nil)
        XCTAssertFalse(snapshot.isExpired(at: deadline.addingTimeInterval(-1)))
        XCTAssertTrue(snapshot.isExpired(at: deadline))
        XCTAssertTrue(snapshot.isExpired(at: deadline.addingTimeInterval(1)))
    }

    // MARK: - D3-NEW-06 Usage limits refresh

    func testRefreshingLimitsAsksTheComputerToCheckAgainBeforeReadingUsage() async throws {
        let (client, bridge, envID) = await Build25AppearanceNotifTests.connectedClient()
        let calls = Build26CallLog()
        bridge.rpcResponder = { method, params in
            calls.append(method, params)
            return (true, "{}", nil)
        }
        let model = UsageViewModel(service: ClientUsageService(client: client), tabParam: "limits")
        await model.loadIfNeeded()
        XCTAssertFalse(calls.methods.contains("refresh_providers"), "opening the page only reads")
        XCTAssertEqual(model.snapshot.environments.map(\.id), [envID])

        calls.reset()
        await model.refresh()
        let refresh = try XCTUnwrap(calls.methods.firstIndex(of: "refresh_providers"), "calls: \(calls.methods)")
        let read = try XCTUnwrap(calls.methods.firstIndex(of: "query_usage"))
        XCTAssertLessThan(refresh, read, "the new limits arrive before the read")
        XCTAssertEqual(calls.methods.filter { $0 == "refresh_providers" }.count, 1)
        XCTAssertEqual(model.limitsRefreshFailedLabels, [])
    }

    func testAComputerThatRefusesTheRefreshIsNamedAndClearedByTheNextGoodOne() async {
        let (client, bridge, envID) = await Build25AppearanceNotifTests.connectedClient()
        let refuses = Build26Flag(true)
        bridge.rpcResponder = { method, _ in
            if method == "refresh_providers", refuses.value { return (false, nil, "provider probe failed") }
            return (true, "{}", nil)
        }
        let model = UsageViewModel(service: ClientUsageService(client: client), tabParam: "limits")
        await model.loadIfNeeded()
        await model.refresh()
        XCTAssertEqual(model.limitsRefreshFailedLabels, model.snapshot.environments.filter { $0.id == envID }.map(\.label))
        XCTAssertEqual(model.limitsRefreshFailedLabels.count, 1)
        XCTAssertNil(model.loadError, "the last known limits stay on screen")
        XCTAssertFalse(model.isRefreshing)

        refuses.value = false
        await model.refresh()
        XCTAssertEqual(model.limitsRefreshFailedLabels, [])
    }

    func testOnlySelectedConnectedComputersAreAskedAndOnlyFromLimits() async {
        let service = LimitsService()
        let model = UsageViewModel(service: service, tabParam: "limits")
        await model.loadIfNeeded()
        await model.refresh()
        XCTAssertEqual(service.asked, [["a", "b"]], "the offline computer is not asked")
        XCTAssertEqual(model.limitsRefreshFailedLabels, ["Bravo"])

        model.toggleEnvironment("b")
        XCTAssertEqual(model.limitsRefreshFailedLabels, [], "a computer that is not shown is not named")
        await model.refresh()
        XCTAssertEqual(service.asked.last, ["a"])

        model.selectTab(.usage)
        await model.refresh()
        XCTAssertEqual(service.asked.count, 2, "the token history does not probe providers")
    }

    func testTheRefreshNoticeNamesTheComputersInEveryLanguage() throws {
        let labels = ["Mac Studio", "Laptop"]
        XCTAssertEqual(
            UsageLimitsRefreshNotice.text(labels: labels, locale: Locale(identifier: "en")),
            "Mac Studio, Laptop could not refresh limits. Showing the last known values."
        )
        var texts: Set<String> = []
        for locale in GoatSupportedLocale.allCases {
            let text = UsageLimitsRefreshNotice.text(labels: labels, locale: Locale(identifier: locale.rawValue))
            XCTAssertTrue(text.contains("Mac Studio, Laptop"), text)
            texts.insert(text)
        }
        XCTAssertEqual(texts.count, GoatSupportedLocale.allCases.count, "every language has its own text")
        let pane = try Self.source("Sources/Features/Usage/UsageLimitsPane.swift")
        XCTAssertTrue(pane.contains("UsageLimitsRefreshNotice(labels: viewModel.limitsRefreshFailedLabels"))
    }
}

// MARK: - Fixtures

final class Build26CallLog: @unchecked Sendable {
    private let lock = NSLock()
    private var calls: [(method: String, params: String)] = []
    func append(_ method: String, _ params: String) { lock.withLock { calls.append((method, params)) } }
    func reset() { lock.withLock { calls.removeAll() } }
    var methods: [String] { lock.withLock { calls.map(\.method) } }
}

final class Build26Flag: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Bool
    init(_ value: Bool) { stored = value }
    var value: Bool {
        get { lock.withLock { stored } }
        set { lock.withLock { stored = newValue } }
    }
}

private final class LimitsService: UsageServiceProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var log: [[String]] = []
    var asked: [[String]] { lock.withLock { log } }

    func consumeResetCredit(accountID: String) async throws -> UsageResetCreditOutcome { .noCredit }

    func loadUsage(window: UsageWindow) async throws -> UsageSnapshot {
        UsageSnapshot(environments: [
            UsageEnvironmentRecord(id: "a", label: "Alpha", enabled: true, connected: true),
            UsageEnvironmentRecord(id: "b", label: "Bravo", enabled: true, connected: true),
            UsageEnvironmentRecord(id: "c", label: "Charlie", enabled: true, connected: false),
        ])
    }

    func refreshLimits(on targets: [UsageLimitsRefreshTarget]) async throws -> Set<String> {
        lock.withLock { log.append(targets.map(\.id)) }
        return targets.contains { $0.id == "b" } ? ["b"] : []
    }
}
