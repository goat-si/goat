import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Build 32: with one line a composer shows the provider's mark alone, and with several lines the model and its effort beside it.
/// The provider and the account are never written there. The tests change one word at a time and compare the pictures.
@MainActor
final class Build32ComposerModelNameTests: XCTestCase {
    /// The words behind the model button. Two accounts, so an account's name would be written if anything wrote it.
    struct Words {
        var model = "Gemini Neon"
        var effort = ReasoningEffortLevel.high
        var account = "Antigravity"
        var accent = "#DB2777"

        var configuration: ComposerConfiguration {
            ComposerConfiguration(modelID: "neon", modelLabel: model, providerInstanceID: "antigravity-2", effort: effort)
        }

        var models: [ComposerModelOption] {
            [
                ComposerModelOption(id: "neon", displayName: model, providerLabel: account, providerInstanceID: "antigravity-2",
                                    providerDriver: "antigravity", providerAccentColor: accent),
                ComposerModelOption(id: "neon", displayName: model, providerLabel: "Home", providerInstanceID: "antigravity",
                                    providerDriver: "antigravity"),
            ]
        }

        var phrase: ComposerRailPhrase {
            ComposerRailPhrase(config: configuration, supportsEffort: true, providerLabel: account, model: models[0], models: models)
        }
    }

    enum Composer: String, CaseIterable { case thread, bot, newTask }

    static let oneLine = "Hello"
    static let twoLines = "Hello\nthere"

    static func view(_ composer: Composer, text: String, words: Words = Words()) async throws -> AnyView {
        switch composer {
        case .thread:
            let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: PreviewGoatCoreClient())
            await model.load()
            guard case .loaded(let detail) = model.loadState else { throw CocoaError(.coderValueNotFound) }
            model.loadState = .loaded(ThreadDetailSnapshot(
                summary: detail.summary, messages: [], activeModelLabel: words.model, composerConfig: words.configuration,
                availableModels: words.models, attachmentCapabilities: detail.attachmentCapabilities
            ))
            model.composerConfig = words.configuration
            model.draftText = text
            return AnyView(ThreadComposerBarView(viewModel: model) {})
        case .bot:
            let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
            model.activeModelState = GoatBotModelState(
                providerID: "antigravity-2", configuration: words.configuration, availableModels: words.models, canChange: true
            )
            model.composerText = text
            model.cancelAllTasks()
            return AnyView(GoatBotComposerBar(viewModel: model, staticLayout: false))
        case .newTask:
            let client = PreviewGoatCoreClient()
            var context = client.newTaskContext
            context.supportsAttachmentImport = true
            context.modelsByEnvironment["mac-studio"] = NewTaskEnvironmentModels(models: words.models)
            client.newTaskContext = context
            let file = FileManager.default.temporaryDirectory.appendingPathComponent("b32-l7-\(UUID().uuidString)/drafts.json")
            let flow = NewTaskFlowStore(client: client, store: NewTaskDraftStore(fileURL: file, scheduler: { _, _ in }))
            await flow.loadContext()
            let draft = flow.activate(GoatThreadDraft(requestId: "b32-l7", environmentId: "mac-studio", projectId: "proj-goat"))
            let model = NewTaskDraftViewModel(draftId: draft, flow: flow, onOpenThread: { _ in })
            model.configuration = words.configuration
            model.text = text
            return AnyView(NewTaskDraftComposer(viewModel: model) { _ in }.padding(.horizontal, ComposerCapsuleStyle.horizontalScreenInset))
        }
    }

    private func picture(_ composer: Composer, _ text: String, _ words: Words = Words()) async throws -> Data {
        try Self.picture(await Self.view(composer, text: text, words: words))
    }

    /// A picture that does not repeat itself proves nothing.
    private func assertSteady(_ composer: Composer, _ text: String, _ picture: Data) async throws {
        let again = try await self.picture(composer, text)
        XCTAssertEqual(picture, again, "\(composer): two pictures of the same composer differ")
    }

    func testWithOneLineEveryComposerShowsOnlyTheMark() async throws {
        for composer in Composer.allCases {
            let plain = try await picture(composer, Self.oneLine)
            try await assertSteady(composer, Self.oneLine, plain)
            let otherModel = try await picture(composer, Self.oneLine, Words(model: "Gemini Flash"))
            XCTAssertEqual(plain, otherModel, "\(composer): the model is written")
            let otherEffort = try await picture(composer, Self.oneLine, Words(effort: .low))
            XCTAssertEqual(plain, otherEffort, "\(composer): the effort is written")
            let otherAccount = try await picture(composer, Self.oneLine, Words(account: "Company"))
            XCTAssertEqual(plain, otherAccount, "\(composer): the account is written")
            let otherDot = try await picture(composer, Self.oneLine, Words(accent: "#16A34A"))
            XCTAssertNotEqual(plain, otherDot, "\(composer): the account's colour is missing")
        }
    }

    func testWithTwoLinesEveryComposerWritesTheModelAndTheEffort() async throws {
        for composer in Composer.allCases {
            let plain = try await picture(composer, Self.twoLines)
            try await assertSteady(composer, Self.twoLines, plain)
            let otherModel = try await picture(composer, Self.twoLines, Words(model: "Gemini Flash"))
            XCTAssertNotEqual(plain, otherModel, "\(composer): the model is missing")
            let otherEffort = try await picture(composer, Self.twoLines, Words(effort: .low))
            XCTAssertNotEqual(plain, otherEffort, "\(composer): the effort is missing")
            let otherAccount = try await picture(composer, Self.twoLines, Words(account: "Company"))
            XCTAssertEqual(plain, otherAccount, "\(composer): the provider or the account is written")
            let otherDot = try await picture(composer, Self.twoLines, Words(accent: "#16A34A"))
            XCTAssertNotEqual(plain, otherDot, "\(composer): the account's colour is missing")
        }
    }

    func testTheButtonIsAMarkAtOneLineAndNamesTheModelAtSeveral() {
        func parts(_ phrase: ComposerRailPhrase?, _ isExpanded: Bool) -> [ComposerRailPart] { ComposerRailPhraseView.parts(of: phrase, isExpanded: isExpanded) }
        let phrase = Words().phrase
        XCTAssertEqual(phrase.accountName, "Antigravity")
        XCTAssertEqual(parts(phrase, false), [.provider, .chevron])
        XCTAssertEqual(parts(phrase, true), [.provider, .model("Gemini Neon"), .effort("High"), .chevron])

        let descriptors: [ProviderOptionDescriptor] = [
            .boolean(id: "fastMode", label: "Fast Mode", currentValue: false),
            .boolean(id: "persistenceMode", label: "Persistence", currentValue: false),
        ]
        func options(_ on: [String], effort: Bool = true) -> ComposerRailPhrase {
            var configuration = Words().configuration
            configuration.optionSelections = on.map { ProviderOptionSelection(id: $0, value: .bool(true)) }
            return ComposerRailPhrase(config: configuration, descriptors: descriptors, supportsEffort: effort, providerLabel: "Codex")
        }
        XCTAssertEqual(parts(options(["fastMode"]), true), [.provider, .model("Gemini Neon"), .speed(1), .effort("High"), .chevron])
        XCTAssertEqual(parts(options(["persistenceMode"]), true), [.provider, .model("Gemini Neon"), .infinity, .chevron])
        XCTAssertEqual(parts(options(["fastMode", "persistenceMode"]), false), [.provider, .chevron])
        XCTAssertEqual(parts(options([], effort: false), true), [.provider, .model("Gemini Neon"), .chevron])

        // Before the computer has said which model it is.
        XCTAssertEqual(parts(nil, true), [.provider, .chevron])
        XCTAssertEqual(parts(Words(model: " ").phrase, true), [.provider, .chevron])
    }

    /// The row cannot grow, so the button stops growing before the effort takes the room of the model.
    func testTheButtonStopsGrowingWithTheText() throws {
        func button(_ size: DynamicTypeSize) throws -> Data {
            try Self.picture(ComposerRailPhraseView(phrase: Words().phrase, isExpanded: true).environment(\.dynamicTypeSize, size))
        }
        XCTAssertEqual(try button(.xxxLarge), try button(.accessibility5))
        #if canImport(UIKit)
        XCTAssertNotEqual(try button(.large), try button(.xxxLarge), "it does grow up to there")
        #endif
    }

    /// What is not written is still read out.
    func testVoiceOverReadsTheProviderTheAccountTheModelAndTheEffort() {
        XCTAssertEqual(Words(account: "work").phrase.accessibilityLabel, "Model Gemini Neon, Antigravity · work, effort High")
        let alone = ComposerRailPhrase(config: Words().configuration, supportsEffort: true, providerLabel: "Codex")
        XCTAssertTrue(alone.accessibilityLabel.contains("Codex"))
    }

    /// Opt-in pictures of the three composers in both palettes. Set GOAT_SNAPSHOT_DIR to write them.
    func testWriteComposerPictures() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write the pictures")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let shots = [
            ("one-line", Self.oneLine, Words()), ("two-lines", Self.twoLines, Words()),
            ("long-name", Self.twoLines, Words(model: "Gemini 4 Neon Experimental Preview With Thinking")),
        ]
        for composer in Composer.allCases {
            for (name, text, words) in shots {
                for scheme in [ColorScheme.light, .dark] {
                    let data = try Self.picture(await Self.view(composer, text: text, words: words), scheme: scheme)
                    try data.write(to: directory.appendingPathComponent("b32-\(composer.rawValue)-\(name)-\(scheme == .dark ? "dark" : "light").png"))
                }
            }
        }
    }

    /// Draws until four pictures in a row are the same, for up to 10 s.
    private static func still(_ draw: () throws -> Data) throws -> Data {
        let deadline = Date(timeIntervalSinceNow: 10)
        var last = Data(), same = 0
        while same < 3, Date() < deadline {
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
            let next = try draw()
            same = next == last ? same + 1 : 0
            last = next
        }
        guard same == 3 else { throw NeverStill() }
        return last
    }

    private struct NeverStill: Error {}

    static func picture(_ view: some View, height: CGFloat = 180, scheme: ColorScheme = .light) throws -> Data {
        // The colours of the running app, not those of the plain light and dark palettes.
        let palette = SettingsPreferenceDocument().rootPalette(host: nil, scheme: scheme), size = CGSize(width: 402, height: height)
        let root = view.frame(width: size.width, height: size.height, alignment: .bottom).background(palette.screen.color)
            .environment(\.goatPalette, palette).environment(\.colorScheme, scheme).environment(\.locale, Locale(identifier: "en"))
        #if canImport(UIKit)
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let host = UIHostingController(rootView: root)
        host.safeAreaRegions = []
        window.rootViewController = host
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        return try still {
            host.view.layoutIfNeeded()
            return try XCTUnwrap(UIGraphicsImageRenderer(size: size, format: format).image { window.layer.render(in: $0.cgContext) }.pngData())
        }
        #elseif canImport(AppKit)
        let host = NSHostingView(rootView: root)
        host.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        host.frame = CGRect(origin: .zero, size: size)
        let window = NSWindow(contentRect: host.frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        defer { window.close() }
        return try still {
            host.layoutSubtreeIfNeeded()
            let bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
            host.cacheDisplay(in: host.bounds, to: bitmap)
            return try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        }
        #endif
    }
}
