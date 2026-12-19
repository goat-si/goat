import XCTest
@testable import GoatMobileiOSCore

/// Where the pairing flow ends (live run #6568 round 4). RN's Done and the hub finish call `handlePenDone`
/// (`ConnectionsNewRouteScreen.tsx:535-541`, `:750-756`): `leaveSettingsPage` from whichever route drew the form
/// (`settings-navigation.ts:125-136`). From a tab, Add Environment opens under Settings (`openSettings`,
/// `settings-navigation.ts:113-117`), so Done goes back to the Settings list. A `pair` or `connections/new` link
/// opens the form as a sheet over the current screen (`Stack.tsx:1084-1107`), so Done closes it and the tab
/// stays. Links never carry a pairing target (`withoutPairingTarget`, `appLinking.ts:145-165`), and a link that
/// arrives while a pairing form is open replaces that form's params (`pairingFormLinkAction`, `appLinking.ts:185-205`).
@MainActor
final class PairingExitNavigationTests: XCTestCase {
    private func appWorkspace() -> WorkspaceViewModel {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { route in
            XCTFail("Unregistered route \(route.name.rawValue)")
        })
        // The test host registers no URL schemes; these links use the production cutover's.
        navigator.linkSchemes = ["goat2"]
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        return workspace
    }

    private func open(_ link: String, in navigator: GoatNavigator) -> Bool {
        navigator.open(url: URL(string: link)!)
    }

    private func pairingParams(_ route: GoatRoute?) -> [String: String]? {
        switch route {
        case .pair(let params)?, .connectionsNew(let params)?: params.values
        case .settingsPage(.settingsEnvironmentNew, let params)?: params.values
        default: nil
        }
    }

    func testPairLinkOpensTheSheetOverBotsAndDoneReturnsToBots() {
        let navigator = appWorkspace().navigator
        XCTAssertEqual(navigator.selectedTab, .bots)
        XCTAssertTrue(open("goat2://pair?pen=invite-1", in: navigator))
        XCTAssertEqual(navigator.presentations.map(\.root.name), [.pair])
        XCTAssertEqual(navigator.presentations.first?.root.presentation, GoatRouteName.pair.presentation)
        XCTAssertNotEqual(GoatRouteName.pair.presentation, .card, "RN Pair is a form sheet")
        XCTAssertEqual(pairingParams(navigator.presentations.first?.root), ["pen": "invite-1", "intent": "add-server"])
        XCTAssertEqual(navigator.path, [])

        navigator.leavePairing()
        XCTAssertTrue(navigator.presentations.isEmpty, "Done closes the sheet")
        XCTAssertEqual(navigator.path, [])
        XCTAssertFalse(navigator.isSettingsOpen)
        XCTAssertEqual(navigator.selectedTab, .bots, "RN: back on the Bots tab")
    }

    func testConnectionsNewLinkIsTheSameSheet() {
        let navigator = appWorkspace().navigator
        XCTAssertTrue(open("goat2://connections/new", in: navigator))
        XCTAssertEqual(navigator.presentations.map(\.root.name), [.connectionsNew])
        navigator.leavePairing()
        XCTAssertTrue(navigator.presentations.isEmpty)
    }

    func testAddEnvironmentOpenedFromATabEndsOnTheSettingsList() {
        let workspace = appWorkspace()
        let navigator = workspace.navigator
        workspace.presentPairing()
        XCTAssertTrue(navigator.isSettingsOpen)
        XCTAssertEqual(navigator.path.map(\.name), [.settingsEnvironmentNew])

        navigator.leavePairing()
        XCTAssertEqual(navigator.path, [], "RN goBack from [Home, Settings, SettingsEnvironmentNew]")
        XCTAssertTrue(navigator.isSettingsOpen, "the Settings list, as RN")
    }

    func testSheetOverTheSettingsListWithColumnsEndsOnEnvironments() throws {
        let navigator = appWorkspace().navigator
        navigator.usesColumns = true
        XCTAssertTrue(navigator.selectSettingsTab())
        XCTAssertTrue(open("goat2://pair", in: navigator))
        navigator.leavePairing()
        XCTAssertTrue(navigator.presentations.isEmpty)
        XCTAssertTrue(navigator.isSettingsOpen)
        XCTAssertEqual(navigator.path.map(\.name), [.settingsEnvironments], "leaveSettingsPage: the list is right below")
    }

    func testPairingLinksNeverCarryATarget() {
        let query = "?routeFor=env-1&preferRoute=lan&intent=change-hub&replaceEnvironmentId=env-2&pen=p1"
        for (link, name) in [("goat2://pair", GoatRouteName.pair), ("goat2://connections/new", .connectionsNew),
                             ("goat2://settings/environment-new", .settingsEnvironmentNew)] {
            let parsed = GoatDeepLink.parse(URL(string: link + query)!)
            let route: GoatRoute? = switch parsed {
            case .route(let route)?, .settingsPage(let route)?: route
            default: nil
            }
            XCTAssertEqual(route?.name, name, link)
            XCTAssertEqual(pairingParams(route), ["pen": "p1", "intent": "add-server"], link)
        }
    }

    func testALinkWhileAFormIsOpenReplacesItsParams() {
        let workspace = appWorkspace()
        let navigator = workspace.navigator
        XCTAssertTrue(open("goat2://pair?pen=a", in: navigator))
        XCTAssertTrue(open("goat2://pair?pen=b", in: navigator))
        XCTAssertEqual(navigator.presentations.count, 1, "no second sheet")
        XCTAssertEqual(pairingParams(navigator.presentations.last?.root)?["pen"], "b")
        navigator.leavePairing()

        workspace.presentPairing()
        XCTAssertTrue(open("goat2://pair?pen=c", in: navigator))
        XCTAssertTrue(navigator.presentations.isEmpty, "the open card takes the link")
        XCTAssertEqual(navigator.path.map(\.name), [.settingsEnvironmentNew])
        XCTAssertEqual(pairingParams(navigator.path.last)?["pen"], "c")
    }
    func testACardKeepsItsModelOnlyForTheSameRoute() throws {
        let workspace = appWorkspace()
        let opened = AddEnvironmentRoute(intent: .changeHub, routeFor: "env-1")
        workspace.presentPairing(route: opened)
        let active = try XCTUnwrap(workspace.activePairingViewModel)
        let card = try XCTUnwrap(pairingParams(workspace.navigator.path.last))
        XCTAssertTrue(GoatAppDestinations.pairingModel(for: AddEnvironmentRoute(settingsParams: card), presentation: .card, workspace: workspace) === active)

        XCTAssertTrue(open("goat2://pair", in: workspace.navigator), "the open card takes the link")
        let linked = try XCTUnwrap(pairingParams(workspace.navigator.path.last))
        let model = GoatAppDestinations.pairingModel(for: AddEnvironmentRoute(settingsParams: linked), presentation: .card, workspace: workspace)
        XCTAssertFalse(model === active, "a link never runs what the card was opened for")
        XCTAssertEqual(model.route.intent, .addServer)
        XCTAssertNil(model.route.routeFor)
    }

    func testTheSameInviteDeliveredAgainRefillsTheForm() throws {
        let navigator = appWorkspace().navigator
        XCTAssertTrue(open("goat2://settings/environment-new", in: navigator))
        XCTAssertTrue(open("goat2://pair?pen=a", in: navigator))
        let first = navigator.path.last
        XCTAssertTrue(open("goat2://pair?pen=a", in: navigator))
        XCTAssertNotEqual(navigator.path.last, first, "RN linkDelivery: the form shows the invite again")
        XCTAssertEqual(pairingParams(navigator.path.last)?["pen"], "a")
    }

    func testACardPushedInsideASheetGoesBackOnDone() throws {
        let navigator = appWorkspace().navigator
        XCTAssertTrue(open("goat2://pair", in: navigator))
        XCTAssertTrue(navigator.navigate(try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsEnvironmentNew))))
        XCTAssertEqual(navigator.presentations.last?.path.map(\.name), [.settingsEnvironmentNew])
        navigator.leavePairing()
        XCTAssertEqual(navigator.presentations.count, 1)
        XCTAssertEqual(navigator.presentations.last?.path, [], "RN leaveSettingsPage: back")
    }
}

