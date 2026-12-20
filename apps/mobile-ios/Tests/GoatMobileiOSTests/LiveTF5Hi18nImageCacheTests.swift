import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class LiveTF5Hi18nImageCacheTests: XCTestCase {
    // MARK: - P0-19: Bundled Localizable.xcstrings, GoatL10n, WorkspaceTab & SettingsHubModel

    func testResourceBundleCompilesAllNineLocalesAndResolvesKoreanStrings() throws {
        let bundle = GoatL10n.resourceBundle
        for locale in GoatSupportedLocale.allCases {
            let lprojPath = bundle.path(forResource: locale.rawValue, ofType: "lproj")
            XCTAssertNotNil(
                lprojPath,
                "Expected GoatL10n.resourceBundle to bundle compiled \(locale.rawValue).lproj"
            )
        }

        let ko = Locale(identifier: "ko")
        let koKR = Locale(identifier: "ko_KR")
        let en = Locale(identifier: "en")
        let ja = Locale(identifier: "ja")

        XCTAssertEqual(GoatL10n.string(.tabBots, locale: ko), "봇")
        XCTAssertEqual(GoatL10n.string(.tabThreads, locale: ko), "스레드")
        XCTAssertEqual(GoatL10n.string(.tabInbox, locale: ko), "받은함")
        XCTAssertEqual(GoatL10n.string(.tabLibrary, locale: ko), "라이브러리")
        XCTAssertEqual(GoatL10n.string(.settingsAppearance, locale: koKR), "모양")
        XCTAssertEqual(GoatL10n.string(.settingsLanguage, locale: koKR), "언어")
        XCTAssertEqual(GoatL10n.string(.notificationsTitle, locale: ko), "알림")
        XCTAssertEqual(GoatL10n.string(.threadsArchivedTitle, locale: ko), "보관된 스레드")
        XCTAssertEqual(GoatL10n.string(.memoryTitle, locale: ko), "메모리")
        XCTAssertEqual(GoatL10n.string(.commonNone, locale: ko), "없음")
        XCTAssertEqual(GoatL10n.string(.tabBots, locale: en), "Bots")
        XCTAssertNotEqual(GoatL10n.string(.tabBots, locale: ja), "Bots")

        XCTAssertEqual(
            GoatL10n.format(.threadsOnHost, locale: ko, "Mac Studio"),
            "Mac Studio의 스레드"
        )
        XCTAssertEqual(
            GoatL10n.format(.threadsArchivedCount, locale: ko, Int64(4)),
            "보관됨 (4)"
        )
    }

    func testResolveAppLocaleMatchesRNLocaleSelectionRules() {
        XCTAssertEqual(GoatL10n.resolveAppLocale(preference: "ko", systemLocales: ["en-US"]).identifier, "ko")
        XCTAssertEqual(GoatL10n.resolveAppLocale(preference: "pt-BR", systemLocales: ["en-US"]).identifier, "pt-BR")
        XCTAssertEqual(GoatL10n.resolveAppLocale(preference: "system", systemLocales: ["ko-KR", "en-US"]).identifier, "ko")
        XCTAssertEqual(GoatL10n.resolveAppLocale(preference: "system", systemLocales: ["zh-Hans-CN", "en-US"]).identifier, "zh")
        // Traditional Chinese tags must not match Simplified `zh` (matches RN TRADITIONAL_CHINESE rule).
        XCTAssertEqual(GoatL10n.resolveAppLocale(preference: "system", systemLocales: ["zh-Hant-TW", "ja-JP"]).identifier, "ja")
        XCTAssertEqual(GoatL10n.resolveAppLocale(preference: "system", systemLocales: ["pt_BR"]).identifier, "pt-BR")
        XCTAssertEqual(GoatL10n.resolveAppLocale(preference: "system", systemLocales: ["xx-YY"]).identifier, "en")
    }

    func testWorkspaceTabAndSettingsHubModelResolveKoreanAndEnglish() {
        let previous = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(previous) }

        let ko = Locale(identifier: "ko")
        GoatL10n.setActiveLocale(ko)
        XCTAssertEqual(WorkspaceTab.bots.title, "봇")
        XCTAssertEqual(WorkspaceTab.threads.title, "스레드")
        XCTAssertEqual(WorkspaceTab.inbox.title, "받은함")
        XCTAssertEqual(WorkspaceTab.library.title, "라이브러리")
        XCTAssertEqual(WorkspaceTab.bots.museComposerPlaceholder, "GOAT에게 메시지 보내기")
        XCTAssertEqual(WorkspaceTab.threads.museComposerPlaceholder, "새 스레드")
        XCTAssertNil(WorkspaceTab.inbox.museComposerPlaceholder)
        XCTAssertNil(WorkspaceTab.library.museComposerPlaceholder)

        var capabilities = SettingsHostCapabilities.notExposed
        capabilities.account = true
        capabilities.goatBotHomeSupported = true
        capabilities.memoryReachableMachineIDs = ["m1"]
        capabilities.fleetMachineCount = 3
        var prefs = SettingsPreferenceDocument()
        prefs.language = "system"
        let studio = SettingsHubMachine(id: "m1", label: "Studio", hostAddress: "studio.local", isOnline: true, hasConnectionError: false)
        let sections = SettingsHubModel.sections(
            SettingsHubInput(machines: [studio], capabilities: capabilities, preferences: prefs),
            locale: ko
        )

        XCTAssertEqual(sections.map(\.title), ["연결", "인터페이스", "자동화", "프로젝트 및 스레드", "앱"])
        XCTAssertEqual(sections[0].rows.map(\.title), ["계정", "연결된 호스트", "알림"])
        XCTAssertEqual(sections[0].rows[1].value, "1 · 플릿 3대")
        XCTAssertEqual(sections[1].rows.map(\.title), ["모양", "언어", "키보드", "마이크"])
        XCTAssertEqual(sections[1].rows[1].value, "시스템 기본값")
        XCTAssertEqual(sections[2].rows.map(\.title), ["GOAT Bot", "채널", "커넥터", "결정 요청함"])
        XCTAssertEqual(sections[3].rows.suffix(2).map(\.title), ["보관된 스레드", "메모리 · Studio"])
        XCTAssertEqual(sections[4].rows.map(\.title), ["GOAT 2 정보"])

        // Both Korean and English search terms match localized Settings rows.
        XCTAssertEqual(SettingsHubModel.filtered(sections, query: "모양").first?.rows.map(\.id), ["SettingsAppearance"])
        XCTAssertEqual(SettingsHubModel.filtered(sections, query: "dark mode").first?.rows.map(\.id), ["SettingsAppearance"])
        XCTAssertEqual(SettingsHubModel.filtered(sections, query: "알림").first?.rows.map(\.id), ["SettingsNotifications"])

        GoatL10n.setActiveLocale(Locale(identifier: "en"))
        XCTAssertEqual(WorkspaceTab.bots.title, "Bots")
        XCTAssertEqual(WorkspaceTab.threads.museComposerPlaceholder, "New thread")
    }

    func testProjectYmlBundlesLocalizableCatalogAndPreservesCurrentProjectVersion7() throws {
        let projectYmlURL = Self.mobileIOSRoot().appendingPathComponent("project.yml")
        let content = try String(contentsOf: projectYmlURL, encoding: .utf8)
        XCTAssertTrue(
            content.contains("CURRENT_PROJECT_VERSION: \"7\""),
            "project.yml must keep CURRENT_PROJECT_VERSION at 7 for TestFlight build 7"
        )
        let occurrences = content.components(separatedBy: "Resources/Localizable.xcstrings").count - 1
        XCTAssertEqual(
            occurrences,
            4,
            "All 4 iOS app targets in project.yml must bundle Resources/Localizable.xcstrings"
        )
    }

    // MARK: - P1-27: 120Hz Shared GoatImageCache

    func testGoatImageCacheDecodesOffMainThreadDeduplicatesAndBoundsMemory() async throws {
        let png240x120 = try Self.makePNGData(width: 240, height: 120, red: 0.2, green: 0.5, blue: 0.9)
        XCTAssertTrue(GoatImageCache.hasValidImageHeader(in: png240x120))
        XCTAssertEqual(GoatImageCache.imagePixelSize(in: png240x120), CGSize(width: 240, height: 120))
        XCTAssertFalse(GoatImageCache.hasValidImageHeader(in: Data("not-an-image".utf8)))

        let cache = GoatImageCache(countLimit: 2, totalCostLimit: 2 * 1024 * 1024)
        let key = "test-dedup-240x120"

        // Fan out 12 concurrent decodes for the same key and verify single off-main-thread decode.
        let decodedBatch: [GoatCachedImage?] = await withTaskGroup(of: GoatCachedImage?.self) { group in
            for _ in 0..<12 {
                group.addTask {
                    await cache.decode(data: png240x120, key: key, maxPixelDimension: 60)
                }
            }
            var results: [GoatCachedImage?] = []
            for await image in group {
                results.append(image)
            }
            return results
        }

        XCTAssertEqual(decodedBatch.count, 12)
        for image in decodedBatch {
            let unwrapped = try XCTUnwrap(image)
            XCTAssertEqual(unwrapped.pixelSize, CGSize(width: 60, height: 30))
            XCTAssertEqual(unwrapped.aspectRatio ?? 0, 2.0, accuracy: 0.01)
        }
        let statsAfterFanout = cache.stats
        XCTAssertEqual(statsAfterFanout.decodeCount, 1, "Concurrent decodes for the same key must coalesce into 1 decode")
        XCTAssertEqual(statsAfterFanout.decodedOffMainThreadCount, 1, "Image decoding must execute off the main thread")
        XCTAssertGreaterThanOrEqual(statsAfterFanout.inFlightJoinCount + statsAfterFanout.hitCount, 11)

        // Subsequent synchronous L1 hit avoids async decoding altogether.
        let syncHit = try XCTUnwrap(cache.cachedImage(forKey: key))
        XCTAssertEqual(syncHit.pixelSize, CGSize(width: 60, height: 30))
        XCTAssertEqual(cache.stats.decodeCount, 1)

        // Bounded eviction: countLimit=2 must evict when storing 4 distinct images.
        let imgA = try Self.makePNGData(width: 40, height: 40, red: 1, green: 0, blue: 0)
        let imgB = try Self.makePNGData(width: 40, height: 40, red: 0, green: 1, blue: 0)
        let imgC = try Self.makePNGData(width: 40, height: 40, red: 0, green: 0, blue: 1)
        _ = await cache.decode(data: imgA, key: "kA")
        _ = await cache.decode(data: imgB, key: "kB")
        _ = await cache.decode(data: imgC, key: "kC")
        let retainedCount = [key, "kA", "kB", "kC"].compactMap { cache.cachedImage(forKey: $0) }.count
        XCTAssertLessThanOrEqual(retainedCount, 2, "NSCache countLimit must bound retained decoded bitmaps")

        // trimMemory() evicts all cached bitmaps immediately.
        cache.trimMemory()
        XCTAssertEqual(cache.stats.trimCount, 1)
        for probeKey in [key, "kA", "kB", "kC"] {
            XCTAssertNil(cache.cachedImage(forKey: probeKey), "trimMemory() must evict \(probeKey)")
        }
    }

    func testGoatImageCacheLoadsFileURLOffMainThreadAndCachesResult() async throws {
        let png = try Self.makePNGData(width: 80, height: 80, red: 0.1, green: 0.7, blue: 0.4)
        let tempURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("tf5h-cache-\(UUID().uuidString).png")
        try png.write(to: tempURL, options: .atomic)
        defer { try? FileManager.default.removeItem(at: tempURL) }

        let cache = GoatImageCache(countLimit: 16, totalCostLimit: 4 * 1024 * 1024)
        let loadedResult = await cache.load(url: tempURL, maxPixelDimension: 40)
        let loaded = try XCTUnwrap(loadedResult)
        XCTAssertEqual(loaded.pixelSize, CGSize(width: 40, height: 40))
        XCTAssertEqual(cache.stats.decodeCount, 1)
        XCTAssertEqual(cache.stats.decodedOffMainThreadCount, 1)

        // Second call hits L1 cache even after file removal (proving zero disk re-read / re-decode).
        try FileManager.default.removeItem(at: tempURL)
        let cachedResult = await cache.load(url: tempURL, maxPixelDimension: 40)
        let cached = try XCTUnwrap(cachedResult)
        XCTAssertEqual(cached.pixelSize, CGSize(width: 40, height: 40))
        XCTAssertEqual(cache.stats.decodeCount, 1)
    }

    func testSixMigratedViewsEliminateSyncBodyImageDecodingAndRootViewWiresLocaleAndTrimMemory() throws {
        let root = Self.mobileIOSRoot()
        let migratedRelativePaths = [
            "Sources/Features/Media/Studio/MediaStudioTileViews.swift",
            "Sources/Features/Threads/Detail/ThreadMessageAttachmentsView.swift",
            "Sources/Features/Threads/Detail/ThreadMarkdownImageView.swift",
            "Sources/Features/Bots/Tab/BotFaceAvatarView.swift",
            "Sources/Features/Media/Viewer/ImageLightboxView.swift",
            "Sources/Features/PRs/PullRequestsSharedComponents.swift",
        ]
        for relativePath in migratedRelativePaths {
            let source = try String(contentsOf: root.appendingPathComponent(relativePath), encoding: .utf8)
            let codeOnly = source
                .split(separator: "\n", omittingEmptySubsequences: false)
                .filter { !$0.trimmingCharacters(in: .whitespaces).hasPrefix("//") }
                .joined(separator: "\n")
            XCTAssertFalse(codeOnly.contains("UIImage(data:"), "\(relativePath) must not decode UIImage(data:) synchronously")
            XCTAssertFalse(codeOnly.contains("NSImage(data:"), "\(relativePath) must not decode NSImage(data:) synchronously")
            XCTAssertFalse(codeOnly.contains("AsyncImage(url:"), "\(relativePath) must use GoatImageCache instead of uncached AsyncImage")
            XCTAssertTrue(codeOnly.contains("GoatImageCache.shared"), "\(relativePath) must route image loading/decoding through GoatImageCache.shared")
        }

        let appRootSource = try String(
            contentsOf: root.appendingPathComponent("Sources/App/GoatAppRootView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(appRootSource.contains(".environment(\\.locale,"))
        XCTAssertTrue(appRootSource.contains("GoatImageCache.shared.trimMemory()"))
    }

    func testGoatL10nPrefersExactLanguageSubbundleBeforeFallbackSupportedLocale() throws {
        let tempBundleDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("TF5HCustomLproj-\(UUID().uuidString).bundle")
        let itDir = tempBundleDir.appendingPathComponent("it.lproj", isDirectory: true)
        let enDir = tempBundleDir.appendingPathComponent("en.lproj", isDirectory: true)
        try FileManager.default.createDirectory(at: itDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: enDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempBundleDir) }

        try "\"tab_bots\" = \"Bot IT\";\n".write(
            to: itDir.appendingPathComponent("Localizable.strings"),
            atomically: true,
            encoding: .utf8
        )
        try "\"tab_bots\" = \"Bots EN\";\n".write(
            to: enDir.appendingPathComponent("Localizable.strings"),
            atomically: true,
            encoding: .utf8
        )

        let bundle = try XCTUnwrap(Bundle(url: tempBundleDir))
        XCTAssertEqual(GoatL10n.string(.tabBots, locale: Locale(identifier: "it_IT"), bundle: bundle), "Bot IT")
        XCTAssertEqual(GoatL10n.string(.tabBots, locale: Locale(identifier: "en_US"), bundle: bundle), "Bots EN")
    }

    // MARK: - Helpers

    private static func mobileIOSRoot(filePath: StaticString = #filePath) -> URL {
        URL(fileURLWithPath: "\(filePath)")
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // mobile-ios
    }

    private static func makePNGData(width: Int, height: Int, red: CGFloat, green: CGFloat, blue: CGFloat) throws -> Data {
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let context = CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            throw NSError(domain: "LiveTF5Hi18nImageCacheTests", code: 1)
        }
        context.setFillColor(red: red, green: green, blue: blue, alpha: 1.0)
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        guard let cgImage = context.makeImage() else {
            throw NSError(domain: "LiveTF5Hi18nImageCacheTests", code: 2)
        }
        let mutableData = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(mutableData, "public.png" as CFString, 1, nil) else {
            throw NSError(domain: "LiveTF5Hi18nImageCacheTests", code: 3)
        }
        CGImageDestinationAddImage(destination, cgImage, nil)
        guard CGImageDestinationFinalize(destination) else {
            throw NSError(domain: "LiveTF5Hi18nImageCacheTests", code: 4)
        }
        return mutableData as Data
    }
}
