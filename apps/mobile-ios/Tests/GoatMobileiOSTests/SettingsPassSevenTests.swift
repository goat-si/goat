import Foundation
import SwiftUI
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class PassSevenMachines: SettingsMachinesClienting {
    let records: [SettingsMachineRecord]
    init(_ records: [SettingsMachineRecord]) { self.records = records }
    func loadMachines() async throws -> [SettingsMachineRecord] { records }
    func removeMachine(id: String) async throws {}
    func reconnectMachine(id: String) async throws -> SettingsMachineRecord { records[0] }
}

@MainActor
private final class PassSevenOpened {
    var requests: [SettingsRouteRequest] = []
}

/// Parity pass 7 rows for Settings: P7T2b-06 (Legal), P7T1a-07 (Paired hosts fleet sheet), P7T1a-11 (Add route).
@MainActor
@Suite("Settings pass 7")
struct SettingsPassSevenTests {
    // P7T2b-06: react-native-webview reports onHttpError for the main frame only and ignores a cancelled load
    // (NSURLErrorCancelled, WebKit 102 "frame load interrupted"), so cancelling a 404 keeps its message
    // (SettingsLegalDocumentRouteScreen.tsx:157-165).
    @Test func aSubframeErrorIsNotTheLegalPagesError() {
        let model = SettingsLegalViewModel(onClose: {}, onOpenURL: { _ in })
        model.loadStarted()
        #expect(model.allowsResponse(status: 404, url: LegalDocumentURL.legal, isMainFrame: false))
        #expect(model.errorDetail == nil)
    }

    @Test func cancellingA404KeepsItsMessage() {
        let model = SettingsLegalViewModel(onClose: {}, onOpenURL: { _ in })
        model.loadStarted()
        #expect(!model.allowsResponse(status: 404, url: LegalDocumentURL.legal, isMainFrame: true))
        model.loadFailed(description: "Frame load interrupted", domain: "WebKitErrorDomain", code: 102)
        model.loadFailed(description: "cancelled", domain: NSURLErrorDomain, code: NSURLErrorCancelled)
        #expect(model.errorDetail == "The server returned status 404.")
        model.loadFailed(description: "The Internet connection appears to be offline.", domain: NSURLErrorDomain, code: NSURLErrorNotConnectedToInternet)
        #expect(model.errorDetail == "The Internet connection appears to be offline.")
    }

    // P7T1a-07: the pill opens RN's FleetSwitcherSheet; a pick opens the machine's detail and Pair opens Add
    // Environment, each once the sheet is gone (SettingsEnvironmentsRouteScreen.tsx:392-406, FleetSwitcherSheet.tsx:135-138).
    @Test func theFleetSheetRunsItsActionAfterItCloses() {
        let presenter = SettingsFleetSheetPresenter()
        var ran = 0
        presenter.open()
        #expect(presenter.isPresented)
        presenter.runAfterDismiss { ran += 1 }
        #expect(ran == 0)
        presenter.isPresented = false
        presenter.didDismiss()
        presenter.didDismiss()
        #expect(ran == 1)
    }

    @Test func fleetPicksOpenTheMachineDetailAndPairOpensAddEnvironment() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        let navigator = workspace.navigator
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        navigator.selectSettingsTab()
        GoatAppDestinations.openFleetPick("mac-studio", in: navigator)
        #expect(navigator.path.last == .settingsEnvironmentDetail(environmentId: "mac-studio"))
        GoatAppDestinations.openFleetPair(in: navigator)
        #expect(navigator.path.last?.name == .settingsEnvironmentNew)
    }

    // P7T1a-11: Routes lists the saved route and "Add route" opens Add Environment with routeFor
    // (SettingsEnvironmentDetailRouteScreen.tsx:364-369, EnvironmentRoutesSection.tsx:239).
    @Test func routesListTheSavedRouteAndAddRouteCarriesRouteFor() async {
        let opened = PassSevenOpened()
        let client = PassSevenMachines([
            SettingsMachineRecord(id: "studio", label: "Mac Studio", hostAddress: "192.168.1.42:47021", status: .online, routeKind: .directLAN),
        ])
        let model = SettingsMachineDetailViewModel(environmentID: "studio", client: client, canOpen: { _ in true }, onOpen: { opened.requests.append($0) })
        await model.load()
        #expect(model.routes.map(\.label) == ["LAN"])
        #expect(model.routes.first?.address == "192.168.1.42:47021")
        #expect(model.routes.first?.inUse == true)
        #expect(model.showsAddRoute)
        model.addRoute()
        #expect(opened.requests == [SettingsRouteRequest(.settingsEnvironmentNew, params: ["routeFor": "studio"])])
    }

    @Test func addRouteHidesWhileAddEnvironmentIsUnregistered() async {
        let client = PassSevenMachines([
            SettingsMachineRecord(id: "relay", label: "cc-linux", hostAddress: "relay.pen.goat.si", status: .offline, routeKind: .penRelay),
        ])
        let model = SettingsMachineDetailViewModel(environmentID: "relay", client: client, canOpen: { $0 != .settingsEnvironmentNew }, onOpen: { _ in })
        await model.load()
        #expect(model.routes.map(\.label) == ["Pen"])
        #expect(model.routes.first?.address == nil)
        #expect(model.routes.first?.inUse == false)
        #expect(!model.showsAddRoute)
    }
}
