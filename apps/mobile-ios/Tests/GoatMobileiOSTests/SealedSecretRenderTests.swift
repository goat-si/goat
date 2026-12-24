import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Headless pictures of the card, the check with six digits, the setup step and the 1Password page, in Light, Dark and large
/// text. SEALED_EVIDENCE_DIR writes PNGs. No picture holds a value.
@MainActor
final class SealedSecretRenderTests: XCTestCase {
    private struct Look { let name: String, palette: GoatColorPalette, scheme: ColorScheme, size: DynamicTypeSize }
    private let looks = [
        Look(name: "light", palette: .light, scheme: .light, size: .large), Look(name: "dark", palette: .dark, scheme: .dark, size: .large),
        Look(name: "light-large-text", palette: .light, scheme: .light, size: .accessibility2),
    ]

    private func render(_ name: String, @ViewBuilder _ content: () -> some View) throws {
        let saved = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(saved) }
        for language in ["ko", "en"] {
            GoatL10n.setActiveLocale(Locale(identifier: language))
            for look in looks where language == "ko" || look.name != "light-large-text" {
                let view = content()
                    .frame(width: 393)
                    .fixedSize(horizontal: false, vertical: true)
                    .background(look.palette.sheet.color)
                    .environment(\.goatPalette, look.palette)
                    .environment(\.colorScheme, look.scheme)
                    .environment(\.dynamicTypeSize, look.size)
                let renderer = ImageRenderer(content: view)
                renderer.scale = 2
                let image = try XCTUnwrap(renderer.cgImage, name)
                XCTAssertGreaterThan(image.height, 120, name)
                guard let dir = ProcessInfo.processInfo.environment["SEALED_EVIDENCE_DIR"] else { continue }
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-\(name)-\(language)-\(look.name).png")
                let file = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(file, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(file))
            }
        }
    }

    private let sealed = SecretRouteState.sealed(SealedMachine(name: "Mac Studio", nodeID: "n", hubID: "h", hub: "MacBook Pro"))
    private let locked = SecretRouteState.hubUnconfirmed(hub: "MacBook Pro", id: "h", trusted: false)

    func testTheCardAndItsConnectionRow() throws {
        let card = ThreadSecretRequestCard(
            decisionID: "r", label: "npm sign-in", requestKind: .login, siteOrigin: "https://www.npmjs.com",
            vault: SecretVaultDetails(fieldKind: .login, choices: [VaultChoiceItem(id: "s", name: "npm", username: "release-bot")])
        )
        for (name, state) in [("card-sealed", sealed), ("card-locked", locked)] {
            try render(name) {
                SecretRequestDockCard(card: card, route: state, machine: "Mac Studio", isBusy: false, onChoice: { _ in }, onReview: {}, onDecline: {}, onTakeOver: nil).padding(16)
            }
        }
        let rows: [(String, SecretRouteState, SecretPrivateWay?)] = [
            ("route-sealed", sealed, nil), ("route-check-code", locked, .checkCode(environmentID: "m")), ("route-set-up", locked, .setUp(hubID: "h")),
            ("route-offer-refused", .offerRefused, .scan(environmentID: "m")),
        ]
        for (name, state, way) in rows {
            try render(name) { SecretRouteRow(state: state, machine: "Mac Studio", way: way, onRetry: {}, onTrustHub: {}).padding(20) }
        }
    }

    func testTheSixDigits() async throws {
        let session = MachineCheckSession(machine: "Mac Studio", code: "481516", expiresAtMs: 120_000, confirm: {}, end: {})
        let model = MachineCheckModel(machine: "Mac Studio", start: { session }, nowMs: { 18_000 })
        await model.begin()
        try render("digits-compare") { MachineCheckContent(model: model, onScan: {}, onClose: {}) }
        await model.matches()
        XCTAssertEqual(model.phase, .checked)
        try render("digits-checked") { MachineCheckContent(model: model, onScan: {}, onClose: {}) }
        for (name, problem) in [("digits-window-closed", MachineCheckProblem.windowNotOpen), ("digits-busy", .busy), ("digits-expired", .expired), ("digits-other-machine", .otherMachine)] {
            let failed = MachineCheckModel(machine: "Mac Studio", start: { throw problem })
            await failed.begin()
            try render(name) { MachineCheckContent(model: failed, onScan: {}, onClose: {}) }
        }
        let different = MachineCheckModel(machine: "Mac Studio", start: { session }, nowMs: { 18_000 })
        await different.begin()
        await different.differs()
        try render("digits-different") { MachineCheckContent(model: different, onScan: {}, onClose: {}) }
    }

    func testTheSetupStep() async throws {
        struct Owner: BiometricApprovalAuthorizer { func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome { .authorized } }
        for (name, answer) in [("setup-ready", nil), ("setup-approve", QrApprovalKeyBindingResult.pendingOwnerConfirmation), ("setup-older", .alreadyBoundSameKey)] {
            let model = SealingSetupModel(hub: "MacBook Pro", hubID: "h", owner: Owner()) { _ in answer ?? .pendingOwnerConfirmation }
            if answer != nil { await model.register() }
            try render(name) { SealingSetupContent(model: model, onRecheck: {}, onPairAgain: {}, onClose: {}) }
        }
        let again = SealingSetupModel(hub: "MacBook Pro", hubID: "h", owner: Owner()) { _ in throw QrApprovalServerError(status: 400, code: "missing_mesh_id", message: "") }
        await again.register()
        try render("setup-pair-again") { SealingSetupContent(model: again, onRecheck: {}, onPairAgain: {}, onClose: {}) }
    }

    func testTheOnePasswordPage() async throws {
        let work = OnePasswordAccount(id: "work", label: "Work", account: "team.1password.com", vault: "Dev"), home = OnePasswordAccount(id: "home", account: "my.1password.com")
        let model = SecretProvidersViewModel(machine: "Mac Studio") { call in
            var reply = SecretProvidersReply(revision: "1", accounts: [work, home])
            if case .test = call { reply.test = .signedOut }
            if case .whereUsed = call { reply.uses = [OnePasswordUse(kind: .project, name: "Shop"), OnePasswordUse(kind: .mcpServer, name: "github")] }
            return reply
        }
        await model.load()
        // A List draws nothing in an image, so its sections stand in a column here.
        try render("onepassword-list") { VStack(alignment: .leading, spacing: 18) { SecretProvidersList(model: model, onAdd: {}, onEdit: { _ in }) }.buttonStyle(.plain).padding(20) }
        await model.test(work)
        await model.loadUses(of: work)
        try render("onepassword-edit") {
            VStack(alignment: .leading, spacing: 18) { SecretProviderEditorFields(model: model, account: work, draft: .constant(work), onRemove: {}) }.buttonStyle(.plain).padding(20)
        }
        let empty = SecretProvidersViewModel(machine: "Mac Studio") { _ in SecretProvidersReply(revision: "1", accounts: []) }
        await empty.load()
        try render("onepassword-empty") { VStack(alignment: .leading, spacing: 18) { SecretProvidersList(model: empty, onAdd: {}, onEdit: { _ in }) }.buttonStyle(.plain).padding(20) }
        try render("onepassword-reference") {
            SecretReferenceAccountRow(accounts: .list([work]), machine: "Mac Studio", accountID: .constant(nil), onManage: {}).padding(40)
        }
    }

    #if canImport(UIKit)
    /// The 1Password pages as they are, with their lists and text fields, which an image renderer leaves out.
    func testTheOnePasswordPagesOnADevice() async throws {
        let work = OnePasswordAccount(id: "work", label: "Work", account: "team.1password.com", vault: "Dev"), home = OnePasswordAccount(id: "home", account: "my.1password.com")
        let model = SecretProvidersViewModel(machine: "Mac Studio") { call in
            var reply = SecretProvidersReply(revision: "1", accounts: [work, home])
            if case .test = call { reply.test = .signedOut }
            if case .whereUsed = call { reply.uses = [OnePasswordUse(kind: .project, name: "Shop"), OnePasswordUse(kind: .mcpServer, name: "github")] }
            return reply
        }
        await model.load()
        await model.test(work)
        await model.loadUses(of: work)
        let saved = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(saved) }
        for language in ["ko", "en"] {
            GoatL10n.setActiveLocale(Locale(identifier: language))
            for look in looks {
                try capture("onepassword-page-\(language)", look) { NavigationStack { SecretProvidersPage(model: model) } }
                try capture("onepassword-editor-\(language)", look) { SecretProviderEditor(model: model, account: work) }
                try capture("onepassword-new-\(language)", look) { SecretProviderEditor(model: model, account: nil) }
            }
        }
    }

    private func capture(_ name: String, _ look: Look, @ViewBuilder _ content: () -> some View) throws {
        let size = CGSize(width: 402, height: 874)
        let controller = UIHostingController(rootView: content()
            .environment(\.goatPalette, look.palette).environment(\.dynamicTypeSize, look.size).tint(look.palette.focus.color))
        controller.overrideUserInterfaceStyle = look.scheme == .dark ? .dark : .light
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.6))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        let image = UIGraphicsImageRenderer(size: size, format: format).image { controller.view.layer.render(in: $0.cgContext) }
        let png = try XCTUnwrap(image.pngData())
        XCTAssertGreaterThan(png.count, 30_000, "\(name) is an empty picture")
        guard let dir = ProcessInfo.processInfo.environment["SEALED_EVIDENCE_DIR"] else { return }
        try png.write(to: URL(fileURLWithPath: dir).appendingPathComponent("simulator-\(name)-\(look.name).png"))
    }
    #endif
}
