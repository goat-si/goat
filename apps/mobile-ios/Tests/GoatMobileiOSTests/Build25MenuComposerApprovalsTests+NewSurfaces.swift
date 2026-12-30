import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 25 lane I4: the history reader, the emergency stop, the status sheet's context row and the picker's stars.
@MainActor
final class Build25MenuComposerApprovalsSurfaceTests: XCTestCase {
    private typealias Base = Build25MenuComposerApprovalsTests

    // MARK: - BT-09 Emergency stop

    func testTheStopReachesTheThreadsComputer() async throws {
        let live = try await Base.connected()
        XCTAssertEqual(live.client.computerUseStopState(threadID: Base.threadID, machineID: Base.env), .init(canStop: true, hostStopped: false))
        let far = "\(Base.env)::goat2-remote:\(Base.peer):thr-far"
        XCTAssertEqual(live.client.computerUseStopState(threadID: far, machineID: Base.env), .init(canStop: true, hostStopped: nil))
        try await live.client.liveViewStopComputerUse(environmentID: Base.env, surface: .desktop, threadID: far, reason: "stop")
        XCTAssertEqual((live.host.calls("stop_computer_use").last?["machine"] as? [String: Any])?["nodeId"] as? String, Base.peer)

        await live.emit(["type": "computer_use_state", "emergencyStopped": true])
        XCTAssertEqual(live.client.computerUseStopState(threadID: Base.threadID, machineID: Base.env).hostStopped, true)
    }

    // MARK: - ST-05 Stars

    /// A computer that keeps stars, as `update_settings.setModelFavorites` does, saving them where the live client does.
    private final class StarHost: @unchecked Sendable {
        private let lock = NSLock()
        private var stars: [HostModelFavorite]
        private var refusal: String?
        private var isOffline = false
        private var recorded: [HostModelFavoriteChange] = []
        /// Runs after the computer read its stars, before the answer arrives.
        var duringLoad: (@Sendable () async -> Void)?
        /// Runs before the computer saves these changes.
        var duringUpdate: (@Sendable (String) async -> Void)?
        let suite = "b25-stars-\(UUID().uuidString)"
        let canWrite: Bool

        init(_ stars: [HostModelFavorite], canWrite: Bool = true) {
            self.stars = stars
            self.canWrite = canWrite
        }
        var changes: [HostModelFavoriteChange] { lock.withLock { recorded } }
        func refuse(_ message: String) { lock.withLock { refusal = message } }
        func setOffline(_ offline: Bool) { lock.withLock { isOffline = offline } }
        func defaults() -> UserDefaults { UserDefaults(suiteName: suite) ?? .standard }
        func stored() -> Set<String> {
            Set((defaults().string(forKey: HostModelFavoritesStore.composerFavoriteModelIDsKey) ?? "").split(separator: "\n").map(String.init))
        }

        func source() -> ComposerFavoritesSource {
            ComposerFavoritesSource(
                load: { [self] in
                    let now = try lock.withLock {
                        if isOffline { throw GoatCoreError.environmentOffline(environmentID: "env") }
                        return stars
                    }
                    HostModelFavoritesStore(userDefaults: defaults()).save(now, for: "env")
                    await duringLoad?()
                    return (now, canWrite)
                },
                update: { [self] changes in
                    lock.withLock { recorded += changes }
                    await duringUpdate?(changes.first?.model ?? "")
                    let now = try lock.withLock {
                        if let refusal { throw GoatCoreError.rpcFailure(message: refusal) }
                        stars = try HostModelFavorite.applyChanges(changes, to: stars)
                        return stars
                    }
                    HostModelFavoritesStore(userDefaults: defaults()).save(now, for: "env")
                    return now
                },
                defaults: { [self] in defaults() }
            )
        }
    }

    private func model(_ id: String, _ provider: String) -> ComposerModelOption {
        ComposerModelOption(id: id, displayName: id, providerLabel: provider, providerInstanceID: provider)
    }

    func testStarsKeptOnThePhoneMoveToTheComputerAndNoneIsLost() async {
        for canWrite in [true, false] {
            let host = StarHost([HostModelFavorite(provider: "codex", model: "luna")], canWrite: canWrite)
            defer { host.defaults().removePersistentDomain(forName: host.suite) }
            host.defaults().set("sol\nnot-here", forKey: HostModelFavoritesStore.composerFavoriteModelIDsKey)
            let sync = ComposerFavoritesSync(source: host.source())
            await sync.load(models: [model("luna", "codex"), model("sol", "codex")])
            XCTAssertEqual(host.changes.map(\.model), canWrite ? ["sol"] : [])
            XCTAssertEqual(sync.modelIDs, ["luna", "sol", "not-here"])
            XCTAssertEqual(host.stored(), ["luna", "sol", "not-here"], "a model this computer lacks keeps its star here")
        }
    }

    /// The picker opened while the computer was reconnecting, and a star was tapped after it came back.
    func testAStarTappedAfterAFailedLoadLosesNoPhoneStar() async {
        let host = StarHost([])
        defer { host.defaults().removePersistentDomain(forName: host.suite) }
        host.defaults().set("not-here", forKey: HostModelFavoritesStore.composerFavoriteModelIDsKey)
        let sync = ComposerFavoritesSync(source: host.source())
        host.setOffline(true)
        await sync.load(models: [])
        XCTAssertNil(sync.modelIDs)
        host.setOffline(false)
        await sync.toggle(model("sol", "codex"), isStarred: false)?.value
        XCTAssertEqual(sync.modelIDs, ["sol", "not-here"])
        XCTAssertEqual(host.stored(), ["sol", "not-here"])
    }

    func testAStarRemovedOnTheComputerIsNotBroughtBack() async {
        let host = StarHost([HostModelFavorite(provider: "codex", model: "luna")])
        defer { host.defaults().removePersistentDomain(forName: host.suite) }
        let models = [model("luna", "codex")]
        await ComposerFavoritesSync(source: host.source()).load(models: models)
        _ = try? await host.source().update([HostModelFavoriteChange(provider: "codex", model: "luna", favorite: false)])
        let sync = ComposerFavoritesSync(source: host.source())
        await sync.load(models: models)
        XCTAssertEqual(sync.modelIDs, [])
        XCTAssertEqual(host.changes.count, 1)
    }
}
