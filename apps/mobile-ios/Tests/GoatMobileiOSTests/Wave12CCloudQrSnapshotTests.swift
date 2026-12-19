import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless snapshot PNGs for the Wave 12C account card, cloud run card and QR sheet.
/// Renders through `UIHostingController` + `layer.render` at scale 2. Without `GOAT_SNAPSHOT_DIR`
/// (every CI and `swift test` run) the case skips.
@MainActor
final class Wave12CCloudQrSnapshotTests: XCTestCase {
    private func outputDirectory() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private struct Harness<Content: View>: View {
        let palette: GoatColorPalette
        let scheme: ColorScheme
        @ViewBuilder let content: () -> Content

        var body: some View {
            content()
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                .background(palette.screen.color)
        }
    }

    func testWriteWave12CCloudQrSnapshots() async throws {
        let directory = try outputDirectory()
        #if canImport(UIKit)
        let shots = try await populatedShots()
        var written: [String] = []
        for (themeName, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            for shot in shots {
                let file = directory.appendingPathComponent("wave12c-\(shot.name)-\(themeName)@2x.png")
                try render(
                    Harness(palette: palette, scheme: scheme) { shot.view },
                    size: shot.size,
                    scheme: scheme,
                    to: file
                )
                written.append(file.lastPathComponent)
            }
        }
        XCTAssertEqual(written.count, 18)
        #else
        _ = directory
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }

    private struct Shot {
        let name: String
        let size: CGSize
        let view: AnyView
    }

    private func populatedShots() async throws -> [Shot] {
        let signedIn = await accountModel(PreviewCloudAccountClient.sample)
        var signedOutSnapshot = CloudAccountSnapshot.signedOut
        signedOutSnapshot.supportsAppleSignIn = true
        let signedOut = await accountModel(signedOutSnapshot)
        var awaitingSnapshot = PreviewCloudAccountClient.sample
        awaitingSnapshot.status = .awaitingApproval
        awaitingSnapshot.roomState = .connecting
        awaitingSnapshot.pendingApproval = CloudPendingApproval(
            requestId: "acct-mac-studio",
            nodeId: "mac-studio",
            machineName: "Mac Studio",
            code: "482917",
            expiresAtMs: 1_900_000_000_000,
            startedAtMs: 1_800_000_000_000
        )
        awaitingSnapshot.error = CloudAccountCopy.approvalExpired
        let awaiting = await accountModel(awaitingSnapshot)
        XCTAssertEqual(signedIn.account.machines.count, 3)
        XCTAssertEqual(signedOut.account.status, .signedOut)
        XCTAssertEqual(signedOut.account.supportsAppleSignIn, true)
        XCTAssertNotNil(awaiting.account.pendingApproval)
        XCTAssertEqual(awaiting.account.error, CloudAccountCopy.approvalExpired)

        let running = try XCTUnwrap(presentCloudRunCard(PreviewCloudRunClient.sample[0]))
        let succeeded = try XCTUnwrap(presentCloudRunCard(PreviewCloudRunClient.sample[1]))
        let failed = try XCTUnwrap(presentCloudRunCard(PreviewCloudRunClient.sample[2]))
        XCTAssertEqual(running.phase, .running)
        XCTAssertEqual(succeeded.phase, .succeeded)
        XCTAssertNotNil(succeeded.prUrl)
        XCTAssertEqual(failed.phase, .failed)
        XCTAssertTrue(failed.canRetry)

        let mesh = try await qrModel(request: PreviewQrApprovalClient.meshRequest, code: "482917")
        let web = try await qrModel(request: PreviewQrApprovalClient.webRequest, code: nil)
        let approved = try await qrModel(request: PreviewQrApprovalClient.meshRequest, code: "482917", approve: true)
        XCTAssertEqual(mesh.phase, .ready)
        XCTAssertEqual(mesh.displayedVerifyCode, "482 917")
        XCTAssertEqual(web.hosts.count, 2)
        XCTAssertEqual(web.phase, .ready)
        if case .approved(let kind) = approved.phase {
            XCTAssertEqual(kind, .meshJoin)
        } else {
            XCTFail("Expected an approved QR sheet")
        }

        let accountSize = CGSize(width: 390, height: 720)
        let runSize = CGSize(width: 390, height: 360)
        let qrSize = CGSize(width: 390, height: 1400)
        return [
            Shot(name: "account-signed-in", size: accountSize, view: AnyView(CloudAccountCardView(viewModel: signedIn))),
            Shot(name: "account-signed-out", size: accountSize, view: AnyView(CloudAccountCardView(viewModel: signedOut))),
            Shot(name: "account-awaiting", size: accountSize, view: AnyView(CloudAccountCardView(viewModel: awaiting))),
            Shot(
                name: "run-running",
                size: runSize,
                view: AnyView(CloudRunStatusCardView(card: running, onRetry: {}, onOpen: { _ in true }))
            ),
            Shot(
                name: "run-succeeded",
                size: runSize,
                view: AnyView(CloudRunStatusCardView(card: succeeded, onRetry: {}, onOpen: { _ in true }))
            ),
            Shot(
                name: "run-failed",
                size: runSize,
                view: AnyView(CloudRunStatusCardView(card: failed, onRetry: {}, onOpen: { _ in true }))
            ),
            Shot(name: "qr-mesh", size: qrSize, view: AnyView(sheet(mesh))),
            Shot(name: "qr-web", size: qrSize, view: AnyView(sheet(web))),
            Shot(name: "qr-approved", size: qrSize, view: AnyView(sheet(approved))),
        ]
    }

    private func accountModel(_ snapshot: CloudAccountSnapshot) async -> CloudWorkspacesViewModel {
        let model = CloudWorkspacesViewModel(
            accountClient: PreviewCloudAccountClient(snapshot: snapshot),
            runClient: PreviewCloudRunClient(runs: []),
            now: { 1_800_000_000_000 }
        )
        await model.refresh()
        return model
    }

    private func qrModel(request: QrApprovalRequest, code: String?, approve: Bool = false) async throws -> QrApprovalViewModel {
        let model = QrApprovalViewModel(
            request: request,
            hosts: PreviewQrApprovalClient.sampleHosts,
            client: PreviewQrApprovalClient(),
            authorizer: ScriptAuthorizer([.authorized]),
            now: { 1_899_999_880_000 }
        )
        await model.load()
        if let code {
            model.setVerifyCode(code)
        }
        if approve {
            await model.approve()
        }
        return model
    }

    private func sheet(_ model: QrApprovalViewModel) -> some View {
        QrApprovalSheetView(viewModel: model, onDismiss: {}, onApproved: { _ in })
    }

    #if canImport(UIKit)
    private func render<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.setNeedsLayout()
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.4))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
        }
        let data = try XCTUnwrap(image.pngData())
        try data.write(to: url)
        window.isHidden = true
    }
    #endif
}
