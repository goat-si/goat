#if os(iOS)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// The iPad workspace in Light and Dark, landscape and portrait, with the app's own pages. A window that switches its
/// appearance while it is open looks like one that was opened in it. GOAT_SNAPSHOT_DIR also writes the pictures.
@MainActor
final class Build33PadAppearanceTests: XCTestCase {
    /// Resolves the palette as GoatAppRootView does, from the appearance of the window.
    private struct Root: View {
        @Environment(\.colorScheme) private var scheme
        let workspace: WorkspaceViewModel

        var body: some View {
            let palette = GoatColorPalette.resolved(for: scheme)
            WorkspaceShellView(viewModel: workspace)
                .environment(\.goatPalette, palette)
                .environment(\.locale, Locale(identifier: "en"))
                .tint(palette.focus.color)
        }
    }

    private enum Screen: String, CaseIterable {
        case bots, threads, inbox, library, settings, environments, appearance, thread

        @MainActor func open(in workspace: WorkspaceViewModel) {
            let navigator = workspace.navigator
            switch self {
            case .bots: navigator.selectTab(.bots)
            case .threads: navigator.selectTab(.threads)
            case .inbox: navigator.selectTab(.inbox)
            case .library: navigator.selectTab(.library)
            case .settings: navigator.selectSettingsTab()
            case .environments:
                navigator.selectSettingsTab()
                openSettingsPage(.settingsEnvironments, navigator)
            case .appearance:
                navigator.selectSettingsTab()
                openSettingsPage(.settingsAppearance, navigator)
            case .thread:
                navigator.selectTab(.threads)
                // A plain thread: a bot's own conversation would open the bot.
                workspace.openThread(id: "thr-keychain", machineID: "mac-studio")
                XCTAssertEqual(navigator.path.map(\.name), [.thread])
            }
        }

        @MainActor private func openSettingsPage(_ name: GoatRouteName, _ navigator: GoatNavigator) {
            guard let route = GoatRoute.settingsPageRoute(name) else { return XCTFail("\(name) is no Settings page") }
            XCTAssertTrue(navigator.navigate(route), "\(name) opens")
        }
    }

    private static let landscape = CGSize(width: 1194, height: 834)
    private static let portrait = CGSize(width: 834, height: 1194)
    private static let slideOver = CGSize(width: 375, height: 834)

    private var windows: [UIWindow] = []

    override func setUp() async throws {
        guard UIDevice.current.userInterfaceIdiom == .pad else { throw XCTSkip("iPad only") }
    }

    override func tearDown() async throws {
        for window in windows {
            window.rootViewController = nil
            window.isHidden = true
        }
        windows = []
    }

    // MARK: - Light and Dark

    func testLandscapeScreensFollowASwitchOfAppearance() async throws {
        for screen in Screen.allCases { try await expectSwitches(screen, size: Self.landscape, "landscape") }
    }

    func testPortraitScreensFollowASwitchOfAppearance() async throws {
        for screen in Screen.allCases { try await expectSwitches(screen, size: Self.portrait, "portrait") }
    }

    func testTheNarrowWindowFollowsASwitchOfAppearance() async throws {
        for screen in [Screen.threads, .settings, .environments] { try await expectSwitches(screen, size: Self.slideOver, "narrow") }
    }

    /// The appearance changes while the window is narrow, and the columns that come back are drawn in the new one.
    func testAppearanceChangedInTheNarrowWindowReachesTheColumns() async throws {
        let (window, workspace) = await open(.environments, size: Self.landscape, style: .light)
        await resize(window, to: Self.slideOver, workspace)
        window.overrideUserInterfaceStyle = .dark
        await settle(window)
        await resize(window, to: Self.landscape, workspace)
        try expect(picture(window), looksLike: .dark, "back in two columns")
    }

    // MARK: - Layout

    /// Every tab can be seen and touched, inside the window and beside the others.
    func testEveryTabFitsInEachWindow() async throws {
        for size in [Self.landscape, Self.portrait, Self.slideOver] {
            let (window, _) = await open(.threads, size: size, style: .dark)
            var frames: [CGRect] = []
            for title in ["Bots", "Threads", "Inbox", "Library", "Settings"] {
                let tab = HostedScreen.elements(in: window).first {
                    let label = $0.accessibilityLabel ?? ""
                    return $0.accessibilityTraits.contains(.button) && (label == title || label.hasPrefix(title + ", "))
                        && $0.accessibilityFrame.midY > size.height - 120
                }
                let frame = try XCTUnwrap(tab, "\(title) at \(size)").accessibilityFrame
                XCTAssertTrue(CGRect(origin: .zero, size: size).insetBy(dx: -0.5, dy: -0.5).contains(frame), "\(title) at \(size): \(frame)")
                XCTAssertGreaterThanOrEqual(frame.height, 43.5, "\(title) at \(size)")
                XCTAssertFalse(frames.contains { $0.insetBy(dx: 1, dy: 1).intersects(frame) }, "\(title) lies on another tab at \(size)")
                frames.append(frame)
            }
        }
    }

    /// In the list column of a portrait iPad a value beside its title was cut to "Syst…". It takes a line of its own there.
    func testASettingsValueWithoutRoomBesideItsTitleGetsItsOwnLine() {
        func height(_ value: String?, width: CGFloat) -> CGFloat {
            let row = SettingsHubRow(
                id: "language", symbol: "globe", title: "Language", value: value, request: SettingsRouteRequest(.settingsLanguage)
            )
            return UIHostingController(rootView: SettingsHubRowButton(row: row) {})
                .sizeThatFits(in: CGSize(width: width, height: .greatestFiniteMagnitude)).height
        }
        XCTAssertEqual(height("System default", width: 360), height(nil, width: 360), accuracy: 1, "both fit on one line")
        XCTAssertGreaterThan(height("System default", width: 190), height(nil, width: 190) + 10, "the value moves below")
    }

    /// "Übersprungen" beside the words of a setup step left them so narrow that each took three or four letters a line.
    func testASetupStepKeepsItsWordsWholeInThePortraitList() {
        func height(_ status: SettingsChecklistStatus, _ language: String, width: CGFloat) -> CGFloat {
            let item = SettingsChecklistItem(step: .notifications, status: status, request: SettingsRouteRequest(.settingsNotifications))
            let row = SettingsChecklistStepRow(item: item, opens: true).environment(\.locale, Locale(identifier: language))
            return UIHostingController(rootView: row).sizeThatFits(in: CGSize(width: width, height: .greatestFiniteMagnitude)).height
        }
        for language in ["en", "de", "ru", "fr", "es", "pt-BR"] {
            // The rows of the list in portrait and in landscape.
            let portrait = height(.skipped, language, width: 216), landscape = height(.skipped, language, width: 316)
            XCTAssertLessThan(portrait, landscape * 2, "\(language): \(portrait) against \(landscape)")
        }
    }

    // MARK: - Checks

    private func expectSwitches(_ screen: Screen, size: CGSize, _ name: String) async throws {
        let (window, _) = await open(screen, size: size, style: .light)
        let light = picture(window)
        try expect(light, looksLike: .light, "\(screen) \(name)")
        window.overrideUserInterfaceStyle = .dark
        await settle(window)
        let dark = picture(window)
        try expect(dark, looksLike: .dark, "\(screen) \(name)")
        window.overrideUserInterfaceStyle = .light
        await settle(window)
        let again = picture(window)

        let (fresh, _) = await open(screen, size: size, style: .dark)
        let freshDark = picture(fresh)
        try write(light, "\(screen)-\(name)-light")
        try write(dark, "\(screen)-\(name)-dark")
        XCTAssertLessThan(try difference(dark, freshDark), 0.01, "\(screen) \(name): switched to Dark, against a window opened in Dark")
        XCTAssertLessThan(try difference(again, light), 0.01, "\(screen) \(name): switched back to Light")
        for window in windows {
            window.rootViewController = nil
            window.isHidden = true
        }
        windows = []
    }

    /// Most of a Dark screen is dark and most of a Light one is light, in both columns.
    private func expect(_ image: UIImage, looksLike style: UIUserInterfaceStyle, _ name: String) throws {
        let cells = try brightness(image)
        // A picture of nothing is one color, and black would pass for Dark.
        XCTAssertGreaterThan((cells.max() ?? 0) - (cells.min() ?? 0), 0.4, "\(name) shows something")
        let wrong = cells.filter { style == .dark ? $0 > 0.6 : $0 < 0.4 }.count
        XCTAssertLessThan(Double(wrong) / Double(cells.count), 0.12, "\(name) in \(style == .dark ? "Dark" : "Light")")
    }

    /// The share of the picture that differs clearly. Moving faces and a cursor stay below the limit of the callers.
    private func difference(_ one: UIImage, _ other: UIImage) throws -> Double {
        let a = try brightness(one), b = try brightness(other)
        XCTAssertEqual(a.count, b.count)
        return Double(zip(a, b).filter { abs($0 - $1) > 0.15 }.count) / Double(max(1, a.count))
    }

    /// The picture as a grid of about 4 points a cell.
    private func brightness(_ image: UIImage) throws -> [Double] {
        let width = Int(image.size.width / 4), height = Int(image.size.height / 4)
        var bytes = [UInt8](repeating: 0, count: width * height)
        let context = try XCTUnwrap(CGContext(
            data: &bytes, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width,
            space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue
        ))
        context.interpolationQuality = .medium
        context.draw(try XCTUnwrap(image.cgImage), in: CGRect(x: 0, y: 0, width: width, height: height))
        return bytes.map { Double($0) / 255 }
    }

    // MARK: - Window

    private func open(_ screen: Screen, size: CGSize, style: UIUserInterfaceStyle) async -> (UIWindow, WorkspaceViewModel) {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
        let suite = "Build33PadAppearanceTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let workspace = WorkspaceViewModel(
            client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator,
            fleetUI: FleetUIStore(defaults: UserDefaults(suiteName: suite)!)
        )
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        await workspace.refresh()
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
        window.frame = CGRect(origin: .zero, size: size)
        window.traitOverrides.horizontalSizeClass = size.width < 500 ? .compact : .regular
        window.overrideUserInterfaceStyle = style
        window.rootViewController = UIHostingController(rootView: Root(workspace: workspace))
        window.makeKeyAndVisible()
        windows.append(window)
        await settle(window)
        screen.open(in: workspace)
        await settle(window, seconds: 1.5)
        return (window, workspace)
    }

    private func resize(_ window: UIWindow, to size: CGSize, _ workspace: WorkspaceViewModel) async {
        window.traitOverrides.horizontalSizeClass = size.width < 500 ? .compact : .regular
        window.frame = CGRect(origin: .zero, size: size)
        await settle(window, seconds: 1.5)
        XCTAssertEqual(workspace.navigator.usesColumns, size.width > 500)
    }

    /// The columns and glass move for a moment after a change, with nothing that tells when they are done.
    private func settle(_ window: UIWindow, seconds: Double = 0.8) async {
        // discipline-allow: test-fixed-sleep UIKit animates the change without an end to wait for
        try? await Task.sleep(for: .seconds(seconds))
        window.layoutIfNeeded()
    }

    private func picture(_ window: UIWindow) -> UIImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        // The tests have no app and so no render server, and drawHierarchy would be black. Without one, glass is missing, and
        // parts the system blends (bar buttons, separators in the sidebar) come out white in Light and Dark.
        return UIGraphicsImageRenderer(size: window.bounds.size, format: format).image { window.layer.render(in: $0.cgContext) }
    }

    private func write(_ image: UIImage, _ name: String) throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else { return }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try image.pngData()?.write(to: directory.appendingPathComponent("b33-pad-\(name).png"))
    }
}
#endif
