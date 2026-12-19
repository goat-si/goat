import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class TerminalLauncherLogicTests: XCTestCase {

    // MARK: - Constants

    func testConstantsMatchRN() {
        XCTAssertEqual(TerminalLauncherLogic.recentFolderLimit, 6)
        XCTAssertEqual(TerminalLauncherLogic.homeFolder, "~")
        XCTAssertEqual(TerminalLauncherLogic.terminalMachineSearchMin, 5)
        XCTAssertEqual(TerminalLauncherLogic.recentMachineLimit, 3)
        XCTAssertEqual(TerminalLauncherLogic.noProjectStartLocationID, "goat2-folder:~")
    }

    // MARK: - Recent Folder Chips & Path Helpers

    func testRecentFolderChipsKeepsAtMostSixNewestFirstDeduplicatedThenHome() {
        var folders = (0..<9).map { TerminalLauncherLogic.FolderUsage(path: "/w/p\($0)", usedAtMs: Int64($0)) }
        folders.append(TerminalLauncherLogic.FolderUsage(path: "/w/p8/", usedAtMs: 1))

        let chips = TerminalLauncherLogic.recentFolderChips(folders)
        XCTAssertEqual(chips.count, 7)
        XCTAssertEqual(chips.prefix(6).map(\.path), ["/w/p8", "/w/p7", "/w/p6", "/w/p5", "/w/p4", "/w/p3"])
        XCTAssertEqual(chips[6], TerminalLauncherLogic.FolderChip(path: "~", label: "~"))
        XCTAssertEqual(chips[0].label, "p8")
    }

    func testRecentFolderChipsDoesNotListHomeTwiceAndSkipsEmpty() {
        let chips = TerminalLauncherLogic.recentFolderChips([
            TerminalLauncherLogic.FolderUsage(path: "~", usedAtMs: 1),
            TerminalLauncherLogic.FolderUsage(path: "   ", usedAtMs: 5),
        ])
        XCTAssertEqual(chips.map(\.path), ["~"])
    }

    func testRecentFolderChipsKeepsMaxUsedAtOnTrailingSlashDuplicateAndHandlesWindowsPaths() {
        let chips = TerminalLauncherLogic.recentFolderChips([
            TerminalLauncherLogic.FolderUsage(path: "/srv/alpha", usedAtMs: 10),
            TerminalLauncherLogic.FolderUsage(path: "  /srv/alpha///  ", usedAtMs: 99),
            TerminalLauncherLogic.FolderUsage(path: "C:\\work\\repo\\", usedAtMs: 50),
        ])
        XCTAssertEqual(chips.map(\.path), ["/srv/alpha", "C:\\work\\repo", "~"])
        XCTAssertEqual(chips.map(\.label), ["alpha", "repo", "~"])
    }

    func testTrimTrailingSlashEdgeCases() {
        XCTAssertEqual(TerminalLauncherLogic.trimTrailingSlash("/"), "/")
        XCTAssertEqual(TerminalLauncherLogic.trimTrailingSlash("//"), "//")
        XCTAssertEqual(TerminalLauncherLogic.trimTrailingSlash("/a/b///"), "/a/b")
        XCTAssertEqual(TerminalLauncherLogic.trimTrailingSlash("C:\\work\\"), "C:\\work")
        XCTAssertEqual(TerminalLauncherLogic.trimTrailingSlash(""), "")
    }

    func testResolveTerminalSheetFolderAcceptsAbsoluteOrHomeRelativeAndRefusesOthers() {
        let trimmed = TerminalLauncherLogic.resolveTerminalSheetFolder("  /srv/app  ")
        XCTAssertEqual(trimmed, .ok("/srv/app"))
        XCTAssertEqual(trimmed.path, "/srv/app")
        XCTAssertTrue(trimmed.isOk)

        XCTAssertEqual(TerminalLauncherLogic.resolveTerminalSheetFolder("~/code"), .ok("~/code"))
        XCTAssertEqual(TerminalLauncherLogic.resolveTerminalSheetFolder("~"), .ok("~"))
        XCTAssertEqual(TerminalLauncherLogic.resolveTerminalSheetFolder("C:\\work"), .ok("C:\\work"))
        XCTAssertEqual(TerminalLauncherLogic.resolveTerminalSheetFolder("\\\\server\\share"), .ok("\\\\server\\share"))

        let relative = TerminalLauncherLogic.resolveTerminalSheetFolder("relative/path")
        XCTAssertEqual(relative, .notAbsolute)
        XCTAssertNil(relative.path)
        XCTAssertFalse(relative.isOk)

        let empty = TerminalLauncherLogic.resolveTerminalSheetFolder("   ")
        XCTAssertEqual(empty, .empty)
        XCTAssertNil(empty.path)
        XCTAssertFalse(empty.isOk)
    }

    func testHomeRelativeCdQuotesPathsAndRejectsTraversalAndControlCharacters() {
        XCTAssertEqual(TerminalLauncherLogic.homeRelativeCd("~"), "cd ~\r")
        XCTAssertEqual(TerminalLauncherLogic.homeRelativeCd("~/"), "cd ~\r")
        XCTAssertEqual(TerminalLauncherLogic.homeRelativeCd("~///"), "cd ~\r")
        XCTAssertEqual(TerminalLauncherLogic.homeRelativeCd("~/code/app"), "cd ~/'code/app'\r")
        XCTAssertEqual(TerminalLauncherLogic.homeRelativeCd("~/code/app/"), "cd ~/'code/app'\r")
        XCTAssertEqual(TerminalLauncherLogic.homeRelativeCd("~/my code"), "cd ~/'my code'\r")
        XCTAssertEqual(TerminalLauncherLogic.homeRelativeCd("~/a'b/$x/`cmd`"), "cd ~/'a'\\''b/$x/`cmd`'\r")

        for control in ["\r", "\n", "\0", "\u{01}", "\u{7F}"] {
            XCTAssertNil(TerminalLauncherLogic.homeRelativeCd("~/a\(control)b"))
        }
        XCTAssertNil(TerminalLauncherLogic.homeRelativeCd("~/../etc"))
        XCTAssertNil(TerminalLauncherLogic.homeRelativeCd("~/a/../b"))
        XCTAssertNil(TerminalLauncherLogic.homeRelativeCd("/srv"))

        XCTAssertTrue(TerminalLauncherLogic.isHomeRelative("~"))
        XCTAssertTrue(TerminalLauncherLogic.isHomeRelative("~/a"))
        XCTAssertFalse(TerminalLauncherLogic.isHomeRelative("/a"))
        XCTAssertFalse(TerminalLauncherLogic.isHomeRelative("~a"))

        XCTAssertTrue(TerminalLauncherLogic.isAbsoluteFolder("/srv/app"))
        XCTAssertTrue(TerminalLauncherLogic.isAbsoluteFolder("C:\\work"))
        XCTAssertTrue(TerminalLauncherLogic.isAbsoluteFolder("d:/work"))
        XCTAssertTrue(TerminalLauncherLogic.isAbsoluteFolder("\\\\server\\share"))
        XCTAssertFalse(TerminalLauncherLogic.isAbsoluteFolder("~"))
        XCTAssertFalse(TerminalLauncherLogic.isAbsoluteFolder("~/code"))
        XCTAssertFalse(TerminalLauncherLogic.isAbsoluteFolder("code/app"))
        XCTAssertFalse(TerminalLauncherLogic.isAbsoluteFolder("C:work"))
    }

    // MARK: - Launcher Machine List

    private func makeFleet() -> [TerminalLauncherLogic.LauncherMachineInput] {
        (0..<12).map { index in
            let padded = index < 10 ? "0\(index)" : "\(index)"
            return TerminalLauncherLogic.LauncherMachineInput(
                id: "m\(index)",
                label: "box-\(padded)",
                online: index % 3 != 0,
                lastUsedAtMs: 0
            )
        }
    }

    func testLauncherMachinesHidesSearchAndRecentForFewMachines() {
        let fleet = makeFleet()
        let list = TerminalLauncherLogic.terminalLauncherMachines(
            machines: Array(fleet.prefix(2)),
            lastPickedId: "m1",
            query: "zzz"
        )
        XCTAssertFalse(list.searchVisible)
        XCTAssertEqual(list.recent, [])
        XCTAssertEqual(list.others.map(\.id), ["m1", "m0"])
        XCTAssertTrue(list.others[1].disabled)
    }

    func testLauncherMachinesPinsLastPickedAndMostRecentAtMostThree() {
        let fleet = makeFleet()
        let machines = fleet.map { machine -> TerminalLauncherLogic.LauncherMachineInput in
            let usedAt: Int64 = switch machine.id {
            case "m4": 50
            case "m7": 90
            case "m2": 10
            case "m5": 5
            default: 0
            }
            return TerminalLauncherLogic.LauncherMachineInput(
                id: machine.id,
                label: machine.label,
                online: machine.online,
                lastUsedAtMs: usedAt
            )
        }

        let list = TerminalLauncherLogic.terminalLauncherMachines(machines: machines, lastPickedId: "m9", query: "")
        XCTAssertTrue(list.searchVisible)
        XCTAssertEqual(list.recent.map(\.id), ["m9", "m7", "m4"])
        XCTAssertEqual(list.recent.count, TerminalLauncherLogic.recentMachineLimit)
        XCTAssertTrue(list.recent[0].disabled)
        XCTAssertFalse(list.others.contains { row in list.recent.contains { $0.id == row.id } })
        XCTAssertEqual(list.others.count + list.recent.count, fleet.count)
        if let firstOffline = list.others.firstIndex(where: { !$0.online }) {
            XCTAssertTrue(list.others[firstOffline...].allSatisfy { !$0.online })
        } else {
            XCTFail("Expected offline machines in others")
        }
    }

    func testLauncherMachinesSearchFiltersCaseAndUnicodeInsensitivelyAndDropsRecent() {
        var machines = makeFleet()
        machines.append(TerminalLauncherLogic.LauncherMachineInput(
            id: "k",
            label: "Café 맥북",
            online: true,
            lastUsedAtMs: 99
        ))

        let boxQuery = TerminalLauncherLogic.terminalLauncherMachines(machines: machines, lastPickedId: nil, query: "BOX-1")
        XCTAssertEqual(boxQuery.others.map(\.id), ["m10", "m11"])

        let korean = TerminalLauncherLogic.terminalLauncherMachines(machines: machines, lastPickedId: nil, query: "cafe\u{0301} 맥")
        XCTAssertEqual(korean.recent, [])
        XCTAssertEqual(korean.others.map(\.id), ["k"])

        let empty = TerminalLauncherLogic.terminalLauncherMachines(machines: machines, lastPickedId: nil, query: "nothing")
        XCTAssertEqual(empty.others, [])
    }

    func testDefaultLauncherMachineIdPrefersPickedThenMostRecentOnline() {
        let fleet = makeFleet()
        let machines = fleet.map {
            TerminalLauncherLogic.LauncherMachineInput(
                id: $0.id,
                label: $0.label,
                online: $0.online,
                lastUsedAtMs: $0.id == "m5" ? 7 : 0
            )
        }
        XCTAssertEqual(TerminalLauncherLogic.defaultLauncherMachineId(machines: machines, lastPickedId: "m4"), "m4")
        XCTAssertEqual(TerminalLauncherLogic.defaultLauncherMachineId(machines: machines, lastPickedId: "m3"), "m5")
        XCTAssertEqual(TerminalLauncherLogic.defaultLauncherMachineId(machines: fleet, lastPickedId: nil), "m1")
        XCTAssertNil(TerminalLauncherLogic.defaultLauncherMachineId(machines: fleet.filter { !$0.online }, lastPickedId: nil))
    }

    // MARK: - Fleet Machine & Thread Keys

    func testRemoteMachineKeyRoundTripsAndMatchesEncodeURIComponent() {
        let key = TerminalLauncherLogic.remoteMachineKey(environmentId: "env:1/a b", nodeId: "node:2!~*'()_.맥")
        XCTAssertEqual(key, "goat2-fleet-remote:env%3A1%2Fa%20b:node%3A2!~*'()_.%EB%A7%A5")
        XCTAssertEqual(TerminalLauncherLogic.machineTransportId(key), "env:1/a b")

        let parsed = TerminalLauncherLogic.parseRemoteMachineKey(key)
        XCTAssertEqual(parsed?.environmentId, "env:1/a b")
        XCTAssertEqual(parsed?.nodeId, "node:2!~*'()_.맥")

        XCTAssertEqual(TerminalLauncherLogic.machineTransportId("direct-env"), "direct-env")
        XCTAssertNil(TerminalLauncherLogic.parseRemoteMachineKey("direct-env"))
        XCTAssertNil(TerminalLauncherLogic.parseRemoteMachineKey("goat2-fleet-remote:missing-colon"))
        XCTAssertNil(TerminalLauncherLogic.parseRemoteMachineKey("goat2-fleet-remote:%ZZ:node"))
        XCTAssertEqual(TerminalLauncherLogic.machineTransportId("goat2-fleet-remote:%ZZ:node"), "goat2-fleet-remote:%ZZ:node")
    }

    func testThreadMachineKeyResolvesExplicitNodeIdRegexFallbackAndMalformedIds() {
        XCTAssertEqual(
            TerminalLauncherLogic.threadMachineKey(environmentId: "mac", threadId: "thr_1", remoteMachineNodeId: "studio"),
            TerminalLauncherLogic.remoteMachineKey(environmentId: "mac", nodeId: "studio")
        )
        XCTAssertEqual(
            TerminalLauncherLogic.threadMachineKey(environmentId: "mac", threadId: "goat2-remote:studio%201:thr_1", remoteMachineNodeId: nil),
            TerminalLauncherLogic.remoteMachineKey(environmentId: "mac", nodeId: "studio 1")
        )
        XCTAssertEqual(
            TerminalLauncherLogic.threadMachineKey(environmentId: "mac", threadId: "goat2-remote:%ZZ:thr_1", remoteMachineNodeId: nil),
            "mac"
        )
        XCTAssertEqual(
            TerminalLauncherLogic.threadMachineKey(environmentId: "mac", threadId: "thr_1", remoteMachineNodeId: nil),
            "mac"
        )
    }

    // MARK: - Default Execution Machine Resolution

    func testParseAndNormalizeDefaultExecutionMachine() {
        XCTAssertEqual(TerminalLauncherLogic.parseDefaultExecutionMachine("last"), .last)
        XCTAssertEqual(TerminalLauncherLogic.parseDefaultExecutionMachine("hub"), .hub)
        XCTAssertEqual(TerminalLauncherLogic.parseDefaultExecutionMachine("mac-studio"), .machine(nodeId: "mac-studio"))
        XCTAssertTrue(TerminalLauncherLogic.isMachineNodeId(String(repeating: "a", count: 256)))

        let invalid: [String?] = [nil, "", "-x", "a b", String(repeating: "x", count: 257), "맥북"]
        for bad in invalid {
            XCTAssertNil(TerminalLauncherLogic.parseDefaultExecutionMachine(bad))
        }
        XCTAssertEqual(TerminalLauncherLogic.normalizeLastExecutionMachine("node_1.2-a"), "node_1.2-a")
        XCTAssertNil(TerminalLauncherLogic.normalizeLastExecutionMachine("bad id"))
        XCTAssertNil(TerminalLauncherLogic.normalizeLastExecutionMachine(""))
    }

    func testResolveDefaultExecutionMachineCoversLastHubPinnedAndMessages() {
        let machines = [
            TerminalLauncherLogic.ExecutionMachineCandidate(
                environmentId: "goat2-fleet-remote:win-pc:mac-studio",
                nodeId: "mac-studio",
                name: "Mac Studio",
                available: true
            ),
            TerminalLauncherLogic.ExecutionMachineCandidate(
                environmentId: "win-pc",
                nodeId: "win-pc",
                name: "Windows PC",
                available: true
            ),
            TerminalLauncherLogic.ExecutionMachineCandidate(
                environmentId: "goat2-fleet-remote:win-pc:mini",
                nodeId: "mini",
                name: "Mac mini",
                available: false
            ),
        ]

        func resolve(
            setting: String? = "last",
            settingsKnown: Bool = true,
            lastUsedNodeId: String? = nil,
            hubNodeId: String? = "mac-studio",
            fleetKnown: Bool = true
        ) -> TerminalLauncherLogic.ResolvedExecutionMachine {
            TerminalLauncherLogic.resolveDefaultExecutionMachine(
                setting: setting,
                settingsKnown: settingsKnown,
                lastUsedNodeId: lastUsedNodeId,
                localNodeId: "win-pc",
                hubNodeId: hubNodeId,
                fleetKnown: fleetKnown,
                machines: machines
            )
        }

        let pendingSettings = resolve(settingsKnown: false)
        XCTAssertEqual(pendingSettings, .pending(source: nil))
        XCTAssertEqual(TerminalLauncherLogic.machineBlockMessage(resolution: pendingSettings), "Finding your default machine…")
        XCTAssertNil(TerminalLauncherLogic.resolvedEnvironmentId(resolution: pendingSettings, primaryEnvironmentId: "win-pc", machines: machines))

        XCTAssertEqual(resolve(), .local(source: .last))
        XCTAssertEqual(resolve(lastUsedNodeId: "win-pc"), .local(source: .last))
        let remoteLast = resolve(lastUsedNodeId: "mac-studio")
        XCTAssertEqual(remoteLast, .remote(source: .last, nodeId: "mac-studio", name: "Mac Studio"))
        XCTAssertEqual(
            TerminalLauncherLogic.resolvedEnvironmentId(resolution: remoteLast, primaryEnvironmentId: "win-pc", machines: machines),
            "goat2-fleet-remote:win-pc:mac-studio"
        )
        XCTAssertNil(TerminalLauncherLogic.machineBlockMessage(resolution: remoteLast))
        XCTAssertEqual(resolve(lastUsedNodeId: "mini"), .local(source: .last))
        XCTAssertEqual(resolve(lastUsedNodeId: "gone"), .local(source: .last))
        XCTAssertEqual(resolve(lastUsedNodeId: "mac-studio", fleetKnown: false), .pending(source: .last))
        XCTAssertEqual(resolve(setting: nil, lastUsedNodeId: "mac-studio"), .remote(source: .last, nodeId: "mac-studio", name: "Mac Studio"))
        XCTAssertEqual(resolve(setting: "bad setting", lastUsedNodeId: "mac-studio"), .remote(source: .last, nodeId: "mac-studio", name: "Mac Studio"))

        XCTAssertEqual(resolve(setting: "hub"), .remote(source: .hub, nodeId: "mac-studio", name: "Mac Studio"))
        XCTAssertEqual(resolve(setting: "hub", hubNodeId: nil), .local(source: .hub))
        XCTAssertEqual(resolve(setting: "hub", hubNodeId: "win-pc"), .local(source: .hub))
        let hubOffline = resolve(setting: "hub", hubNodeId: "mini")
        XCTAssertEqual(hubOffline, .unavailable(source: .hub, nodeId: "mini", name: "Mac mini", reason: .offline))
        XCTAssertEqual(TerminalLauncherLogic.machineBlockMessage(resolution: hubOffline), "Mac mini is offline.")
        let hubRemoved = resolve(setting: "hub", hubNodeId: "gone")
        XCTAssertEqual(hubRemoved, .unavailable(source: .hub, nodeId: "gone", name: nil, reason: .removed))
        XCTAssertEqual(TerminalLauncherLogic.machineBlockMessage(resolution: hubRemoved), "gone is no longer in your fleet.")
        XCTAssertEqual(resolve(setting: "hub", fleetKnown: false), .pending(source: .hub))

        XCTAssertEqual(resolve(setting: "mac-studio"), .remote(source: .machine, nodeId: "mac-studio", name: "Mac Studio"))
        let localPinned = resolve(setting: "win-pc", fleetKnown: false)
        XCTAssertEqual(localPinned, .local(source: .machine))
        XCTAssertEqual(
            TerminalLauncherLogic.resolvedEnvironmentId(resolution: localPinned, primaryEnvironmentId: "win-pc", machines: machines),
            "win-pc"
        )
        XCTAssertNil(TerminalLauncherLogic.machineBlockMessage(resolution: localPinned))
        XCTAssertEqual(resolve(setting: "mini"), .unavailable(source: .machine, nodeId: "mini", name: "Mac mini", reason: .offline))
        XCTAssertEqual(resolve(setting: "gone"), .unavailable(source: .machine, nodeId: "gone", name: nil, reason: .removed))
        XCTAssertEqual(resolve(setting: "mac-studio", fleetKnown: false), .pending(source: .machine))
    }

    // MARK: - Model Selection & Terminal IDs

    func testResolveNewTaskModelSelectionPrefersAvailableDefaultThenFirstAvailable() {
        let m1 = TerminalLauncherModelSelection(instanceId: "codex", model: "m1")
        let m2 = TerminalLauncherModelSelection(instanceId: "codex", model: "m2")
        let m3 = TerminalLauncherModelSelection(instanceId: "claude", model: "m3")

        XCTAssertEqual(
            TerminalLauncherLogic.resolveNewTaskModelSelection(modelOptions: [
                TerminalLauncherModelOption(selection: m1, isDefault: false, isUnavailable: false),
                TerminalLauncherModelOption(selection: m2, isDefault: true, isUnavailable: true),
                TerminalLauncherModelOption(selection: m3, isDefault: true, isUnavailable: false),
            ]),
            m3
        )
        XCTAssertEqual(
            TerminalLauncherLogic.resolveNewTaskModelSelection(modelOptions: [
                TerminalLauncherModelOption(selection: m2, isDefault: true, isUnavailable: true),
                TerminalLauncherModelOption(selection: m1, isDefault: false, isUnavailable: false),
            ]),
            m1
        )
        XCTAssertNil(TerminalLauncherLogic.resolveNewTaskModelSelection(modelOptions: [
            TerminalLauncherModelOption(selection: m1, isDefault: true, isUnavailable: true),
        ]))
        XCTAssertNil(TerminalLauncherLogic.resolveNewTaskModelSelection(modelOptions: []))
    }

    func testNextOpenTerminalIdPicksSmallestUnusedPositiveIndex() {
        let suffix = "11111111-2222-3333-4444-555555555555"
        XCTAssertEqual(TerminalLauncherLogic.nextOpenTerminalId(listedTerminalIds: [], uniqueSuffix: suffix), "term-1-\(suffix)")
        XCTAssertEqual(
            TerminalLauncherLogic.nextOpenTerminalId(
                listedTerminalIds: ["term-1", "terminal-2", "TERM-3-01234567-89ab-CDEF-0123-456789abcdef"],
                uniqueSuffix: suffix
            ),
            "term-4-\(suffix)"
        )
        XCTAssertEqual(
            TerminalLauncherLogic.nextOpenTerminalId(listedTerminalIds: ["term-1", "term-3"], uniqueSuffix: suffix),
            "term-2-\(suffix)"
        )
        XCTAssertEqual(
            TerminalLauncherLogic.nextOpenTerminalId(listedTerminalIds: ["term-1-not-a-uuid", "custom-1", "term-01"], uniqueSuffix: suffix),
            "term-1-\(suffix)"
        )
    }

    // MARK: - Memory & Stores

    func testTerminalLauncherFolderMemoryStoresAndResetsPerMachine() {
        let memory = TerminalLauncherFolderMemory()
        XCTAssertNil(memory.lastFolder(for: "mac"))

        memory.remember(machineId: "mac", folder: "/srv/app")
        memory.remember(machineId: "studio", folder: "~/code")
        XCTAssertEqual(memory.lastFolder(for: "mac"), "/srv/app")
        XCTAssertEqual(memory.lastFolder(for: "studio"), "~/code")

        memory.remember(machineId: "mac", folder: "~")
        XCTAssertEqual(memory.lastFolder(for: "mac"), "~")

        memory.reset()
        XCTAssertNil(memory.lastFolder(for: "mac"))
        XCTAssertNil(memory.lastFolder(for: "studio"))
    }

    func testLastExecutionMachineStorePersistsNormalizedNodeIdInIsolatedDefaults() {
        let suiteName = "goat.tests.lastExecutionMachine.\(UUID().uuidString)"
        guard let defaults = UserDefaults(suiteName: suiteName) else {
            return XCTFail("Failed to create isolated UserDefaults suite")
        }
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let store = LastExecutionMachineStore(defaults: defaults)
        XCTAssertNil(store.lastMachine(primary: nil))
        XCTAssertNil(store.lastMachine(primary: "mac"))

        store.remember(primary: nil, environmentId: "studio")
        XCTAssertNil(store.lastMachine(primary: "mac"))

        store.remember(primary: "mac", environmentId: "studio")
        XCTAssertEqual(store.lastMachine(primary: "mac"), "studio")
        XCTAssertEqual(defaults.string(forKey: "goat.lastExecutionMachine.v1.mac"), "studio")

        let remoteKey = TerminalLauncherLogic.remoteMachineKey(environmentId: "mac", nodeId: "linux-1")
        store.remember(primary: "mac", environmentId: remoteKey)
        XCTAssertEqual(store.lastMachine(primary: "mac"), "linux-1")
        XCTAssertEqual(defaults.string(forKey: "goat.lastExecutionMachine.v1.mac"), "linux-1")

        store.remember(primary: "mac", environmentId: "mac")
        XCTAssertEqual(defaults.string(forKey: "goat.lastExecutionMachine.v1.mac"), "")
        XCTAssertNil(store.lastMachine(primary: "mac"))

        defaults.set("bad id", forKey: "goat.lastExecutionMachine.v1.mac")
        XCTAssertNil(store.lastMachine(primary: "mac"))

        store.reset(primary: "mac")
        XCTAssertNil(defaults.object(forKey: "goat.lastExecutionMachine.v1.mac"))
    }

    func testPendingTerminalLaunchStoreStagesTakesOnceAndResets() {
        let store = PendingTerminalLaunchStore()
        var openedCount = 0
        let launch = PendingTerminalLaunch(
            cwd: "/srv/app",
            worktreePath: "/srv/app-wt",
            initialInput: "cd ~\r",
            onOpened: { openedCount += 1 }
        )

        store.stage(environmentId: "mac", threadId: "thr_1", terminalId: "term-1", launch: launch)
        XCTAssertNil(store.take(environmentId: "mac", threadId: "thr_1", terminalId: "term-2"))

        guard let taken = store.take(environmentId: "mac", threadId: "thr_1", terminalId: "term-1") else {
            return XCTFail("Expected staged terminal launch")
        }
        XCTAssertEqual(taken.cwd, "/srv/app")
        XCTAssertEqual(taken.worktreePath, "/srv/app-wt")
        XCTAssertEqual(taken.initialInput, "cd ~\r")
        taken.onOpened?()
        XCTAssertEqual(openedCount, 1)
        XCTAssertNil(store.take(environmentId: "mac", threadId: "thr_1", terminalId: "term-1"))

        store.stage(environmentId: "mac", threadId: "thr_2", terminalId: "term-1", launch: launch)
        store.reset()
        XCTAssertNil(store.take(environmentId: "mac", threadId: "thr_2", terminalId: "term-1"))
    }

    func testNewTerminalSheetPresentationMatchesRNFormSheetContract() {
        XCTAssertFalse(NewTerminalSheetPresentation.showsDragIndicator)
        XCTAssertEqual(NewTerminalSheetPresentation.formColumnMaxWidth, 560)
        XCTAssertEqual(NewTerminalSheetPresentation.widePaneMinWidth, 600)

        // RN ModalSheet.tsx:29 allows swipe dismissal even while threadEnvironment.create is in flight.
        XCTAssertTrue(NewTerminalSheetPresentation.allowsInteractiveDismiss(isCreating: false))
        XCTAssertTrue(NewTerminalSheetPresentation.allowsInteractiveDismiss(isCreating: true))

        // RN adaptive-viewport.ts:365-377: full width below 600pt, centered min(560, pane - 32) at >= 600pt.
        XCTAssertNil(NewTerminalSheetPresentation.contentColumnMaxWidth(forPaneWidth: 393))
        XCTAssertNil(NewTerminalSheetPresentation.contentColumnMaxWidth(forPaneWidth: 540))
        XCTAssertNil(NewTerminalSheetPresentation.contentColumnMaxWidth(forPaneWidth: 599))
        XCTAssertNil(NewTerminalSheetPresentation.contentColumnMaxWidth(forPaneWidth: .infinity))
        XCTAssertNil(NewTerminalSheetPresentation.contentColumnMaxWidth(forPaneWidth: .nan))
        XCTAssertEqual(NewTerminalSheetPresentation.contentColumnMaxWidth(forPaneWidth: 600), 560)
        XCTAssertEqual(NewTerminalSheetPresentation.contentColumnMaxWidth(forPaneWidth: 820), 560)
        XCTAssertEqual(NewTerminalSheetPresentation.contentColumnMaxWidth(forPaneWidth: 1024), 560)
    }
}
