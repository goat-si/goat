import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

extension RustRichMarkdownBridge {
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
                code: code,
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
                header: header.map { mapFFIText($0.text) },
                rows: rows.map { row in row.cells.map { mapFFIText($0.text) } }
            )
        case .thematicBreak:
            kind = .thematicBreak
        case .mathBlock(tex: let tex, raw: _, closed: _):
            kind = .mathBlock(tex: tex)
        case .details(summary: let summary, summaryText: let summaryText, open: let open, closed: _):
            let mappedSummaryText = summaryText.map(mapFFIText)
            let resolvedSummary = mappedSummaryText?.text ?? summary ?? "Details"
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

    static func mapFFIText(_ text: FfiRichMarkdownText) -> RustRichMarkdownTextDTO {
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
                RustRichMarkdownLinkDTO(
                    href: link.href,
                    target: mapFFILinkTarget(link.target)
                )
            },
            mathRanges: text.mathRanges.map { math in
                RustRichMarkdownMathRangeDTO(displayMode: math.displayMode, tex: math.tex)
            }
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

    private static func mapFFILinkTarget(_ target: FfiMarkdownLinkTarget) -> RustRichMarkdownLinkTargetDTO {
        switch target {
        case .web(url: let url):
            return .web(url: url)
        case .email(address: let address):
            return .email(address: address)
        case .thread(threadId: let threadID):
            return .thread(threadID: threadID)
        case .citation(href: let href):
            return .citation(href: href)
        case .context(href: let href):
            return .context(href: href)
        case .file(path: let path, line: let line, column: _, endLine: _, network: _):
            return .file(path: path, line: line.map(Int.init))
        case .anchor(fragment: let fragment):
            return .anchor(fragment: fragment)
        case .relative(href: let href):
            return .relative(href: href)
        case .blocked(reason: let reason):
            return .blocked(isDangerous: reason == .dangerousScheme)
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
                let rich = try session.richSnapshot(options: GoatClientCore.defaultRichMarkdownOptions())
                return RustRichMarkdownBridge.project(
                    document: RustRichMarkdownBridge.mapFFIDocument(rich, sourceMarkdown: buffer),
                    preserveSoftBreaks: preserveSoftBreaks
                )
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
                let rich = try session.richSnapshot(options: GoatClientCore.defaultRichMarkdownOptions())
                return RustRichMarkdownBridge.project(
                    document: RustRichMarkdownBridge.mapFFIDocument(rich, sourceMarkdown: buffer),
                    preserveSoftBreaks: preserveSoftBreaks
                )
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
                let rich = try session.richSnapshot(options: GoatClientCore.defaultRichMarkdownOptions())
                parsed = RustRichMarkdownBridge.project(
                    document: RustRichMarkdownBridge.mapFFIDocument(rich, sourceMarkdown: buffer),
                    preserveSoftBreaks: preserveSoftBreaks
                )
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
            let rich = try fresh.richSnapshot(options: GoatClientCore.defaultRichMarkdownOptions())
            return RustRichMarkdownBridge.project(
                document: RustRichMarkdownBridge.mapFFIDocument(rich, sourceMarkdown: buffer),
                preserveSoftBreaks: preserveSoftBreaks
            )
        } catch {
            return RustRichMarkdownBridge.parseDocumentCached(buffer, preserveSoftBreaks: preserveSoftBreaks)
        }
    }
    #endif
}
