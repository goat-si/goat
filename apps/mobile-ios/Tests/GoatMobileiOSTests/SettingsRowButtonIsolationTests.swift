import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Pass-10 P10T2-06, P10T2-07, P10T2-10. A finger tap on a List cell reaches SwiftUI as the cell's highlight,
/// selection and primary action. When the row holds default-styled buttons, that runs every enabled button in
/// the row, so Deny also approves and a tap beside Save token clears the token. These tests host the real row in
/// a List, drive the cell the way UIKit does for a tap, and check which client calls ran.
/// A trailing one-button row is the sentinel: its action is queued after any action the tap started, so once
/// it has run, every action the tap could have started has run too. If it never runs, the harness is broken.
@MainActor
final class SettingsRowButtonIsolationTests: XCTestCase {
    #if canImport(UIKit)
    fileprivate final class Log { var entries: [String] = [] }

    fileprivate func host<Content: View>(_ log: Log, @ViewBuilder rows: () -> Content) -> (UIWindow, UICollectionView) {
        let list = List {
            rows()
            Section { Button("Sentinel") { Task { log.entries.append("sentinel") } } }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        #endif
        let controller = UIHostingController(rootView: list)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 402, height: 4000))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        var collection: UICollectionView?
        XCTAssertTrue(pump { collection = Self.find(UICollectionView.self, in: controller.view); return (collection?.numberOfSections ?? 0) > 1 },
                      "the List did not lay out")
        return (window, collection!)
    }

    /// Runs the main run loop until the condition holds or the bounded timeout ends.
    private func pump(timeout: TimeInterval = 10, until condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while !condition(), Date() < deadline { RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02)) }
        return condition()
    }

    private static func find<T: UIView>(_ type: T.Type, in view: UIView) -> T? {
        if let match = view as? T { return match }
        for child in view.subviews { if let match = find(type, in: child) { return match } }
        return nil
    }

    /// What UIKit does for a finger tap on a cell: highlight, unhighlight, select if allowed, then the primary action.
    private func tapRow(_ collection: UICollectionView, _ indexPath: IndexPath) {
        collection.layoutIfNeeded()
        collection.scrollToItem(at: indexPath, at: .centeredVertically, animated: false)
        collection.layoutIfNeeded()
        guard let delegate = collection.delegate else { return XCTFail("the List has no collection delegate") }
        let highlights = delegate.collectionView?(collection, shouldHighlightItemAt: indexPath) ?? true
        if highlights {
            delegate.collectionView?(collection, didHighlightItemAt: indexPath)
            delegate.collectionView?(collection, didUnhighlightItemAt: indexPath)
        }
        guard highlights else { return }
        if delegate.collectionView?(collection, shouldSelectItemAt: indexPath) ?? true {
            collection.selectItem(at: indexPath, animated: false, scrollPosition: [])
            delegate.collectionView?(collection, didSelectItemAt: indexPath)
        }
        // iOS 16+: a tap outside editing also performs the cell's primary action.
        if delegate.collectionView?(collection, canPerformPrimaryActionForItemAt: indexPath) ?? true {
            delegate.collectionView?(collection, performPrimaryActionForItemAt: indexPath)
        }
    }

    /// Taps the row under test, then the sentinel, and returns what ran before the sentinel.
    fileprivate func actionsAfterTapping(_ indexPath: IndexPath, in collection: UICollectionView, log: Log) -> [String] {
        tapRow(collection, indexPath)
        let sentinel = IndexPath(item: 0, section: collection.numberOfSections - 1)
        tapRow(collection, sentinel)
        XCTAssertTrue(pump { log.entries.contains("sentinel") }, "the sentinel row did not run; the tap harness is not reaching SwiftUI")
        return log.entries.filter { $0 != "sentinel" }
    }
    #endif

    func testATapOnAConnectorApprovalRunsNeitherDenyNorApprove() throws {
        #if canImport(UIKit)
        let log = Log()
        let model = SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { _ in false }, onOpen: { _ in }, perform: { action in
            if case let .decideApproval(_, _, approve) = action { log.entries.append(approve ? "approve" : "deny") }
            return nil
        })
        let approval = SettingsConnectorApproval(id: "approval", hash: "hash", connectorID: "mail", origin: nil,
            details: .draft(from: "Owner", to: ["recipient@example.invalid"], cc: [], bcc: [], subject: "Draft", body: "Body", attachmentNames: []))
        let (window, collection) = host(log) { Section { SettingsConnectorApprovalRow(model: model, approval: approval) } }
        defer { window.isHidden = true }
        let ran = actionsAfterTapping(IndexPath(item: 0, section: 0), in: collection, log: log)
        XCTAssertFalse(ran.contains("approve"), "a tap in the approval row approved: \(ran)")
        XCTAssertTrue(ran.isEmpty, "a tap on the row ran \(ran)")
        #else
        throw XCTSkip("List row taps need UIKit")
        #endif
    }

    func testATapOnAConnectorRowRunsNoConnectorAction() throws {
        #if canImport(UIKit)
        let log = Log()
        let model = SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { _ in false }, onOpen: { _ in },
            setEnabled: { id, enabled in log.entries.append("enabled:\(id):\(enabled)") },
            perform: { action in log.entries.append("\(action)"); return nil })
        let connector = SettingsBotConnector(id: "mail", displayName: "Mail", enabled: true, onboardingState: "connected", health: "ok", oauthSupported: true)
        let (window, collection) = host(log) { Section { SettingsConnectorItem(model: model, connector: connector, bot: nil) } }
        defer { window.isHidden = true }
        let ran = actionsAfterTapping(IndexPath(item: 0, section: 0), in: collection, log: log)
        XCTAssertTrue(ran.isEmpty, "a tap on the connector row ran \(ran)")
        #else
        throw XCTSkip("List row taps need UIKit")
        #endif
    }

    func testATapOnAChannelConnectionRowRunsNoChannelAction() throws {
        #if canImport(UIKit)
        let log = Log()
        let model = SettingsBotChannelsModel(load: { .noComputer }, run: { operation in
            log.entries.append("\(operation)")
            return .message("Done")
        })
        let connection = SettingsBotChannelConnection(id: "slack", platform: .slack, name: "Slack", status: "connected",
            linkedUsers: [.init(id: "user", displayName: "Sample user", goatAccountID: "account")], mode: "oauthManaged",
            authMode: "linked", runtimeMode: "full-access", inboundDirect: false, outboundDirect: false,
            bindings: [.init(scopeID: "C12345678", botID: "bot")])
        let (window, collection) = host(log) {
            Section { SettingsChannelConnectionRow(model: model, platform: .slack, connection: connection) }
        }
        defer { window.isHidden = true }
        let ran = actionsAfterTapping(IndexPath(item: 0, section: 0), in: collection, log: log)
        XCTAssertTrue(ran.isEmpty, "a tap on the connection card ran \(ran)")
        #else
        throw XCTSkip("List row taps need UIKit")
        #endif
    }

    func testATapInTheBriefingTimeRowDoesNotSave() throws {
        #if canImport(UIKit)
        let log = Log()
        let model = SettingsBotProactiveModel(load: { .preview(environmentID: "home") },
            save: { _, settings in log.entries.append("save:\(settings.morningBriefingTime)") })
        let (window, collection) = host(log) { SettingsBotProactiveSection(model: model) }
        defer { window.isHidden = true }
        XCTAssertTrue(pump { collection.numberOfSections > 4 }, "proactive settings did not load")
        // Sections: Proactive Bot, Proactivity level, Morning schedule (time field and Save first), ...
        let ran = actionsAfterTapping(IndexPath(item: 0, section: 2), in: collection, log: log)
        XCTAssertTrue(ran.isEmpty, "a tap in the briefing time row ran \(ran)")
        #else
        throw XCTSkip("List row taps need UIKit")
        #endif
    }

    func testATapOnTheDiscordTokenRowRunsNeitherSaveNorClear() throws {
        #if canImport(UIKit)
        let log = Log()
        let sample = SettingsBotProactiveSnapshot.preview(environmentID: "home")
        let snapshot = SettingsBotProactiveSnapshot(environmentID: "home", computer: sample.computer, connected: true, canWrite: true,
            canOperate: true, discordTokenConfigured: true, settings: sample.settings, audit: [])
        let model = SettingsBotProactiveModel(load: { snapshot }, save: { _, _ in log.entries.append("save") },
            token: { _, value in log.entries.append(value.map { "save token:\($0)" } ?? "clear token") })
        let (window, collection) = host(log) { SettingsBotProactiveSection(model: model) }
        defer { window.isHidden = true }
        XCTAssertTrue(pump { collection.numberOfSections > 4 }, "proactive settings did not load")
        // Proactive sources: Threads, GitHub, Slack, Slack IDs, Discord, Discord IDs, status, token field, then Save token and Clear.
        // A token is configured, so Clear is enabled; a tap on the row must not clear it.
        let sources = 3
        let ran = actionsAfterTapping(IndexPath(item: collection.numberOfItems(inSection: sources) - 1, section: sources), in: collection, log: log)
        XCTAssertTrue(ran.isEmpty, "a tap on the token buttons row ran \(ran)")
        #else
        throw XCTSkip("List row taps need UIKit")
        #endif
    }
}

extension SettingsRowButtonIsolationTests {
    func testATapOnAWebSessionNameDoesNotRevokeIt() throws {
        #if canImport(UIKit)
        let log = Log()
        let row = SettingsWebSessionRow(id: "web", origin: "https://app.example.invalid", detail: "Safari on Mac",
            timeLabel: "Signed in today", revokeLabel: "Revoke", revokeAccessibility: "Revoke session on https://app.example.invalid")
        let (window, collection) = host(log) { Section { SettingsWebSessionRowView(row: row) { log.entries.append("revoke") } } }
        defer { window.isHidden = true }
        let ran = actionsAfterTapping(IndexPath(item: 0, section: 0), in: collection, log: log)
        XCTAssertTrue(ran.isEmpty, "a tap on the session text ran \(ran)")
        #else
        throw XCTSkip("List row taps need UIKit")
        #endif
    }

    func testATapOnAMeshDeviceNameDoesNotStartRevoke() throws {
        #if canImport(UIKit)
        let log = Log()
        let row = SettingsMeshDeviceRow(id: "phone", name: "iPhone", detail: "Paired today", revokeLabel: "Revoke")
        let (window, collection) = host(log) { Section { SettingsMeshDeviceRowView(row: row) { log.entries.append("revoke") } } }
        defer { window.isHidden = true }
        let ran = actionsAfterTapping(IndexPath(item: 0, section: 0), in: collection, log: log)
        XCTAssertTrue(ran.isEmpty, "a tap on the device text ran \(ran)")
        #else
        throw XCTSkip("List row taps need UIKit")
        #endif
    }
}

/// Pass-12 P12O1-03/04/05/08: rows that hold text and one button. A tap on the text must not run the button (RN runs
/// only the pressed control); P12O1-03 can delete a checkout.
extension SettingsRowButtonIsolationTests {
    private func assertRowTapRunsNothing<Row: View>(_ name: String, @ViewBuilder row: (@escaping () -> Void) -> Row) {
        #if canImport(UIKit)
        let log = Log()
        let (window, collection) = host(log) { Section { row { log.entries.append(name) } } }
        defer { window.isHidden = true }
        let ran = actionsAfterTapping(IndexPath(item: 0, section: 0), in: collection, log: log)
        XCTAssertTrue(ran.isEmpty, "a tap on the \(name) row ran \(ran)")
        #endif
    }

    func testATapOnACheckoutDoesNotRemoveIt() throws {
        #if !canImport(UIKit)
        throw XCTSkip("List row taps need UIKit")
        #else
        assertRowTapRunsNothing("remove checkout") { remove in
            ProjectCheckoutRow(environmentLabel: "Studio", displayURL: "studio.local", workspaceRoot: "/Users/me/goat",
                               showsRemove: true, removeDisabled: false, remove: remove)
        }
        #endif
    }

    func testATapOnTheAutoSettleMismatchDoesNotApplyDefaults() throws {
        #if !canImport(UIKit)
        throw XCTSkip("List row taps need UIKit")
        #else
        assertRowTapRunsNothing("apply auto-settle") { apply in
            SettingsAutoSettleMismatchRow(summary: "Studio settles after 7 days; Mini after 30.", apply: apply)
        }
        #endif
    }

    func testATapOnResetCreditsDoesNotSpendOne() throws {
        #if !canImport(UIKit)
        throw XCTSkip("List row taps need UIKit")
        #else
        assertRowTapRunsNothing("use reset credit") { use in
            UsageResetCreditsRow(summary: "1 reset credit available", actionLabel: "Use 1 credit", actionDisabled: false,
                                 canManage: true, use: use)
        }
        #endif
    }

    func testATapOnTheArchiveErrorDoesNotRetry() throws {
        #if !canImport(UIKit)
        throw XCTSkip("List row taps need UIKit")
        #else
        assertRowTapRunsNothing("archive retry") { retry in
            SettingsArchiveErrorRow(title: "Couldn't load archived threads", message: "Studio is offline.", retry: retry)
        }
        #endif
    }

    func testATapOnTheAccountCardsRunsNothing() throws {
        #if !canImport(UIKit)
        throw XCTSkip("List row taps need UIKit")
        #else
        assertRowTapRunsNothing("pair") { pair in
            SettingsAccountEmptyRow(title: "No machine paired", detail: "Pair a machine to see its account.",
                                    action: "Pair a machine", pair: pair)
        }
        assertRowTapRunsNothing("account retry") { retry in
            SettingsAccountErrorRow(error: "Could not load account status.", retryTitle: "Retry", retryDisabled: false, retry: retry)
        }
        #endif
    }

    func testATapOnAScheduledTaskCrudRowBackgroundRunsNoAction() throws {
        #if !canImport(UIKit)
        throw XCTSkip("List row taps need UIKit")
        #else
        let log = Log()
        let target = SettingsScheduledTasksTarget(id: "studio", label: "Studio")
        let task = GoatScheduledTask(
            id: "t1",
            projectID: "p1",
            title: "Daily check",
            prompt: "Check CI",
            enabled: true,
            schedule: .fixedTime(timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5])
        )
        let result = GoatScheduledTasksResult(
            tasks: [task],
            timeZone: "UTC",
            canToggle: true,
            canRunNow: true,
            mobileRoutineCrud: true,
            canWrite: true
        )
        let model = SettingsScheduledTasksModel(
            targets: [target],
            hasAvailableTargets: true,
            load: { _ in result },
            setEnabled: { _, _, _ in log.entries.append("toggle") },
            runNow: { _, _ in log.entries.append("runNow") },
            deleteTask: { _, _ in log.entries.append("delete") },
            onOpen: { req in log.entries.append("open:\(req.name.rawValue)") }
        )
        let (window, collection) = host(log) {
            Section { SettingsScheduledTaskCrudRow(model: model, task: task, target: target, result: result, now: Date()) }
        }
        defer { window.isHidden = true }
        let ran = actionsAfterTapping(IndexPath(item: 0, section: 0), in: collection, log: log)
        XCTAssertTrue(ran.isEmpty, "a cell-background tap on the CRUD row must not trigger actions: \(ran)")
        #endif
    }

    // Device finding (cutover rerun on 436a59e9fe8b): on Machine detail a tap on the Remove row beside its label did
    // nothing; only the label took taps. A row that is one button takes the tap on its whole cell, as RN's
    // full-width pressable (SettingsActionRow).
    private func assertRowTapRuns<Row: View>(_ name: String, @ViewBuilder row: (@escaping (String) -> Void) -> Row) {
        #if canImport(UIKit)
        let log = Log()
        let (window, collection) = host(log) { row { log.entries.append($0) } }
        defer { window.isHidden = true }
        let ran = actionsAfterTapping(IndexPath(item: 0, section: 0), in: collection, log: log)
        XCTAssertEqual(ran, [name], "a tap on the \(name) row ran \(ran)")
        #endif
    }

    func testATapAnywhereOnASingleButtonMachineRowRunsIt() throws {
        #if !canImport(UIKit)
        throw XCTSkip("List row taps need UIKit")
        #else
        assertRowTapRuns("remove") { run in
            Section { SettingsMachineActionRow(title: "Remove", systemImage: "trash", destructive: true,
                                               accessibilityLabel: "Remove environment") { run("remove") } }
        }
        assertRowTapRuns("select:full") { run in
            SettingsHostExecutionSection(
                execution: SettingsHostExecutionPresentation(title: "Execution", updateMessage: nil, selectedID: nil,
                    choices: [SettingsHostExecutionChoice(id: "full", label: "Full access")], showsReset: false,
                    resetTitle: "Reset", failureMessage: nil, disabled: false),
                select: { run("select:\($0)") }, reset: { run("reset") })
        }
        assertRowTapRuns("toggle:pr") { run in
            SettingsPullRequestRoutingSection(
                routing: SettingsPullRequestRoutingPresentation(title: "Pull requests", rows: [
                    SettingsPullRequestRoutingRow(id: "pr", label: "GitHub", subtitle: "Off", valueLabel: "Off", expanded: false,
                                                  accessibilityLabel: "GitHub", options: []),
                ], footer: ""),
                toggle: { run("toggle:\($0)") }, select: { _, _ in run("select") })
        }
        #endif
    }
}

extension SettingsRowButtonIsolationTests {
    // P19K-01: the Channels platform pills share one row; a tap on the row background selects no platform.
    func testATapOnTheChannelsPlatformPillRowSelectsNoPlatform() throws {
        #if canImport(UIKit)
        let log = Log()
        let (window, collection) = host(log) {
            Section {
                SettingsChannelPlatformPills(platforms: SettingsBotChannelPlatform.allCases, selection: nil) {
                    log.entries.append("select:\($0?.rawValue ?? "all")")
                }
            }
        }
        defer { window.isHidden = true }
        let ran = actionsAfterTapping(IndexPath(item: 0, section: 0), in: collection, log: log)
        XCTAssertTrue(ran.isEmpty, "a tap on the pill row ran \(ran)")
        #else
        throw XCTSkip("List row taps need UIKit")
        #endif
    }
}
