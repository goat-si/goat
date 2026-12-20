import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class LiveWaveWireIOS4Tests: XCTestCase {
    private static var sourcesRootURL: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
            .appendingPathComponent("Sources")
    }

    private func readSource(_ relativePath: String) throws -> String {
        let url = Self.sourcesRootURL.appendingPathComponent(relativePath)
        return try String(contentsOf: url, encoding: .utf8)
    }

    // MARK: - 1. RS-8 Theme Palettes Wiring & 12-Palette WCAG AA Parity

    func testRS8ThemePaletteBridgeResolvesAllTwelvePalettesAndNormalizesLegacySuffixes() throws {
        // Legacy -light / -dark suffixes matching Rust normalize_mobile_theme_id
        XCTAssertEqual(GoatThemePaletteID.normalize("goat-code-light"), .stock)
        XCTAssertEqual(GoatThemePaletteID.normalize("goat-code-dark"), .stock)
        XCTAssertEqual(GoatThemePaletteID.normalize("goat-chat-light"), .goatChat)
        XCTAssertEqual(GoatThemePaletteID.normalize("goat-chat-dark"), .goatChat)
        XCTAssertEqual(GoatThemePaletteID.normalize("grove-light"), .grove)
        XCTAssertEqual(GoatThemePaletteID.normalize("grove-dark"), .grove)
        XCTAssertEqual(GoatThemePaletteID.normalize("ocean-light"), .ocean)
        XCTAssertEqual(GoatThemePaletteID.normalize("ocean-dark"), .ocean)
        XCTAssertEqual(GoatThemePaletteID.normalize("ember-light"), .ember)
        XCTAssertEqual(GoatThemePaletteID.normalize("ember-dark"), .ember)
        XCTAssertEqual(GoatThemePaletteID.normalize("iris-light"), .iris)
        XCTAssertEqual(GoatThemePaletteID.normalize("iris-dark"), .iris)

        // All 12 palettes via canonical bridge mapping
        let allResolved = GoatThemePaletteBridge.allPalettes()
        XCTAssertEqual(allResolved.count, 12)

        for theme in GoatThemePaletteID.allCases {
            for isDark in [false, true] {
                let tokens = GoatThemePaletteBridge.resolveTokens(themeID: theme.rawValue, isDark: isDark)
                XCTAssertEqual(tokens.id, theme.rawValue)
                XCTAssertEqual(tokens.isDark, isDark)
                let palette = GoatThemePaletteBridge.colorPalette(from: tokens)
                let expected = isDark ? theme.darkPalette : theme.lightPalette
                XCTAssertEqual(palette, expected)
                XCTAssertGreaterThanOrEqual(
                    palette.foreground.contrastRatio(against: palette.screen),
                    4.5,
                    "\(theme.rawValue) isDark=\(isDark) foreground/screen must pass WCAG AA"
                )
                XCTAssertGreaterThanOrEqual(
                    palette.foregroundMuted.contrastRatio(against: palette.card),
                    4.5,
                    "\(theme.rawValue) isDark=\(isDark) muted/card must pass WCAG AA"
                )
            }
        }

        // Source contract: GoatThemePalettes.swift wires to GoatClientCore.resolveMobileThemePalette
        let source = try readSource("DesignSystem/GoatThemePalettes.swift")
        XCTAssertTrue(source.contains("#if canImport(GoatClientCore)"))
        XCTAssertTrue(source.contains("GoatClientCore.resolveMobileThemePalette("))
        XCTAssertTrue(source.contains("GoatClientCore.normalizeMobileThemeId("))
    }

    // MARK: - 2. RS-8 Bot Face Derivation (FNV-1a Parity with Rust derive_bot_face)

    func testRS8BotFaceContractMatchesRustFNV1aGoldenVectors() throws {
        // Exact Rust test vector from mobile_ui_contracts_ffi.rs: bot-1 -> drop / dusk / #7259D6
        let bot1 = BotFaceContractBridge.deriveBotFace(botID: "bot-1")
        XCTAssertEqual(bot1.shapeID, "drop")
        XCTAssertEqual(bot1.shapeIndex, 8)
        XCTAssertEqual(bot1.paletteID, "dusk")
        XCTAssertEqual(bot1.colorHex, "#7259D6")
        XCTAssertEqual(bot1.accentForegroundHex, "#FFFFFF")

        // Deterministic across repeated calls and NewBotSheetModel / BotFaceAvatarView / SettingsBotFace
        let derivedAgain = BotFaceContractBridge.deriveBotFace(botID: "bot-1")
        XCTAssertEqual(bot1, derivedAgain)

        let avatarFallback = BotFaceResolvedPresentation.resolveFallback(
            face: nil,
            botID: "env-1::bot-1",
            isMain: false
        )
        if case .preset(let preset, let colorHex) = avatarFallback {
            XCTAssertEqual(preset.id, "drop")
            XCTAssertEqual(colorHex, "#7259D6")
        } else {
            XCTFail("Expected preset fallback for bot-1, got \(avatarFallback)")
        }

        // Verify exact source wiring under #if canImport(GoatClientCore)
        let avatarSource = try readSource("Features/Bots/Tab/BotFaceAvatarView.swift")
        XCTAssertTrue(avatarSource.contains("GoatClientCore.deriveBotFace(botId:"))
        XCTAssertTrue(avatarSource.contains("GoatClientCore.validateBotAvatarPath(path:"))
        XCTAssertTrue(avatarSource.contains("GoatClientCore.isValidBotAvatarPath(path:"))

        let newBotSource = try readSource("Features/Bots/Tab/NewBotSheetModel.swift")
        XCTAssertTrue(newBotSource.contains("BotFaceContractBridge.deriveBotFace("))
        XCTAssertFalse(newBotSource.contains("BotFacePresets.face("))

        let settingsBotFaceSource = try readSource("Features/Settings/Bot/SettingsBotFace.swift")
        XCTAssertTrue(settingsBotFaceSource.contains("BotFaceContractBridge") || settingsBotFaceSource.contains("BotFaceResolvedPresentation"))
    }

    @MainActor
    func testRS8NewBotSheetModelUsesContractBridgeForInitAndShuffle() {
        let model = NewBotSheetModel(
            openedOnMachineID: "m1",
            machineName: "Mac",
            onlineMachines: [.init(id: "m1", name: "Mac")],
            takenNames: [],
            seed: "bot-1"
        )
        XCTAssertEqual(model.shapeIndex, 8)
        XCTAssertEqual(model.preset.id, "drop")
        XCTAssertEqual(model.colorHex, "#7259D6")

        model.shuffle(seed: "shuffle-seed-42")
        let expected = BotFaceContractBridge.deriveBotFace(botID: "shuffle-seed-42")
        XCTAssertEqual(model.shapeIndex, expected.shapeIndex)
        XCTAssertEqual(model.colorHex, expected.colorHex)
    }

    // MARK: - 3. RS-8 Bot Avatar Path Validator Parity

    func testRS8BotAvatarPathValidatorMatchesRustSecurityContract() throws {
        // Valid host-relative avatar paths
        XCTAssertEqual(
            BotFaceContractBridge.validateHostAvatarPath("/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png"),
            "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png"
        )
        XCTAssertEqual(
            BotFaceContractBridge.validateHostAvatarPath("  /api/media-gen/file/render.webp?thumb=1&machine=node_1  "),
            "/api/media-gen/file/render.webp?thumb=1&machine=node_1"
        )
        XCTAssertTrue(BotFaceContractBridge.isValidHostAvatarPath("/api/bots/avatars/hero.JPG"))

        // Rejected dangerous/malformed paths matching crates/goat2-client-core/src/mobile_ui_contracts.rs
        let rejected = [
            "",
            "   ",
            "https://evil.test/api/bots/avatars/a.png",
            "/api/bots/avatars/../secret.png",
            "/api/bots/avatars//evil.png",
            "/api/bots/avatars/foo\\bar.png",
            "/api/bots/avatars/a.png#frag",
            "/api/bots/avatars/a.svg",
            "/api/bots/avatars/no-ext",
            "/api/media-gen/capabilities",
            "/api/media-gen/file/a.png?x=%2e%2e",
            "/api/media-gen/file/a.png?x=%2f",
            "/api/media-gen/file/a.png?x=%00",
            "/api/media-gen/file/a.png?x=1?2",
            "/api/media-gen/file/a.png?=",
            "/api/media-gen/file/.hidden.png",
            "/api/bots/avatars/" + String(repeating: "a", count: 2050) + ".png",
        ]
        for bad in rejected {
            XCTAssertNil(BotFaceContractBridge.validateHostAvatarPath(bad), "Must reject bad avatar path: \(bad)")
            XCTAssertFalse(BotFaceContractBridge.isValidHostAvatarPath(bad), "isValidHostAvatarPath must reject: \(bad)")
        }

        // LiveGoatCoreClient.isValidBotAvatarPath keeps strict av_<32hex>.ext check on top of Rust validator
        XCTAssertTrue(LiveGoatCoreClient.isValidBotAvatarPath("/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png"))
        XCTAssertFalse(LiveGoatCoreClient.isValidBotAvatarPath("/api/bots/avatars/not-valid.png"))
        XCTAssertFalse(LiveGoatCoreClient.isValidBotAvatarPath("/api/bots/avatars/../av_0123456789abcdef0123456789abcdef.png"))

        let profilesSource = try readSource("Features/Bots/LiveGoatCoreClient+BotSettingsProfiles.swift")
        XCTAssertTrue(profilesSource.contains("BotFaceContractBridge.validateHostAvatarPath("))
        XCTAssertTrue(profilesSource.contains("BotFaceContractBridge.deriveBotFace("))
    }

    // MARK: - 4. RS-7 Rich Markdown AST Bridge & Streaming Session Adapter

    func testRS7RichMarkdownASTConversionPreservesCJKTablesMathDetailsAndBlocksDangerousLinks() throws {
        // Construct a realistic Rust FfiRichMarkdownDocument DTO covering every node & inline run kind
        let paraText = RustRichMarkdownTextDTO(
            text: "하느냐?가 x^2 + y^2 goat-thread xss",
            runs: [
                .init(kind: .text, style: RustRichMarkdownStyle.strong, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 0, byteEnd: 10),
                .init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 10, byteEnd: 14),
                .init(kind: .inlineMath, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: 0, byteStart: 14, byteEnd: 23),
                .init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 23, byteEnd: 24),
                .init(kind: .text, style: 0, linkIndex: 0, imageIndex: nil, mathIndex: nil, byteStart: 24, byteEnd: 35),
                .init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 35, byteEnd: 36),
                .init(kind: .text, style: 0, linkIndex: 1, imageIndex: nil, mathIndex: nil, byteStart: 36, byteEnd: 39),
            ],
            links: [
                .init(href: "goat-thread://v1/thr_cjk", target: .thread(threadID: "thr_cjk")),
                .init(href: "javascript:alert(1)", target: .blocked(isDangerous: true)),
            ],
            mathRanges: [
                .init(displayMode: false, tex: "x^2 + y^2"),
            ]
        )

        let doc = RustRichMarkdownDocumentDTO(blocks: [
            .init(id: 1, nodes: [
                .init(parent: nil, depth: 0, kind: .paragraph(text: paraText)),
            ]),
            .init(id: 2, nodes: [
                .init(parent: nil, depth: 0, kind: .table(
                    alignments: [.leading, .center, .trailing],
                    header: [
                        .init(text: "항목", runs: [.init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 0, byteEnd: 6)], links: [], mathRanges: []),
                        .init(text: "타입", runs: [.init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 0, byteEnd: 6)], links: [], mathRanges: []),
                        .init(text: "점수", runs: [.init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 0, byteEnd: 6)], links: [], mathRanges: []),
                    ],
                    rows: [[
                        .init(text: "한국어", runs: [.init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 0, byteEnd: 9)], links: [], mathRanges: []),
                        .init(text: "a | b", runs: [.init(kind: .code, style: RustRichMarkdownStyle.code, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 0, byteEnd: 5)], links: [], mathRanges: []),
                        .init(text: "100", runs: [.init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 0, byteEnd: 3)], links: [], mathRanges: []),
                    ]]
                )),
            ]),
            .init(id: 3, nodes: [
                .init(parent: nil, depth: 0, kind: .details(summary: "상세 로그", open: true)),
                .init(parent: 0, depth: 1, kind: .mathBlock(tex: "E = mc^2")),
            ]),
            .init(id: 4, nodes: [
                .init(parent: nil, depth: 0, kind: .codeBlock(language: "swift", code: "let x = 1", fenceClosed: false)),
            ]),
        ])

        let projected = RustRichMarkdownBridge.project(document: doc, preserveSoftBreaks: true)
        XCTAssertEqual(projected.blocks.count, 4)
        XCTAssertTrue(projected.trailingFenceOpen, "Unclosed last codeBlock must set trailingFenceOpen == true")

        // Verify paragraph inline spans: bold CJK, inline math, thread reference, and inert blocked link
        let spans = projected.inlineSpansByBlockID[1] ?? []
        XCTAssertTrue(spans.contains(.bold("하느냐?")))
        XCTAssertTrue(spans.contains(.inlineMath("x^2 + y^2")))
        XCTAssertTrue(spans.contains(.threadReference(label: "goat-thread", urlString: "goat-thread://v1/thr_cjk")))
        XCTAssertFalse(
            spans.contains { if case .link(_, let u) = $0 { return u.contains("javascript:") } else { return false } },
            "Blocked javascript: links MUST remain inert text"
        )

        // Verify table alignments and cell spans
        XCTAssertEqual(projected.tableAlignmentsByBlockID[2], [.leading, .center, .trailing])
        if case .table(_, let headers, let rows) = projected.blocks[1] {
            XCTAssertEqual(headers, ["항목", "타입", "점수"])
            XCTAssertEqual(rows.count, 1)
        } else {
            XCTFail("Expected .table block at index 1")
        }

        // Verify details block carries child blocks
        if case .details(let detailsID, let summary, _, let open) = projected.blocks[2] {
            XCTAssertEqual(summary, "상세 로그")
            XCTAssertTrue(open)
            let children = projected.detailsChildBlocksByBlockID[detailsID] ?? []
            XCTAssertEqual(children.count, 1)
            if case .mathBlock(_, let tex) = children[0] {
                XCTAssertEqual(tex, "E = mc^2")
            } else {
                XCTFail("Expected nested mathBlock child inside details")
            }
        } else {
            XCTFail("Expected .details block at index 2")
        }

        // Verify soft break vs hard break mode on Rust inline converter
        let breakText = RustRichMarkdownTextDTO(
            text: "one\ntwo\nthree",
            runs: [
                .init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 0, byteEnd: 3),
                .init(kind: .softBreak, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 3, byteEnd: 4),
                .init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 4, byteEnd: 7),
                .init(kind: .hardBreak, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 7, byteEnd: 8),
                .init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 8, byteEnd: 13),
            ],
            links: [],
            mathRanges: []
        )
        XCTAssertEqual(
            RustRichMarkdownBridge.convertInlineText(breakText, preserveSoftBreaks: false),
            [.text("one two\nthree")]
        )
        XCTAssertEqual(
            RustRichMarkdownBridge.convertInlineText(breakText, preserveSoftBreaks: true),
            [.text("one\ntwo\nthree")]
        )

        // StreamingMarkdownSession wrapper lifecycle test
        let session = RustStreamingMarkdownBridge()
        let first = session.appendDelta(chunk: "**하느냐?**가 ", preserveSoftBreaks: true)
        XCTAssertFalse(first.blocks.isEmpty)
        let finalDoc = session.finish(preserveSoftBreaks: true)
        XCTAssertFalse(finalDoc.blocks.isEmpty)

        // Source contract verification for RS-7 wiring
        let bridgeSource = try readSource("Features/RichContent/Markdown/RustRichMarkdownBridge.swift")
        let bridgeFFISource = try readSource("Features/RichContent/Markdown/RustRichMarkdownBridge+FFI.swift")
        XCTAssertTrue(bridgeSource.contains("GoatClientCore.parseRichMarkdownWithOptions("))
        XCTAssertTrue(bridgeFFISource.contains("GoatClientCore.StreamingMarkdownSession"))

        let rendererSource = try readSource("Features/Threads/Detail/ThreadMarkdownRenderer.swift")
        XCTAssertTrue(rendererSource.contains("RustRichMarkdownBridge.parseDocumentCached("))

        let inlineSource = try readSource("Features/Threads/Detail/ThreadInlineMarkdownRenderer.swift")
        XCTAssertTrue(inlineSource.contains("RustRichMarkdownBridge.parseInlineSpansCached("))
    }

    func testCGateRegressionsDetailsSummarySpansMixedListsCodeBlockInfoAndStreamingRecovery() throws {
        // P1-1: <details><summary> inline formatting preserved in inlineSpansByBlockID
        let summaryText = RustRichMarkdownTextDTO(
            text: "Bold code",
            runs: [
                .init(kind: .text, style: RustRichMarkdownStyle.strong, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 0, byteEnd: 4),
                .init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 4, byteEnd: 5),
                .init(kind: .code, style: RustRichMarkdownStyle.code, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 5, byteEnd: 9),
            ],
            links: [],
            mathRanges: []
        )
        // P1-4: Mixed ordered -> unordered nested list + code block child inside blockquote & list item
        let mixedDoc = RustRichMarkdownDocumentDTO(blocks: [
            .init(id: 10, nodes: [
                .init(parent: nil, depth: 0, kind: .details(summary: "Bold code", summaryText: summaryText, open: false)),
                .init(parent: 0, depth: 1, kind: .paragraph(text: .init(text: "body", runs: [], links: [], mathRanges: []))),
            ]),
            .init(id: 11, nodes: [
                .init(parent: nil, depth: 0, kind: .listBlock(ordered: true, start: 1)),
                .init(parent: 0, depth: 1, kind: .listItem(taskChecked: nil)),
                .init(parent: 1, depth: 2, kind: .paragraph(text: .init(text: "Parent", runs: [], links: [], mathRanges: []))),
                .init(parent: 1, depth: 2, kind: .listBlock(ordered: false, start: 1)),
                .init(parent: 3, depth: 3, kind: .listItem(taskChecked: nil)),
                .init(parent: 4, depth: 4, kind: .paragraph(text: .init(text: "Child", runs: [], links: [], mathRanges: []))),
                .init(parent: 4, depth: 4, kind: .codeBlock(language: "sh", code: "echo hi", fenceClosed: true)),
            ]),
            .init(id: 12, nodes: [
                .init(parent: nil, depth: 0, kind: .blockQuote(alert: .note)),
                .init(parent: 0, depth: 1, kind: .codeBlock(language: "swift", code: "let ok = true", fenceClosed: true)),
            ]),
        ])

        let projected = RustRichMarkdownBridge.project(document: mixedDoc, preserveSoftBreaks: true)
        XCTAssertEqual(projected.inlineSpansByBlockID[10], [.bold("Bold"), .text(" "), .inlineCode("code")])
        XCTAssertEqual(projected.listItemMarkersByBlockID[11], ["1.", "◦"], "Nested bullet inside ordered list must use bullet marker, never '0.'")
        let childSpans = projected.listItemSpansByBlockID[11]?[1] ?? []
        XCTAssertTrue(childSpans.contains(.inlineCode("echo hi")), "Code block inside list item must not be silently dropped")
        let quotedSpans = projected.inlineSpansByBlockID[12] ?? []
        XCTAssertTrue(quotedSpans.contains(.inlineCode("let ok = true")), "Code block inside blockquote must not be silently dropped")

        // P1-2 & P1-3 source contracts: CodeBlock preserves info + fenced check, StreamingMarkdownBridge recovers via rebuildSessionAndProject
        let bridgeFFISource = try readSource("Features/RichContent/Markdown/RustRichMarkdownBridge+FFI.swift")
        XCTAssertTrue(bridgeFFISource.contains("fenceClosed: !fenced || fenceClosed"))
        XCTAssertTrue(bridgeFFISource.contains("trimmedInfo.isEmpty ? language : trimmedInfo"))
        XCTAssertTrue(bridgeFFISource.contains("rebuildSessionAndProject("))
        XCTAssertTrue(bridgeFFISource.contains("mapFFIDocument(rich, sourceMarkdown: buffer)"))

        // P2-1: Explicit color resolution returns nil for empty/invalid color so SettingsBotFace fallback is consistent
        XCTAssertNil(BotFaceResolvedPresentation.resolveExplicitColorHex(nil))
        XCTAssertNil(BotFaceResolvedPresentation.resolveExplicitColorHex(""))
        XCTAssertNil(BotFaceResolvedPresentation.resolveExplicitColorHex("not-a-color"))
        XCTAssertEqual(BotFaceResolvedPresentation.resolveExplicitColorHex("dusk"), "#7259D6")
    }
}
