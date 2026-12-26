import Foundation
import Testing
@testable import GoatMobileiOSCore

/// What the archive of Build 33 is checked for: links, permission texts, names, and a legal page that never stays blank.
@Suite("Build 33 store hygiene", .serialized)
struct Build33StoreHygieneTests {
    private static let root = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    private static let languages: Set<String> = Set(GoatSupportedLocale.allCases.map(\.rawValue))
    private static let appTargets = [
        "GOAT2Native": "Preview", "GOAT2NativeDev": "Dev", "GOAT2ProductionCutover": "ProductionCutover", "GOAT2DevCutover": "DevCutover",
    ]

    private func text(_ path: String) throws -> String {
        try String(contentsOf: Self.root.appendingPathComponent(path), encoding: .utf8)
    }

    private func plist(_ path: String) throws -> [String: Any] {
        let data = try Data(contentsOf: Self.root.appendingPathComponent(path))
        return try #require(PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any])
    }

    /// The settings of an xcconfig file with its includes. A later line wins.
    private func settings(_ config: String) throws -> [String: String] {
        var values: [String: String] = [:]
        for line in try text("Configs/\(config).xcconfig").components(separatedBy: "\n") {
            if line.hasPrefix("#include") {
                let name = try #require(line.split(separator: "\"").dropFirst().first).replacingOccurrences(of: ".xcconfig", with: "")
                values.merge(try settings(name)) { $1 }
            } else if !line.hasPrefix("//"), let equals = line.range(of: " = ") {
                values[String(line[..<equals.lowerBound])] = String(line[equals.upperBound...])
            }
        }
        return values
    }

    private func expand(_ value: String, _ settings: [String: String]) -> String {
        var value = value
        while let start = value.range(of: "$("), let end = value.range(of: ")", range: start.upperBound..<value.endIndex) {
            value.replaceSubrange(start.lowerBound..<end.upperBound, with: settings[String(value[start.upperBound..<end.lowerBound])] ?? "")
        }
        return value
    }

    /// The part of project.yml that belongs to one target.
    private func target(_ name: String) throws -> String {
        let project = try text("project.yml")
        let start = try #require(project.range(of: "\n  \(name):\n"))
        let rest = project[start.upperBound...]
        let end = rest.range(of: #"\n  [A-Za-z]"#, options: .regularExpression)?.lowerBound ?? rest.endIndex
        return String(rest[..<end])
    }

    private func strings(_ path: String) throws -> [String: [String: String]] {
        let catalog = try #require(JSONSerialization.jsonObject(with: Data(contentsOf: Self.root.appendingPathComponent(path))) as? [String: Any])
        let entries = try #require(catalog["strings"] as? [String: [String: Any]])
        return try entries.mapValues { entry in
            let languages = try #require(entry["localizations"] as? [String: [String: [String: String]]])
            return languages.compactMapValues { $0["stringUnit"]?["value"] }
        }
    }

    // MARK: - Pairing links from the Camera

    private func schemes(of config: String) throws -> [String] {
        let settings = try settings(config)
        let types = try #require(plist("SupportingFiles/Info.plist")["CFBundleURLTypes"] as? [[String: Any]])
        return types.flatMap { ($0["CFBundleURLSchemes"] as? [String]) ?? [] }.map { expand($0, settings) }
    }

    /// Computers show `goat2://pair?...`. The Camera offers a link only when an app registers its scheme.
    @MainActor
    @Test func theShippingAppOpensThePairingCodeOfAComputer() throws {
        let registered = try schemes(of: "Preview")
        #expect(registered == ["goat2-native", "goat2"])
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none)
        navigator.linkSchemes = Set(registered)
        let code = try #require(URL(string: "goat2://pair?pen=" + String(repeating: "B", count: 120)))
        #expect(navigator.link(from: code) != nil)
        #expect(navigator.link(from: code) == navigator.link(from: try #require(URL(string: code.absoluteString.replacingOccurrences(of: "goat2://", with: "goat2-native://")))))
        // Links the app makes for itself keep its own scheme.
        #expect(try settings("Preview")["GOAT_URL_SCHEME"] == "goat2-native")
    }

    @Test(arguments: ["Preview", "Dev", "ProductionCutover", "DevCutover"])
    func everyBuildRegistersTwoUsableSchemes(config: String) throws {
        let registered = try schemes(of: config)
        #expect(registered.count == 2)
        #expect(Set(registered).count == 2, "registered twice: \(registered)")
        for scheme in registered { #expect(scheme.range(of: "^[a-z][a-z0-9+.-]*$", options: .regularExpression) != nil, "\(scheme)") }
        #expect(registered.contains("goat2") == ["Preview", "ProductionCutover"].contains(config))
    }

    // MARK: - Info.plist

    @Test func permissionTextsComeInEveryLanguageOfTheApp() throws {
        let info = try plist("SupportingFiles/Info.plist")
        let english = info.filter { $0.key.hasSuffix("UsageDescription") }.compactMapValues { $0 as? String }
        let translated = try strings("Resources/InfoPlist.xcstrings")
        #expect(english.count == 7)
        #expect(Set(translated.keys) == Set(english.keys))
        for (key, texts) in translated {
            #expect(Set(texts.keys) == Self.languages, "\(key)")
            #expect(texts["en"] == english[key], "\(key)")
            #expect(Set(texts.values).count == texts.count, "\(key) has one text for two languages")
            for (language, text) in texts {
                #expect(text.contains("GOAT2") && !text.contains("GOAT 2"), "\(key) \(language)")
            }
        }
        for name in Self.appTargets.keys {
            #expect(try target(name).contains("- path: Resources/InfoPlist.xcstrings\n"), "\(name)")
        }
    }

    @Test func liveActivitiesAreDeclaredOnlyWithTheExtensionThatDrawsThem() throws {
        let embedded = try target("GOAT2Native").contains("\n      - target: GOAT2NativeWidgets\n")
        #expect(try plist("SupportingFiles/Info.plist")["NSSupportsLiveActivities"] as? Bool == (embedded ? true : nil))
    }

    @Test func theAppIsCalledGOAT2Everywhere() throws {
        for config in Self.appTargets.values {
            let name = try #require(settings(config)["GOAT_DISPLAY_NAME"])
            #expect(name == (config.contains("Dev") ? name : "GOAT2"))
            #expect(name.hasPrefix("GOAT2"), "\(config): \(name)")
        }
        for part in ["Share", "Widget", "Watch", "NotificationService"] {
            #expect(try plist("Extensions/\(part)/Info.plist")["CFBundleDisplayName"] as? String == "GOAT2", "\(part)")
        }
        #expect(try plist("SupportingFiles/Info.plist")["CFBundleDisplayName"] as? String == "$(GOAT_DISPLAY_NAME)")
        #expect(try plist("SupportingFiles/Info.plist")["ITSAppUsesNonExemptEncryption"] as? Bool == false)
    }

    // MARK: - Release build

    @Test func releaseBuildsKeepTheirSymbolsAndNeedTheRustCore() throws {
        let release = try #require(text("project.yml").range(of: #"    Release:\n(      .*\n)+"#, options: .regularExpression))
        #expect(try text("project.yml")[release].contains("DEBUG_INFORMATION_FORMAT: dwarf-with-dsym"))
        let guardText = try text("Sources/App/ReleaseCoreGuard.swift")
        #expect(guardText.contains("#if os(iOS) && !DEBUG && !canImport(GoatClientCore)\n#error("))
    }

    // MARK: - Legal pages

    /// A new address needs a page that can fail well: trygoat.ai/support/ answered 404 while Build 30 was in review.
    @Test func sourcesNameOnlyTheKnownPagesOfTheWebsite() throws {
        // download opens in the browser, which says itself when a page does not load.
        let known: Set<String> = ["legal", "privacy-policy", "terms-of-service", "security-policy", "account/delete", "download"]
        let files = try #require(FileManager.default.enumerator(at: Self.root.appendingPathComponent("Sources"), includingPropertiesForKeys: nil))
        var found: Set<String> = []
        for case let file as URL in files where file.pathExtension == "swift" {
            let source = try String(contentsOf: file, encoding: .utf8)
            guard source.contains("https://trygoat.ai") else { continue }
            for match in source.matches(of: /https:\/\/trygoat\.ai\/?([a-z\/-]*)/) {
                found.insert(match.1.trimmingCharacters(in: CharacterSet(charactersIn: "/")))
            }
        }
        #expect(found == known)
    }

    @MainActor
    private func model(_ document: LegalDocument = .legal, _ opened: LegalOpenedURLs = LegalOpenedURLs()) -> SettingsLegalViewModel {
        SettingsLegalViewModel(document: document, onClose: {}, onOpenURL: { opened.urls.append($0) })
    }

    @MainActor
    @Test(arguments: [LegalDocument.legal, .privacy, .accountDeletion])
    func everyDocumentFailsWithAReasonARetryAndAContact(document: LegalDocument) throws {
        let opened = LegalOpenedURLs()
        let model = model(document, opened)
        #expect(LegalDocumentURL.isAllowed(document.url))
        #expect(model.allowsNavigation(to: document.url))
        #expect(opened.urls.isEmpty)
        model.loadStarted()
        #expect(!model.allowsResponse(status: 404, url: document.url))
        #expect(model.errorTitle == "Couldn't load \(document.name)")
        #expect(model.errorDetail == "The server returned status 404.")
        #expect(!model.showsProgress)
        #expect(model.contactText.contains("jun@lidgeai.com"))
        model.writeToContact()
        model.openInBrowser()
        #expect(opened.urls.map(\.absoluteString) == ["mailto:jun@lidgeai.com", document.url.absoluteString])
        model.tryAgain()
        #expect(model.errorDetail == nil)
        #expect(model.reloadGeneration == 1)
    }

    /// The sign-in page of a Wi-Fi network: the request leaves trygoat.ai before anything is on screen.
    @MainActor
    @Test func aPageThatLeadsElsewhereIsNotLeftBlank() throws {
        let opened = LegalOpenedURLs()
        let model = model(.legal, opened)
        let outside = try #require(URL(string: "https://wifi.example.com/login"))
        model.loadStarted()
        #expect(!model.allowsNavigation(to: outside))
        #expect(opened.urls == [outside])
        #expect(model.errorDetail == "The page led to another website, which opened in your browser.")
        // WebKit then reports the cancelled load, which must not replace the reason.
        model.loadFailed(description: "Frame load interrupted", domain: "WebKitErrorDomain", code: 102)
        #expect(model.failure == .moved)
        #expect(!model.showsProgress)
    }

    @MainActor
    @Test func aLinkOnAShownDocumentLeavesTheDocumentThere() throws {
        let opened = LegalOpenedURLs()
        let model = model(.legal, opened)
        model.loadStarted()
        #expect(!model.allowsNavigation(to: try #require(URL(string: "https://ads.example.com/frame")), isMainFrame: false))
        #expect(model.errorDetail == nil)
        model.loadFinished(url: LegalDocumentURL.legal)
        #expect(!model.allowsNavigation(to: try #require(URL(string: "https://example.com/elsewhere"))))
        #expect(model.errorDetail == nil)
    }

    /// The style of a page can be late. A link tapped meanwhile, or the time limit, keeps the document that is there.
    @MainActor
    @Test func anArrivedDocumentStaysWhileItsStyleIsLate() throws {
        let model = model()
        model.loadStarted()
        model.documentArrived()
        #expect(!model.allowsNavigation(to: try #require(URL(string: "https://example.com/elsewhere"))))
        #expect(model.failure == nil)
        #expect(model.showsProgress)
        model.loadTimedOut()
        #expect(model.failure == nil)
        #expect(!model.showsProgress)
    }

    @MainActor
    @Test func aLoadWithoutADocumentEndsWithAReason() {
        let slow = model()
        slow.loadStarted()
        slow.loadTimedOut()
        #expect(slow.errorDetail == "The page could not be loaded.")
        #expect(!slow.showsProgress)
        // HTTP 204: WebKit reports only that the load was interrupted.
        let empty = model()
        empty.loadStarted()
        empty.loadFailed(description: "Frame load interrupted", domain: "WebKitErrorDomain", code: 102)
        #expect(empty.errorDetail == "The page could not be loaded.")
        #expect(!empty.showsProgress)
        // A limit that ends after the page is there changes nothing.
        let done = model()
        done.loadStarted()
        done.loadFinished(url: LegalDocumentURL.legal)
        done.loadTimedOut()
        #expect(done.failure == nil)
    }

    @MainActor
    @Test func theLegalPageSpeaksEveryLanguageOfTheApp() throws {
        let catalog = try strings("Sources/Resources/LegalPage.xcstrings")
        for (key, texts) in catalog {
            #expect(Set(texts.keys) == Self.languages, "\(key)")
            let places = Set(texts.values.map { $0.components(separatedBy: "%@").count })
            #expect(places.count == 1, "\(key) loses its value in a language")
        }
        let before = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(before) }
        let model = model()
        model.loadStarted()
        _ = model.allowsResponse(status: 404, url: LegalDocumentURL.legal)
        var details: Set<String> = []
        for language in Self.languages {
            GoatL10n.setActiveLocale(Locale(identifier: language))
            details.insert(try #require(model.errorDetail))
            #expect(model.errorDetail == catalog["legal_page_error_status"]?[language]?.replacingOccurrences(of: "%@", with: "404"), "\(language)")
            #expect(model.contactTitle == catalog["legal_page_email"]?[language], "\(language)")
            #expect(model.contactText.contains(LegalDocumentURL.contactEmail), "\(language)")
            #expect(model.closeAccessibilityLabel == catalog["legal_page_close"]?[language], "\(language)")
        }
        #expect(details.count == Self.languages.count)
        GoatL10n.setActiveLocale(Locale(identifier: "ko"))
        #expect(model.tryAgainTitle == "다시 시도")
        #expect(model.documentName == "법적 고지")
    }
}
