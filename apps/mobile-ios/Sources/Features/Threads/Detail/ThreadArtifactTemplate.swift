import SwiftUI

/// A Codex artifact template a reply offers (RN `packages/goat2-client/src/shared/codexArtifactTemplates.ts:1-139`), written as
/// the leaf directive `::artifact-template{artifact_kind="…" display_name="…" skill_directory="…" skill_name="…"}` on its own line
/// (`packages/shared/src/codexMarkdownDirectives.ts:24, 143, 258`).
public struct ThreadArtifactTemplate: Equatable, Sendable {
    public enum Kind: String, CaseIterable, Sendable {
        case document, presentation, spreadsheet, site
        case googleDocs = "google-docs", googleSlides = "google-slides", googleSheets = "google-sheets"
        case image, email, slack
    }

    public let kind: Kind
    public let displayName: String
    public let galleryKind: String?
    public let skillDirectory: String
    public let skillName: String

    /// RN `resolveCodexArtifactTemplate`: a known kind, a display name, an absolute skill directory, a skill named
    /// `artifact-template-…` and, when present, a known gallery kind; anything else is not a template.
    public static func resolve(_ attributes: [String: String]) -> ThreadArtifactTemplate? {
        guard let kind = attributes["artifact_kind"].flatMap(Kind.init(rawValue:)),
              let name = attributes["display_name"]?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty,
              let directory = attributes["skill_directory"], isAbsoluteDirectory(directory),
              let skill = attributes["skill_name"], skill.hasPrefix("artifact-template-") else { return nil }
        let gallery = attributes["gallery_kind"]
        if let gallery, !["imagegen", "product-design"].contains(gallery) { return nil }
        return ThreadArtifactTemplate(kind: kind, displayName: name, galleryKind: gallery, skillDirectory: directory, skillName: skill)
    }

    private static let windowsDriveDirectoryRegex = try? NSRegularExpression(pattern: #"^[A-Za-z]:[\\/]"#)
    private static let uncDirectoryRegex = try? NSRegularExpression(pattern: #"^(?:\\\\[^\\]+\\[^\\]+|//[^/]+/[^/]+)"#)
    private static let directiveRegex = try? NSRegularExpression(pattern: #"^::artifact-template(?:\[[^\]]*\])?\{(.*)\}$"#)

    private static func isAbsoluteDirectory(_ value: String) -> Bool {
        if value.hasPrefix("/") && !value.hasPrefix("//") { return true }
        let full = NSRange(value.startIndex..., in: value)
        if let regex = windowsDriveDirectoryRegex, regex.firstMatch(in: value, range: full) != nil { return true }
        if let regex = uncDirectoryRegex, regex.firstMatch(in: value, range: full) != nil { return true }
        return false
    }

    /// RN `codexArtifactTemplatePresentationLabel`.
    public var presentationLabel: String {
        switch kind {
        case .document: return GoatL10n.sourceText("Document template")
        case .presentation: return GoatL10n.sourceText("Presentation template")
        case .spreadsheet: return GoatL10n.sourceText("Spreadsheet template")
        case .site: return GoatL10n.sourceText("Site template")
        case .googleDocs: return GoatL10n.sourceText("Google Doc template")
        case .googleSlides: return GoatL10n.sourceText("Google Slides template")
        case .googleSheets: return GoatL10n.sourceText("Google Sheet template")
        case .image: return GoatL10n.sourceText("Image template")
        case .email: return GoatL10n.sourceText("Email template")
        case .slack: return GoatL10n.sourceText("Slack template")
        }
    }

    /// RN `codexArtifactTemplateUsePrompt`.
    public var usePrompt: String {
        let skill = "$" + skillName
        switch kind {
        case .document: return "Create a document using this \(skill) about…"
        case .presentation: return "Create a presentation using the \(skill) template about…"
        case .spreadsheet: return "Create a spreadsheet using this \(skill) about…"
        case .site: return "Create a Site using this \(skill) about…"
        case .googleDocs: return "Create a Google Doc using this \(skill) about…"
        case .googleSlides: return "Create a Google Slides presentation using this \(skill) about…"
        case .googleSheets: return "Create a Google Sheet using this \(skill) about…"
        case .image: return "Create an image using this \(skill) of…"
        case .email: return "Draft an email using this \(skill) about…"
        case .slack: return "Draft a Slack message using this \(skill) about…"
        }
    }

    /// RN `appendCodexArtifactTemplateUsePrompt`: the prompt is added once, after a space when the draft needs one.
    public func appending(to draft: String) -> String {
        let prompt = usePrompt
        let trimmed = String(draft.reversed().drop(while: \.isWhitespace).reversed())
        if trimmed.hasSuffix(prompt) {
            let before = trimmed.dropLast(prompt.count)
            if before.isEmpty || before.last?.isWhitespace == true { return draft }
        }
        let needsSpace = !draft.isEmpty && draft.last?.isWhitespace == false
        return draft + (needsSpace ? " " : "") + prompt
    }

    /// RN `ARTIFACT_TEMPLATE_SYMBOL_BY_KIND` (`AssistantMarkdownBlocks.tsx:57-70`).
    var symbol: String {
        switch kind {
        case .document, .googleDocs: return "doc.text"
        case .presentation, .spreadsheet, .googleSlides, .googleSheets: return "chart.bar.xaxis"
        case .site: return "safari"
        case .image: return "camera"
        case .email, .slack: return "text.bubble"
        }
    }

    /// A paragraph split around its template directive lines, or nil when it holds no valid template. A directive line
    /// that does not resolve stays text, as RN leaves malformed directives in the markdown.
    enum Segment: Equatable {
        case markdown(String)
        case template(ThreadArtifactTemplate)
    }

    static func segments(in paragraph: String) -> [Segment]? {
        guard MarkdownQuickLook.mayContain("::", in: paragraph), paragraph.contains("::artifact-template") else { return nil }
        var segments: [Segment] = []
        var buffer: [Substring] = []
        func flush() {
            let text = buffer.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if !text.isEmpty { segments.append(.markdown(text)) }
            buffer.removeAll()
        }
        var found = false
        for line in paragraph.split(separator: "\n", omittingEmptySubsequences: false) {
            if let template = directive(String(line)) {
                flush()
                segments.append(.template(template))
                found = true
            } else {
                buffer.append(line)
            }
        }
        flush()
        return found ? segments : nil
    }

    /// One `::artifact-template{…}` line (an optional `[label]` is ignored) resolved to a template.
    static func directive(_ line: String) -> ThreadArtifactTemplate? {
        let text = line.trimmingCharacters(in: .whitespaces)
        guard let regex = directiveRegex,
              let match = regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)),
              let body = Range(match.range(at: 1), in: text) else { return nil }
        var attributes: [String: String] = [:]
        let source = String(text[body])
        var counter = MarkdownScanCounter()
        for pair in attributePairs(in: source, counter: &counter) { attributes[pair.key] = pair.value }
        return resolve(attributes)
    }

    /// The matches of the old pattern `([A-Za-z_][\w-]*)=(?:"([^"]*)"|'([^']*)'|([^\s"'}]+))` (ICU `\w` and `\s`), found in
    /// one pass. The regex retried from every letter of a long word without '=', which was quadratic. A key is the whole run
    /// of key characters after its first letter (none of them is '='), so a miss fails every start in that run and the scan
    /// resumes after it; a quote with no closing quote anywhere after it is remembered.
    static func attributePairs(in source: String, counter: inout MarkdownScanCounter) -> [(key: String, value: String)] {
        let scalars = Array(source.unicodeScalars)
        // ICU's own \w: Swift's Unicode properties disagree with the system ICU on some scalars (review of #6799).
        func isWord(_ scalar: Unicode.Scalar) -> Bool { IcuWordClass.isWord(scalar) }
        // ICU's \s is the Unicode White_Space property.
        func isSpace(_ scalar: Unicode.Scalar) -> Bool { scalar.properties.isWhitespace }
        func string(_ range: Range<Int>) -> String {
            var view = String.UnicodeScalarView()
            view.append(contentsOf: scalars[range])
            return String(view)
        }
        var pairs: [(key: String, value: String)] = []
        var noDoubleQuoteFrom = Int.max, noSingleQuoteFrom = Int.max
        func closing(_ quote: Unicode.Scalar, after start: Int, missingFrom: inout Int) -> Int? {
            guard start < missingFrom else { return nil }
            var index = start
            while index < scalars.count, scalars[index] != quote { index += 1; counter.steps += 1 }
            if index < scalars.count { return index }
            missingFrom = start
            return nil
        }
        var index = 0
        while index < scalars.count {
            counter.steps += 1
            let first = scalars[index]
            guard first.isASCII, ("A"..."Z").contains(first) || ("a"..."z").contains(first) || first == "_" else { index += 1; continue }
            var keyEnd = index + 1
            while keyEnd < scalars.count, isWord(scalars[keyEnd]) || scalars[keyEnd] == "-" { keyEnd += 1; counter.steps += 1 }
            guard keyEnd < scalars.count, scalars[keyEnd] == "=" else { index = keyEnd; continue }
            let valueStart = keyEnd + 1
            var value: Range<Int>?
            var end = valueStart
            if valueStart < scalars.count, scalars[valueStart] == "\"" || scalars[valueStart] == "'" {
                let quote = scalars[valueStart]
                let close = quote == "\"" ? closing(quote, after: valueStart + 1, missingFrom: &noDoubleQuoteFrom)
                                          : closing(quote, after: valueStart + 1, missingFrom: &noSingleQuoteFrom)
                if let close { value = (valueStart + 1)..<close; end = close + 1 }
            } else {
                while end < scalars.count, !isSpace(scalars[end]), !"\"'}".unicodeScalars.contains(scalars[end]) { end += 1; counter.steps += 1 }
                if end > valueStart { value = valueStart..<end }
            }
            guard let value else { index = valueStart; continue }
            pairs.append((string(index..<keyEnd), string(value)))
            index = end
        }
        return pairs
    }
}

private struct ThreadUseArtifactTemplateKey: EnvironmentKey {
    static let defaultValue: (@MainActor (ThreadArtifactTemplate) -> Void)? = nil
}

extension EnvironmentValues {
    /// Use template on a template card; nil hides the button (RN `onUseArtifactTemplate`).
    var threadUseArtifactTemplate: (@MainActor (ThreadArtifactTemplate) -> Void)? {
        get { self[ThreadUseArtifactTemplateKey.self] }
        set { self[ThreadUseArtifactTemplateKey.self] = newValue }
    }
}

/// RN `ArtifactTemplateCard` (`AssistantMarkdownBlocks.tsx:72-113`): a bordered card with the kind's symbol in a tile and a
/// layers badge, the bold display name over the template label, and Use template when the screen can use it.
struct ThreadArtifactTemplateCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.threadUseArtifactTemplate) private var onUse
    let template: ThreadArtifactTemplate

    var body: some View {
        HStack(spacing: 12) {
            ZStack(alignment: .bottomTrailing) {
                Image(systemName: template.symbol)
                    .font(.system(size: 20))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(width: 40, height: 40)
                    .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.recessedTray.color))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                Image(systemName: "square.3.layers.3d")
                    .font(.system(size: 9, weight: .semibold))
                    .foregroundStyle(palette.primaryForeground.color)
                    .frame(width: 16, height: 16)
                    .background(Circle().fill(palette.primary.color))
                    .offset(x: 4, y: 4)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(template.displayName).font(.subheadline.weight(.bold)).foregroundStyle(palette.foreground.color).lineLimit(1)
                Text(template.presentationLabel).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if let onUse {
                Button { onUse(template) } label: {
                    Text(GoatL10n.sourceText("Use template", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 14)
                        .frame(minHeight: 36)
                        .background(Capsule().fill(palette.recessedTray.color))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Use \(template.displayName) template", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(palette.card.color))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        .padding(.vertical, 8)
    }
}
