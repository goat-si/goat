import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

extension RustRichMarkdownBridge {
    // MARK: - Direct UniFFI Wrappers (Already-Exported `markdown_ffi` Functions)

    /// Parses basic Markdown via Rust `markdown_ffi::parse_markdown` (`crates/goat2-client-ffi/src/markdown_ffi.rs`).
    public static func parseBasicMarkdown(_ text: String) -> RustRichMarkdownDocumentDTO? {
        guard !text.isEmpty else { return RustRichMarkdownDocumentDTO(blocks: [], sourceMarkdown: text) }
        #if canImport(GoatClientCore)
        guard let ffiDoc = try? GoatClientCore.parseMarkdown(text: text) else { return nil }
        return mapFFIBasicDocument(ffiDoc, sourceMarkdown: text)
        #else
        return nil
        #endif
    }

    /// Parses rich Markdown with default options via Rust `markdown_ffi::parse_rich_markdown`.
    public static func parseRichMarkdown(_ text: String) -> RustRichMarkdownDocumentDTO? {
        guard !text.isEmpty else { return RustRichMarkdownDocumentDTO(blocks: [], sourceMarkdown: text) }
        #if canImport(GoatClientCore)
        guard let ffiDoc = try? GoatClientCore.parseRichMarkdown(text: text) else { return nil }
        return mapFFIDocument(ffiDoc, sourceMarkdown: text)
        #else
        return nil
        #endif
    }

    /// Masks leading YAML frontmatter (`--- ... ---` / `--- ... ...`) with ASCII spaces while preserving
    /// line breaks and exact UTF-8 byte offsets, delegating to Rust `mask_markdown_frontmatter`.
    public static func maskFrontmatter(_ text: String) -> String {
        guard !text.isEmpty else { return text }
        #if canImport(GoatClientCore)
        return GoatClientCore.maskMarkdownFrontmatter(text: text)
        #else
        return fallbackMaskFrontmatter(text)
        #endif
    }

    /// Toggles a GFM task checkbox (`[ ]` / `[x]` / `[X]`) at `markerByteOffset` in `text`,
    /// delegating to Rust `toggle_markdown_task_checkbox`.
    public static func toggleTaskCheckbox(
        in text: String,
        markerByteOffset: Int,
        checked: Bool
    ) -> String {
        guard markerByteOffset >= 0 else { return text }
        #if canImport(GoatClientCore)
        return GoatClientCore.toggleMarkdownTaskCheckbox(
            text: text,
            markerByteOffset: UInt64(markerByteOffset),
            checked: checked
        )
        #else
        return fallbackToggleTaskCheckbox(in: text, markerByteOffset: markerByteOffset, checked: checked)
        #endif
    }

    /// Classifies a Markdown link destination through Rust's strict security gate (`ffi_classify_markdown_link`),
    /// blocking `javascript:`, `vbscript:`, `data:`, `file:`, and control-character obfuscation.
    public static func classifyMarkdownLink(_ href: String) -> RustRichMarkdownLinkTargetDTO {
        #if canImport(GoatClientCore)
        return mapFFILinkTarget(GoatClientCore.ffiClassifyMarkdownLink(href: href))
        #else
        return fallbackClassifyMarkdownLink(href)
        #endif
    }

    /// Classifies a Markdown image source through Rust's strict image gate (`ffi_classify_markdown_image_src`).
    public static func classifyMarkdownImageSource(_ src: String) -> RustRichMarkdownLinkTargetDTO {
        #if canImport(GoatClientCore)
        return mapFFILinkTarget(GoatClientCore.ffiClassifyMarkdownImageSrc(src: src))
        #else
        return fallbackClassifyMarkdownImageSource(src)
        #endif
    }

    // MARK: - Exact UniFFI -> DTO Mappers (#if canImport(GoatClientCore))

    #if canImport(GoatClientCore)
    static func mapFFIDocument(_ doc: FfiRichMarkdownDocument, sourceMarkdown: String? = nil) -> RustRichMarkdownDocumentDTO {
        RustRichMarkdownDocumentDTO(
            blocks: doc.blocks.map { block in
                RustRichMarkdownBlockDTO(
                    id: Int(truncatingIfNeeded: block.id),
                    nodes: block.nodes.map(mapFFINode)
                )
            },
            sourceMarkdown: sourceMarkdown
        )
    }

    static func mapFFIBasicDocument(_ doc: FfiMarkdownDocument, sourceMarkdown: String? = nil) -> RustRichMarkdownDocumentDTO {
        RustRichMarkdownDocumentDTO(
            blocks: doc.blocks.map { block in
                RustRichMarkdownBlockDTO(
                    id: Int(truncatingIfNeeded: block.id),
                    nodes: block.nodes.map(mapFFIBasicNode)
                )
            },
            sourceMarkdown: sourceMarkdown
        )
    }

    private static func mapFFIBasicNode(_ node: FfiMarkdownBlockNode) -> RustRichMarkdownBlockNodeDTO {
        let kind: RustRichMarkdownNodeKindDTO
        switch node.kind {
        case .paragraph(text: let text):
            kind = .paragraph(text: mapFFIBasicText(text))
        case .heading(level: let level, setext: _, text: let text):
            kind = .heading(level: Int(level), text: mapFFIBasicText(text))
        case .codeBlock(fenced: let fenced, fenceClosed: let fenceClosed, info: let info, language: let language, code: let code):
            let trimmedInfo = info.trimmingCharacters(in: .whitespacesAndNewlines)
            kind = .codeBlock(
                language: trimmedInfo.isEmpty ? language : trimmedInfo,
                code: code,
                fenceClosed: !fenced || fenceClosed
            )
        case .blockQuote:
            kind = .blockQuote(alert: nil)
        case .listBlock(ordered: let ordered, start: let start, tight: _, marker: _):
            kind = .listBlock(ordered: ordered, start: Int(truncatingIfNeeded: start))
        case .listItem(task: let task):
            kind = .listItem(taskChecked: task)
        case .table(alignments: let alignments, header: let header, rows: let rows):
            kind = .table(
                alignments: alignments.map(mapFFIAlignment),
                header: header.map { mapFFIBasicText($0.text, span: $0.span) },
                rows: rows.map { row in row.cells.map { mapFFIBasicText($0.text, span: $0.span) } }
            )
        case .thematicBreak:
            kind = .thematicBreak
        }
        return RustRichMarkdownBlockNodeDTO(
            parent: node.parent.map(Int.init),
            depth: Int(node.depth),
            kind: kind,
            sourceByteStart: Int(truncatingIfNeeded: node.span.byteStart),
            sourceByteEnd: Int(truncatingIfNeeded: node.span.byteEnd)
        )
    }

    private static func mapFFIBasicText(_ text: FfiMarkdownRichText, span: FfiMarkdownSpan? = nil) -> RustRichMarkdownTextDTO {
        RustRichMarkdownTextDTO(
            text: text.text,
            runs: text.runs.map { run in
                let kind: RustRichMarkdownRunKindDTO
                switch run.kind {
                case .text: kind = .text
                case .code: kind = .code
                case .softBreak: kind = .softBreak
                case .hardBreak: kind = .hardBreak
                case .image: kind = .image
                }
                return RustRichMarkdownInlineRunDTO(
                    kind: kind,
                    style: run.style,
                    linkIndex: run.linkIndex.map(Int.init),
                    imageIndex: run.imageIndex.map(Int.init),
                    mathIndex: nil,
                    byteStart: Int(truncatingIfNeeded: run.display.byteStart),
                    byteEnd: Int(truncatingIfNeeded: run.display.byteEnd)
                )
            },
            links: text.links.map { link in
                RustRichMarkdownLinkDTO(href: link.href, target: mapFFILinkTarget(link.target))
            },
            mathRanges: text.mathRanges.map { math in
                RustRichMarkdownMathRangeDTO(displayMode: math.displayMode, tex: math.tex)
            },
            sourceByteStart: span.map { Int(truncatingIfNeeded: $0.byteStart) },
            sourceByteEnd: span.map { Int(truncatingIfNeeded: $0.byteEnd) }
        )
    }

    private static func mapFFINode(_ node: FfiRichMarkdownBlockNode) -> RustRichMarkdownBlockNodeDTO {
        let kind: RustRichMarkdownNodeKindDTO
        switch node.kind {
        case .paragraph(text: let text):
            kind = .paragraph(text: mapFFIText(text))
        case .heading(level: let level, setext: _, text: let text):
            kind = .heading(level: Int(level), text: mapFFIText(text))
        case .codeBlock(fenced: let fenced, fenceClosed: let fenceClosed, info: let info, language: let language, code: let code):
            let trimmedInfo = info.trimmingCharacters(in: .whitespacesAndNewlines)
            kind = .codeBlock(
                language: trimmedInfo.isEmpty ? language : trimmedInfo,
                code: InlineMarkScanner.restoringEscapes(code),
                fenceClosed: !fenced || fenceClosed
            )
        case .blockQuote(alert: let alert):
            kind = .blockQuote(alert: alert.map(mapFFIAlert))
        case .listBlock(ordered: let ordered, start: let start, tight: _, marker: _):
            kind = .listBlock(ordered: ordered, start: Int(truncatingIfNeeded: start))
        case .listItem(task: let task):
            kind = .listItem(taskChecked: task?.checked)
        case .table(alignments: let alignments, header: let header, rows: let rows):
            kind = .table(
                alignments: alignments.map(mapFFIAlignment),
                header: header.map { mapFFIText($0.text, span: $0.span) },
                rows: rows.map { row in row.cells.map { mapFFIText($0.text, span: $0.span) } }
            )
        case .thematicBreak:
            kind = .thematicBreak
        case .mathBlock(tex: let tex, raw: _, closed: _):
            kind = .mathBlock(tex: InlineMarkScanner.restoringEscapes(tex))
        case .details(summary: let summary, summaryText: let summaryText, open: let open, closed: _):
            let mappedSummaryText = summaryText.map { mapFFIText($0) }
            let resolvedSummary = mappedSummaryText?.text ?? summary ?? GoatL10n.sourceText("Details")
            kind = .details(summary: resolvedSummary, summaryText: mappedSummaryText, open: open)
        }
        return RustRichMarkdownBlockNodeDTO(
            parent: node.parent.map(Int.init),
            depth: Int(node.depth),
            kind: kind,
            sourceByteStart: Int(truncatingIfNeeded: node.span.byteStart),
            sourceByteEnd: Int(truncatingIfNeeded: node.span.byteEnd)
        )
    }

    static func mapFFIText(_ text: FfiRichMarkdownText, span: FfiMarkdownSpan? = nil) -> RustRichMarkdownTextDTO {
        RustRichMarkdownTextDTO(
            text: text.text,
            runs: text.runs.map { run in
                RustRichMarkdownInlineRunDTO(
                    kind: mapFFIRunKind(run.kind),
                    style: run.style,
                    linkIndex: run.linkIndex.map(Int.init),
                    imageIndex: run.imageIndex.map(Int.init),
                    mathIndex: run.mathIndex.map(Int.init),
                    byteStart: Int(truncatingIfNeeded: run.display.byteStart),
                    byteEnd: Int(truncatingIfNeeded: run.display.byteEnd)
                )
            },
            links: text.links.map { link in
                RustRichMarkdownLinkDTO(href: link.href, target: mapFFILinkTarget(link.target))
            },
            mathRanges: text.mathRanges.map { math in
                RustRichMarkdownMathRangeDTO(displayMode: math.displayMode, tex: math.tex)
            },
            sourceByteStart: span.map { Int(truncatingIfNeeded: $0.byteStart) },
            sourceByteEnd: span.map { Int(truncatingIfNeeded: $0.byteEnd) }
        )
    }

    private static func mapFFIRunKind(_ kind: FfiRichMarkdownRunKind) -> RustRichMarkdownRunKindDTO {
        switch kind {
        case .text: return .text
        case .code: return .code
        case .softBreak: return .softBreak
        case .hardBreak: return .hardBreak
        case .image: return .image
        case .inlineMath: return .inlineMath
        case .displayMath: return .displayMath
        }
    }

    static func mapFFILinkTarget(_ target: FfiMarkdownLinkTarget) -> RustRichMarkdownLinkTargetDTO {
        switch target {
        case .web(url: let url): return .web(url: url)
        case .email(address: let address): return .email(address: address)
        case .thread(threadId: let threadID): return .thread(threadID: threadID)
        case .citation(href: let href): return .citation(href: href)
        case .context(href: let href): return .context(href: href)
        case .file(path: let path, line: let line, column: _, endLine: _, network: _):
            return .file(path: path, line: line.map(Int.init))
        case .anchor(fragment: let fragment): return .anchor(fragment: fragment)
        case .relative(href: let href): return .relative(href: href)
        case .blocked(reason: let reason): return .blocked(isDangerous: reason == .dangerousScheme)
        }
    }

    private static func mapFFIAlignment(_ alignment: FfiMarkdownAlignment) -> MarkdownTableAlignment {
        switch alignment {
        case .none, .left: return .leading
        case .center: return .center
        case .right: return .trailing
        }
    }

    private static func mapFFIAlert(_ alert: FfiMarkdownGithubAlertKind) -> RustGithubAlertKind {
        switch alert {
        case .note: return .note
        case .tip: return .tip
        case .important: return .important
        case .warning: return .warning
        case .caution: return .caution
        }
    }
    #else
    // MARK: - Headless SPM Fallbacks (Compiled ONLY when `GoatClientCore` is absent)

    private static func fallbackMaskFrontmatter(_ markdown: String) -> String {
        let bytes = Array(markdown.utf8)
        let start = markdown.hasPrefix("\u{FEFF}") ? 3 : 0
        guard bytes.count >= start + 3, bytes[start] == 0x2D, bytes[start + 1] == 0x2D, bytes[start + 2] == 0x2D else {
            return markdown
        }
        func scanLineEnd(_ from: Int) -> (Int, Int) {
            var i = from
            while i < bytes.count, bytes[i] != 0x0A, bytes[i] != 0x0D { i += 1 }
            guard i < bytes.count else { return (i, i) }
            if bytes[i] == 0x0D, i + 1 < bytes.count, bytes[i + 1] == 0x0A { return (i, i + 2) }
            return (i, i + 1)
        }
        func onlySpacesOrTabs(_ range: Range<Int>) -> Bool {
            bytes[range].allSatisfy { $0 == 0x20 || $0 == 0x09 }
        }
        let (openEnd, openNext) = scanLineEnd(start)
        guard openNext > openEnd, onlySpacesOrTabs((start + 3)..<openEnd) else { return markdown }
        var cursor = openNext
        while cursor <= bytes.count {
            let (lineEnd, nextLine) = scanLineEnd(cursor)
            let len = lineEnd - cursor
            if len >= 3,
               ((bytes[cursor] == 0x2D && bytes[cursor + 1] == 0x2D && bytes[cursor + 2] == 0x2D)
                || (bytes[cursor] == 0x2E && bytes[cursor + 1] == 0x2E && bytes[cursor + 2] == 0x2E)),
               onlySpacesOrTabs((cursor + 3)..<lineEnd)
            {
                var out = [UInt8]()
                out.reserveCapacity(bytes.count)
                for b in bytes[..<lineEnd] { out.append((b == 0x0A || b == 0x0D) ? b : 0x20) }
                out.append(contentsOf: bytes[lineEnd...])
                return String(decoding: out, as: UTF8.self)
            }
            if nextLine == lineEnd { break }
            cursor = nextLine
        }
        return markdown
    }

    private static func fallbackToggleTaskCheckbox(in markdown: String, markerByteOffset: Int, checked: Bool) -> String {
        var bytes = Array(markdown.utf8)
        guard markerByteOffset >= 0, markerByteOffset + 3 <= bytes.count,
              bytes[markerByteOffset] == 0x5B,
              (bytes[markerByteOffset + 1] == 0x20 || bytes[markerByteOffset + 1] == 0x78 || bytes[markerByteOffset + 1] == 0x58),
              bytes[markerByteOffset + 2] == 0x5D
        else { return markdown }
        bytes[markerByteOffset + 1] = checked ? 0x78 : 0x20
        return String(decoding: bytes, as: UTF8.self)
    }

    private static func hasControlOrObfuscation(_ raw: String) -> Bool {
        raw.unicodeScalars.contains { s in
            let v = s.value
            return v < 0x20 || v == 0x7F || (0x80...0x9F).contains(v)
                || v == 0xAD || v == 0x34F || v == 0x61C || v == 0x180E
                || (0x200B...0x200F).contains(v) || (0x202A...0x202E).contains(v)
                || (0x2060...0x206F).contains(v) || v == 0xFEFF
        }
    }

    private static func percentDecodeForProbe(_ raw: String) -> (decoded: String, sawEncodedControl: Bool) {
        guard raw.contains("%") else { return (raw, false) }
        func hexVal(_ b: UInt8) -> UInt8? {
            if (0x30...0x39).contains(b) { return b - 0x30 }
            if (0x41...0x46).contains(b) { return b - 0x41 + 10 }
            if (0x61...0x66).contains(b) { return b - 0x61 + 10 }
            return nil
        }
        let bytes = Array(raw.utf8)
        var out: [UInt8] = []
        out.reserveCapacity(bytes.count)
        var sawControl = false
        var i = 0
        while i < bytes.count {
            if bytes[i] == 0x25, i + 2 < bytes.count, let hi = hexVal(bytes[i + 1]), let lo = hexVal(bytes[i + 2]) {
                let val = (hi << 4) | lo
                if val < 0x20 || val == 0x7F { sawControl = true }
                out.append(val)
                i += 3
                continue
            }
            out.append(bytes[i])
            i += 1
        }
        return (String(decoding: out, as: UTF8.self), sawControl)
    }

    private static func fallbackClassifyMarkdownLink(_ href: String) -> RustRichMarkdownLinkTargetDTO {
        let trimmed = href.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return .blocked(isDangerous: false) }
        if hasControlOrObfuscation(trimmed) { return .blocked(isDangerous: true) }
        let (decoded, sawEncodedControl) = percentDecodeForProbe(trimmed)
        if sawEncodedControl || hasControlOrObfuscation(decoded) { return .blocked(isDangerous: true) }
        let probe = decoded.filter { !$0.isWhitespace }.lowercased()
        for dangerous in ["javascript:", "vbscript:", "data:", "file:"] where probe.hasPrefix(dangerous) {
            return .blocked(isDangerous: true)
        }
        if trimmed.hasPrefix("#") { return .anchor(fragment: String(trimmed.dropFirst())) }
        if let colon = trimmed.firstIndex(of: ":") {
            let scheme = String(trimmed[..<colon]).lowercased()
            let rest = String(trimmed[trimmed.index(after: colon)...])
            switch scheme {
            case "http", "https":
                if let url = URL(string: trimmed), let host = url.host, !host.isEmpty {
                    return .web(url: url.absoluteString)
                }
                return .blocked(isDangerous: false)
            case "mailto":
                return rest.isEmpty ? .blocked(isDangerous: false) : .email(address: rest)
            case "goat-thread", "t3-thread":
                let tid = URL(string: trimmed)?.lastPathComponent ?? rest
                return tid.isEmpty ? .blocked(isDangerous: false) : .thread(threadID: tid)
            case "codex":
                return CodexThreadLink.threadID(ofLink: trimmed).map { .thread(threadID: $0) } ?? .blocked(isDangerous: false)
            case "thread", "goat2", "goat":
                if let target = MarkdownAppLinkFallback.target(scheme: scheme, rest: rest, href: trimmed) { return target }
                if case .file(let path, let line) = ThreadFeedLink.classify(trimmed) { return .file(path: path, line: line) }
                return .blocked(isDangerous: false)
            case "goat-citation", "t3-citation":
                return .citation(href: trimmed)
            case "goat-context", "t3-context":
                return .context(href: trimmed)
            case GoatArtifactLink.scheme:
                return GoatArtifactLink(href) == nil ? .blocked(isDangerous: false) : .context(href: href)
            default:
                if case .file(let path, let line) = ThreadFeedLink.classify(trimmed) {
                    return .file(path: path, line: line)
                }
                return .blocked(isDangerous: false)
            }
        }
        if case .file(let path, let line) = ThreadFeedLink.classify(trimmed) {
            return .file(path: path, line: line)
        }
        return .relative(href: trimmed)
    }

    private static func fallbackClassifyMarkdownImageSource(_ src: String) -> RustRichMarkdownLinkTargetDTO {
        switch fallbackClassifyMarkdownLink(src) {
        case .web(let url): return .web(url: url)
        case .blocked(let isDangerous): return .blocked(isDangerous: isDangerous)
        default: return .blocked(isDangerous: false)
        }
    }
    #endif
}

/// Incremental streaming Markdown session adapter wired to Rust `StreamingMarkdownSession`
/// (`LANE-RS-7`, `crates/goat2-client-ffi/src/markdown_ffi/session.rs`).
public final class RustStreamingMarkdownBridge: @unchecked Sendable {
    private let lock = NSLock()
    private var buffer: String = ""
    #if canImport(GoatClientCore)
    private var session = GoatClientCore.StreamingMarkdownSession()
    private var revision: UInt64 = 0
    #endif

    public init() {}

    /// Resets the underlying incremental Rust session without materializing a full `richSnapshot`.
    public func resetBuffered(fullText: String) {
        lock.withLock {
            buffer = fullText
            #if canImport(GoatClientCore)
            if let snapshot = try? session.reset(fullText: fullText) {
                revision = snapshot.revision
            } else {
                let fresh = GoatClientCore.StreamingMarkdownSession()
                session = fresh
                revision = (try? fresh.reset(fullText: fullText))?.revision ?? 0
            }
            #endif
        }
    }

    /// Appends a streaming delta to the incremental Rust session without triggering an O(N) `richSnapshot`.
    public func appendDeltaBuffered(chunk: String) {
        guard !chunk.isEmpty else { return }
        lock.withLock {
            buffer += chunk
            #if canImport(GoatClientCore)
            if let delta = try? session.appendDelta(base: revision, chunk: chunk) {
                revision = delta.revision
            } else {
                let fresh = GoatClientCore.StreamingMarkdownSession()
                session = fresh
                revision = (try? fresh.reset(fullText: buffer))?.revision ?? 0
            }
            #endif
        }
    }

    public func reset(
        fullText: String,
        preserveSoftBreaks: Bool = true
    ) -> RustRichMarkdownParsedDocument {
        lock.withLock {
            buffer = fullText
            #if canImport(GoatClientCore)
            do {
                let snapshot = try session.reset(fullText: fullText)
                revision = snapshot.revision
                return try projectSnapshot(preserveSoftBreaks: preserveSoftBreaks)
            } catch {
                return rebuildSessionAndProject(finishAfterReset: false, preserveSoftBreaks: preserveSoftBreaks)
            }
            #else
            return RustRichMarkdownBridge.parseDocumentCached(buffer, preserveSoftBreaks: preserveSoftBreaks)
            #endif
        }
    }

    public func appendDelta(
        chunk: String,
        preserveSoftBreaks: Bool = true
    ) -> RustRichMarkdownParsedDocument {
        lock.withLock {
            buffer += chunk
            #if canImport(GoatClientCore)
            do {
                let delta = try session.appendDelta(base: revision, chunk: chunk)
                revision = delta.revision
                return try projectSnapshot(preserveSoftBreaks: preserveSoftBreaks)
            } catch {
                return rebuildSessionAndProject(finishAfterReset: false, preserveSoftBreaks: preserveSoftBreaks)
            }
            #else
            return RustRichMarkdownBridge.parseDocumentCached(buffer, preserveSoftBreaks: preserveSoftBreaks)
            #endif
        }
    }

    public func finish(
        preserveSoftBreaks: Bool = true
    ) -> RustRichMarkdownParsedDocument {
        lock.withLock {
            let parsed: RustRichMarkdownParsedDocument
            #if canImport(GoatClientCore)
            do {
                let delta = try session.finish(base: revision)
                revision = delta.revision
                parsed = try projectSnapshot(preserveSoftBreaks: preserveSoftBreaks)
            } catch {
                parsed = rebuildSessionAndProject(finishAfterReset: true, preserveSoftBreaks: preserveSoftBreaks)
            }
            #else
            parsed = RustRichMarkdownBridge.parseDocumentCached(buffer, preserveSoftBreaks: preserveSoftBreaks)
            #endif
            RustRichMarkdownBridge.storeCachedDocument(parsed, for: buffer, preserveSoftBreaks: preserveSoftBreaks)
            return parsed
        }
    }

    #if canImport(GoatClientCore)
    /// The session as shown. It has taken backslashes away that marks depend on, so a text with one is parsed whole.
    private func projectSnapshot(preserveSoftBreaks: Bool) throws -> RustRichMarkdownParsedDocument {
        guard !InlineMarkScanner.hasEscapes(buffer) else {
            return RustRichMarkdownBridge.parseDocumentCached(buffer, preserveSoftBreaks: preserveSoftBreaks)
        }
        let rich = try session.richSnapshot(options: GoatClientCore.defaultRichMarkdownOptions())
        return RustRichMarkdownBridge.project(
            document: RustRichMarkdownBridge.mapFFIDocument(rich, sourceMarkdown: buffer),
            preserveSoftBreaks: preserveSoftBreaks
        )
    }

    private func rebuildSessionAndProject(
        finishAfterReset: Bool,
        preserveSoftBreaks: Bool
    ) -> RustRichMarkdownParsedDocument {
        let fresh = GoatClientCore.StreamingMarkdownSession()
        session = fresh
        revision = 0
        do {
            let snapshot = try fresh.reset(fullText: buffer)
            revision = snapshot.revision
            if finishAfterReset {
                let finished = try fresh.finish(base: revision)
                revision = finished.revision
            }
            return try projectSnapshot(preserveSoftBreaks: preserveSoftBreaks)
        } catch {
            return RustRichMarkdownBridge.parseDocumentCached(buffer, preserveSoftBreaks: preserveSoftBreaks)
        }
    }
    #endif
}
