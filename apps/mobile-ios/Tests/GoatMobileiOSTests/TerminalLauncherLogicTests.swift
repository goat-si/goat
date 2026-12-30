import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class TerminalLauncherLogicTests: XCTestCase {

    // MARK: - Recent Folder Chips & Path Helpers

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

    // MARK: - Memory & Stores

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
}
