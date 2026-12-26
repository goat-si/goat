import CoreGraphics
import Foundation
import SwiftUI
import Testing
@testable import GoatMobileiOSCore

/// What App Store Review checks in the shipped bundle: the privacy manifest, the permission texts and the account card.
@Suite("Build 29 store compliance")
struct Build29StoreComplianceTests {
    private static let root = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    private func plist(_ path: String) throws -> [String: Any] {
        let data = try Data(contentsOf: Self.root.appendingPathComponent(path))
        return try #require(PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any])
    }

    // MARK: - Privacy manifest

    /// Disk space is the Rust core: SQLite calls statfs and fstatfs, rustix fstatfs and fstatvfs. The rest is Swift code.
    @Test func privacyManifestDeclaresTheKnownRequiredReasonAPIs() throws {
        let manifest = try plist("Resources/PrivacyInfo.xcprivacy")
        #expect(manifest["NSPrivacyTracking"] as? Bool == false)
        #expect((manifest["NSPrivacyTrackingDomains"] as? [String])?.isEmpty == true)
        let entries = try #require(manifest["NSPrivacyAccessedAPITypes"] as? [[String: Any]])
        var reasons: [String: [String]] = [:]
        for entry in entries {
            let category = try #require(entry["NSPrivacyAccessedAPIType"] as? String)
            reasons[category] = try #require(entry["NSPrivacyAccessedAPITypeReasons"] as? [String])
        }
        #expect(entries.count == 4)
        #expect(reasons == [
            "NSPrivacyAccessedAPICategoryUserDefaults": ["CA92.1", "1C8F.1"],
            "NSPrivacyAccessedAPICategoryFileTimestamp": ["C617.1"],
            "NSPrivacyAccessedAPICategorySystemBootTime": ["35F9.1"],
            "NSPrivacyAccessedAPICategoryDiskSpace": ["E174.1"],
        ])
    }

    @Test func privacyManifestDeclaresTheAccountDataOfThePolicy() throws {
        let manifest = try plist("Resources/PrivacyInfo.xcprivacy")
        let entries = try #require(manifest["NSPrivacyCollectedDataTypes"] as? [[String: Any]])
        #expect(entries.count == 7)
        #expect(Set(entries.compactMap { $0["NSPrivacyCollectedDataType"] as? String }) == [
            "NSPrivacyCollectedDataTypeEmailAddress",
            "NSPrivacyCollectedDataTypeName",
            "NSPrivacyCollectedDataTypeUserID",
            "NSPrivacyCollectedDataTypeDeviceID",
            "NSPrivacyCollectedDataTypeCoarseLocation",
            "NSPrivacyCollectedDataTypeCustomerSupport",
            "NSPrivacyCollectedDataTypeOtherDiagnosticData",
        ])
        // A report about an AI answer has a note, the provider, the app version and the language, and goes out without an account.
        let report: Set = ["NSPrivacyCollectedDataTypeCustomerSupport", "NSPrivacyCollectedDataTypeOtherDiagnosticData"]
        for entry in entries {
            let type = try #require(entry["NSPrivacyCollectedDataType"] as? String)
            #expect(entry["NSPrivacyCollectedDataTypeLinked"] as? Bool == !report.contains(type))
            #expect(entry["NSPrivacyCollectedDataTypeTracking"] as? Bool == false)
            #expect(entry["NSPrivacyCollectedDataTypePurposes"] as? [String] == ["NSPrivacyCollectedDataTypePurposeAppFunctionality"])
        }
    }

    @Test(arguments: ["GOAT2Native", "GOAT2ProductionCutover"])
    func shippingTargetsBundleThePrivacyManifest(target: String) throws {
        let project = try String(contentsOf: Self.root.appendingPathComponent("project.yml"), encoding: .utf8)
        let start = try #require(project.range(of: "\n  \(target):\n"))
        let block = try #require(project[start.upperBound...].components(separatedBy: "\n    dependencies:").first)
        #expect(block.contains("- path: Resources/PrivacyInfo.xcprivacy\n        buildPhase: resources"))
    }

    // MARK: - Info.plist

    @Test func permissionTextsNameTheAppAsItIsInTheStore() throws {
        let info = try plist("SupportingFiles/Info.plist")
        #expect(info["CFBundleName"] as? String == "$(GOAT_DISPLAY_NAME)")
        let texts = info.filter { $0.key.hasSuffix("UsageDescription") }.compactMapValues { $0 as? String }
        #expect(texts.count == 7)
        for (key, text) in texts {
            #expect(text.contains("GOAT2"), "\(key)")
            #expect(!text.contains("GOAT 2"), "\(key)")
        }
        let microphone = try #require(texts["NSMicrophoneUsageDescription"])
        #expect(microphone.contains("voice input"))
        #expect(microphone.contains("live voice calls"))
        #expect(texts["NSSpeechRecognitionUsageDescription"] == "GOAT2 turns your speech into text for messages.")
        #expect(info["NSBonjourServices"] == nil, "nothing browses Bonjour")
    }

    // MARK: - Account card

    /// Since Build 33 the page opens in the app, where a page that does not load says why (Build33StoreHygieneTests).
    @MainActor
    @Test func deleteAccountOpensTheDeletionPageWithoutAComputer() async throws {
        let signedIn = CloudAccountSnapshot(status: .signedIn, roomState: .paused, email: "ada@example.com", accountId: "acct-1")
        let model = CloudWorkspacesViewModel(
            accountClient: PreviewCloudAccountClient(snapshot: signedIn), runClient: PreviewCloudRunClient(), now: { 0 }
        )
        await model.refresh()
        #expect(model.account.machines.isEmpty)
        #expect(model.account.hasAccount)
        #expect(!model.showsAccountDeletion)
        // The card of a signed-in account has the button, and the button opens the page.
        let card = try String(contentsOf: Self.root.appendingPathComponent("Sources/Features/Library/Projects/CloudWorkspacesView.swift"), encoding: .utf8)
        let signedInBody = try #require(card.components(separatedBy: "func signedInBody(").last?.components(separatedBy: "\n    }\n").first)
        let button = try #require(signedInBody.components(separatedBy: "GoatSecondaryButton(CloudAccountCopy.deleteAccount").last)
        #expect(signedInBody != button)
        #expect(button.contains("viewModel.showsAccountDeletion = true"))
        #expect(card.contains(".sheet(isPresented: $viewModel.showsAccountDeletion) { LegalDocumentSheet(document: .accountDeletion) }"))
        #expect(LegalDocument.accountDeletion.url.absoluteString == "https://trygoat.ai/account/delete/")
    }

    @Test func signedOutTitleNamesNoProvider() {
        let title = cloudAccountHeaderTitle(.signedOut)
        #expect(!title.isEmpty)
        #expect(!title.contains("Google"))
        #expect(!title.contains("Apple"))
    }

    /// Both sign-in buttons carry the same fill: a column through the card crosses twice as much of it with Apple as without.
    @MainActor
    @Test(arguments: [false, true])
    func appleSignInWeighsAsMuchAsGoogle(dark: Bool) async throws {
        let palette = dark ? GoatColorPalette.dark : .light
        let googleOnly = try await primaryPixels(palette: palette, dark: dark, apple: false)
        let both = try await primaryPixels(palette: palette, dark: dark, apple: true)
        #expect(googleOnly >= 40)
        #expect(both == googleOnly * 2)
    }

    @MainActor
    private func primaryPixels(palette: GoatColorPalette, dark: Bool, apple: Bool) async throws -> Int {
        var snapshot = CloudAccountSnapshot.signedOut
        snapshot.supportsAppleSignIn = apple
        let model = CloudWorkspacesViewModel(
            accountClient: PreviewCloudAccountClient(snapshot: snapshot), runClient: PreviewCloudRunClient(), now: { 0 }
        )
        await model.refresh()
        #expect(model.account.supportsAppleSignIn == apple)
        let renderer = ImageRenderer(content: CloudAccountCardView(viewModel: model)
            .frame(width: 360)
            .fixedSize(horizontal: false, vertical: true)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, dark ? .dark : .light))
        let image = try #require(renderer.cgImage)
        let space = try #require(CGColorSpace(name: CGColorSpace.sRGB))
        let context = try #require(CGContext(
            data: nil, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width * 4,
            space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        let bytes = try #require(context.data)
        let pixels = bytes.bindMemory(to: UInt8.self, capacity: image.width * image.height * 4)
        let fill = palette.primary.color.resolve(in: EnvironmentValues())
        let wanted = [fill.red, fill.green, fill.blue].map { Int(($0 * 255).rounded()) }
        // 36 points from the right edge: inside the buttons, clear of their centred titles.
        let column = image.width - 36
        return (0..<image.height).count { row in
            let start = (row * image.width + column) * 4
            return (0..<3).allSatisfy { abs(Int(pixels[start + $0]) - wanted[$0]) <= 3 }
        }
    }
}
