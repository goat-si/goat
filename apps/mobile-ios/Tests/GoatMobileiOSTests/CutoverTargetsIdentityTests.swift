import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("iOS Cutover Targets & Identity Isolation (Class C4)")
struct CutoverTargetsIdentityTests {
    private static var mobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
    }

    @Test("devCutover and productionCutover identities match RN mobileAppIdentity and app.config.ts")
    func cutoverStaticIdentitiesMatchRN() {
        #expect(GoatAppIdentity.devCutover == GoatAppIdentity(
            bundleIdentifier: "si.goat.goat2.mobile.dev",
            displayName: "GOAT 2 Dev",
            urlScheme: "goat2-dev",
            keychainAccessGroup: "U9ATA49N28.si.goat.goat2.mobile.dev",
            appGroupIdentifier: "group.si.goat.goat2.mobile.dev",
            penChannel: .dev
        ))
        #expect(GoatAppIdentity.productionCutover == GoatAppIdentity(
            bundleIdentifier: "si.goat.goat2.mobile",
            displayName: "GOAT 2",
            urlScheme: "goat2",
            keychainAccessGroup: "U9ATA49N28.si.goat.goat2.mobile",
            appGroupIdentifier: "group.si.goat.goat2.mobile",
            penChannel: .release
        ))

        let resolvedDevCutover = GoatAppIdentity.from(
            infoDictionary: [
                "CFBundleIdentifier": "si.goat.goat2.mobile.dev",
                "CFBundleDisplayName": "GOAT 2 Dev",
                "GOATURLScheme": "goat2-dev",
                "GOATPenChannel": "dev",
                "GOATKeychainAccessGroup": "U9ATA49N28.si.goat.goat2.mobile.dev",
                "GOATAppGroupIdentifier": "group.si.goat.goat2.mobile.dev",
            ]
        )
        #expect(resolvedDevCutover == .devCutover)
        #expect(GoatAppIdentity.from(infoDictionary: nil, bundleIdentifier: "si.goat.goat2.mobile.dev") == .devCutover)
        #expect(GoatAppIdentity.from(infoDictionary: nil, bundleIdentifier: "si.goat.goat2.mobile") == .productionCutover)
    }

    @Test("Cutover bundle IDs enforce strict Pen channel isolation against misconfiguration")
    func cutoverBundleIDsLockPenChannel() {
        // Production cutover can NEVER talk to dev Pen channel, even if explicit plist config is wrong
        // or bundleIdentifier has surrounding whitespace/casing quirks.
        #expect(GoatAppIdentity.resolvePenChannel(explicitChannel: "dev", bundleIdentifier: "si.goat.goat2.mobile") == .release)
        #expect(GoatAppIdentity.resolvePenChannel(explicitChannel: "dev", bundleIdentifier: " SI.GOAT.GOAT2.MOBILE ") == .release)
        #expect(GoatAppIdentity.resolvePenChannel(explicitChannel: nil, bundleIdentifier: "si.goat.goat2.mobile") == .release)
        let misconfiguredProd = GoatAppIdentity.from(
            infoDictionary: [
                "CFBundleIdentifier": "si.goat.goat2.mobile",
                "GOATPenChannel": "dev",
            ]
        )
        #expect(misconfiguredProd.penChannel == .release)

        // Dev cutover can NEVER talk to release Pen channel, even if explicit plist config is wrong.
        #expect(GoatAppIdentity.resolvePenChannel(explicitChannel: "release", bundleIdentifier: "si.goat.goat2.mobile.dev") == .dev)
        #expect(GoatAppIdentity.resolvePenChannel(explicitChannel: "release", bundleIdentifier: " SI.GOAT.GOAT2.MOBILE.DEV ") == .dev)
        #expect(GoatAppIdentity.resolvePenChannel(explicitChannel: nil, bundleIdentifier: "si.goat.goat2.mobile.dev") == .dev)
        let misconfiguredDev = GoatAppIdentity.from(
            infoDictionary: [
                "CFBundleIdentifier": "si.goat.goat2.mobile.dev",
                "GOATPenChannel": "release",
            ]
        )
        #expect(misconfiguredDev.penChannel == .dev)
    }

    @Test("Prefixless or unexpanded GOATKeychainAccessGroup in Info.plist still resolves with U9ATA49N28 team prefix")
    func prefixlessKeychainAccessGroupPreservesTeamPrefix() {
        let prefixlessProd = GoatAppIdentity.from(
            infoDictionary: [
                "CFBundleIdentifier": "si.goat.goat2.mobile",
                "GOATKeychainAccessGroup": "si.goat.goat2.mobile",
            ]
        )
        #expect(prefixlessProd.keychainAccessGroup == "U9ATA49N28.si.goat.goat2.mobile")

        let prefixlessDev = GoatAppIdentity.from(
            infoDictionary: [
                "CFBundleIdentifier": "si.goat.goat2.mobile.dev",
                "GOATKeychainAccessGroup": "si.goat.goat2.mobile.dev",
            ]
        )
        #expect(prefixlessDev.keychainAccessGroup == "U9ATA49N28.si.goat.goat2.mobile.dev")

        let leadingDotDev = GoatAppIdentity.from(
            infoDictionary: [
                "CFBundleIdentifier": "si.goat.goat2.mobile.dev",
                "GOATKeychainAccessGroup": ".si.goat.goat2.mobile.dev",
            ]
        )
        #expect(leadingDotDev.keychainAccessGroup == "U9ATA49N28.si.goat.goat2.mobile.dev")

        let unexpandedPlaceholder = GoatAppIdentity.from(
            infoDictionary: [
                "CFBundleIdentifier": "si.goat.goat2.mobile.dev",
                "GOATKeychainAccessGroup": "$(AppIdentifierPrefix)si.goat.goat2.mobile.dev",
            ]
        )
        #expect(unexpandedPlaceholder.keychainAccessGroup == "U9ATA49N28.si.goat.goat2.mobile.dev")

        let prefixlessNative = GoatAppIdentity.from(
            infoDictionary: [
                "CFBundleIdentifier": "si.goat.goat2.native",
                "GOATKeychainAccessGroup": "si.goat.goat2.native",
            ]
        )
        #expect(prefixlessNative.keychainAccessGroup == "U9ATA49N28.si.goat.goat2.native")
    }

    @Test("All four project.yml targets, xcconfigs, and entitlements match RN and keep Preview/Dev isolated")
    func projectConfigsAndEntitlementsAreExactAndIsolated() throws {
        struct TargetSpec {
            let target: String
            let xcconfig: String
            let entitlements: String
            let bundleID: String
            let displayName: String
            let urlScheme: String
            let penChannel: String
            let xcconfigKeychainGroup: String
            let entitlementsKeychainGroup: String
            let appGroup: String
        }

        let specs: [TargetSpec] = [
            TargetSpec(
                target: "GOAT2Native",
                xcconfig: "Configs/Preview.xcconfig",
                entitlements: "SupportingFiles/GOAT2Native.entitlements",
                bundleID: "si.goat.goat2.native",
                displayName: "GOAT 2 Native",
                urlScheme: "goat2-native",
                penChannel: "release",
                xcconfigKeychainGroup: "$(DEVELOPMENT_TEAM).si.goat.goat2.native",
                entitlementsKeychainGroup: "$(AppIdentifierPrefix)si.goat.goat2.native",
                appGroup: "group.si.goat.goat2.native"
            ),
            TargetSpec(
                target: "GOAT2NativeDev",
                xcconfig: "Configs/Dev.xcconfig",
                entitlements: "SupportingFiles/GOAT2NativeDev.entitlements",
                bundleID: "si.goat.goat2.native.dev",
                displayName: "GOAT 2 Native Dev",
                urlScheme: "goat2-native-dev",
                penChannel: "dev",
                xcconfigKeychainGroup: "$(DEVELOPMENT_TEAM).si.goat.goat2.native.dev",
                entitlementsKeychainGroup: "$(AppIdentifierPrefix)si.goat.goat2.native.dev",
                appGroup: "group.si.goat.goat2.native.dev"
            ),
            TargetSpec(
                target: "GOAT2ProductionCutover",
                xcconfig: "Configs/ProductionCutover.xcconfig",
                entitlements: "SupportingFiles/GOAT2ProductionCutover.entitlements",
                bundleID: "si.goat.goat2.mobile",
                displayName: "GOAT 2",
                urlScheme: "goat2",
                penChannel: "release",
                xcconfigKeychainGroup: "$(DEVELOPMENT_TEAM).si.goat.goat2.mobile",
                entitlementsKeychainGroup: "$(AppIdentifierPrefix)si.goat.goat2.mobile",
                appGroup: "group.si.goat.goat2.mobile"
            ),
            TargetSpec(
                target: "GOAT2DevCutover",
                xcconfig: "Configs/DevCutover.xcconfig",
                entitlements: "SupportingFiles/GOAT2DevCutover.entitlements",
                bundleID: "si.goat.goat2.mobile.dev",
                displayName: "GOAT 2 Dev",
                urlScheme: "goat2-dev",
                penChannel: "dev",
                xcconfigKeychainGroup: "$(DEVELOPMENT_TEAM).si.goat.goat2.mobile.dev",
                entitlementsKeychainGroup: "$(AppIdentifierPrefix)si.goat.goat2.mobile.dev",
                appGroup: "group.si.goat.goat2.mobile.dev"
            ),
        ]

        let projectYML = try String(contentsOf: Self.mobileIOSRoot.appendingPathComponent("project.yml"), encoding: .utf8)
        for spec in specs {
            let block = try #require(
                Self.projectTargetBlock(named: spec.target, in: projectYML),
                "Missing target block for \(spec.target) in project.yml"
            )
            #expect(block.contains("Debug: \(spec.xcconfig)"))
            #expect(block.contains("Release: \(spec.xcconfig)"))
            #expect(block.contains("CODE_SIGN_ENTITLEMENTS: \(spec.entitlements)"))
            // Without the catalog the target builds with no app icon.
            #expect(block.contains("- path: Resources/Assets.xcassets"), "\(spec.target) has no asset catalog")

            let xcconfigText = try String(contentsOf: Self.mobileIOSRoot.appendingPathComponent(spec.xcconfig), encoding: .utf8)
            let settings = Self.parseXcconfig(xcconfigText)
            #expect(settings["PRODUCT_BUNDLE_IDENTIFIER"] == spec.bundleID)
            #expect(settings["GOAT_DISPLAY_NAME"] == spec.displayName)
            #expect(settings["GOAT_URL_SCHEME"] == spec.urlScheme)
            #expect(settings["GOAT_PEN_CHANNEL"] == spec.penChannel)
            #expect(settings["GOAT_KEYCHAIN_ACCESS_GROUP"] == spec.xcconfigKeychainGroup)
            #expect(settings["GOAT_APP_GROUP_ID"] == spec.appGroup)

            let entData = try Data(contentsOf: Self.mobileIOSRoot.appendingPathComponent(spec.entitlements))
            let plist = try #require(
                PropertyListSerialization.propertyList(from: entData, options: [], format: nil) as? [String: Any]
            )
            let keychainGroups = try #require(plist["keychain-access-groups"] as? [String])
            let appGroups = try #require(plist["com.apple.security.application-groups"] as? [String])
            let appleSignIn = try #require(plist["com.apple.developer.applesignin"] as? [String])
            // Strict 1:1 isolation: every target gets ONLY its own keychain group and app group.
            #expect(keychainGroups == [spec.entitlementsKeychainGroup])
            #expect(appGroups == [spec.appGroup])
            #expect(appleSignIn == ["Default"])
        }

        // Explicitly confirm normal Preview & Dev targets never share RN cutover keychain groups.
        let nativePreviewEnt = try String(
            contentsOf: Self.mobileIOSRoot.appendingPathComponent("SupportingFiles/GOAT2Native.entitlements"),
            encoding: .utf8
        )
        let nativeDevEnt = try String(
            contentsOf: Self.mobileIOSRoot.appendingPathComponent("SupportingFiles/GOAT2NativeDev.entitlements"),
            encoding: .utf8
        )
        #expect(!nativePreviewEnt.contains("si.goat.goat2.mobile"))
        #expect(!nativeDevEnt.contains("si.goat.goat2.mobile"))
    }

    private static func projectTargetBlock(named target: String, in projectYML: String) -> String? {
        let lines = projectYML.components(separatedBy: .newlines)
        guard let targetsStart = lines.firstIndex(where: { $0 == "targets:" }) else { return nil }
        let targetHeader = "  \(target):"
        guard let startIndex = lines[(targetsStart + 1)...].firstIndex(where: { $0 == targetHeader }) else {
            return nil
        }
        var endIndex = lines.endIndex
        for idx in (startIndex + 1)..<lines.endIndex {
            let line = lines[idx]
            if line.isEmpty { continue }
            // Stop at next top-level section (column 0) or sibling target (2-space indent key).
            if !line.hasPrefix(" ") || (line.hasPrefix("  ") && !line.hasPrefix("   ") && line.hasSuffix(":")) {
                endIndex = idx
                break
            }
        }
        return lines[startIndex..<endIndex].joined(separator: "\n")
    }

    private static func parseXcconfig(_ text: String) -> [String: String] {
        var result: [String: String] = [:]
        for rawLine in text.split(whereSeparator: \.isNewline) {
            let line = rawLine.trimmingCharacters(in: .whitespaces)
            guard !line.isEmpty, !line.hasPrefix("//"), !line.hasPrefix("#") else { continue }
            guard let eq = line.firstIndex(of: "=") else { continue }
            let key = line[..<eq].trimmingCharacters(in: .whitespaces)
            let value = line[line.index(after: eq)...].trimmingCharacters(in: .whitespaces)
            result[key] = value
        }
        return result
    }
}
