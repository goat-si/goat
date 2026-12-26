import Foundation

// Wave 12E-iOS prompt links. Ports the React Native prompt-link rules.

public struct LinkedPrompt: Sendable, Equatable, Hashable {
    public let text: String
    public let hiddenCharacters: Int

    public init(text: String, hiddenCharacters: Int) {
        self.text = text
        self.hiddenCharacters = hiddenCharacters
    }
}

public struct PromptLinkRepository: Sendable, Equatable, Hashable {
    public let owner: String
    public let name: String

    public init(owner: String, name: String) {
        self.owner = owner
        self.name = name
    }

    public var fullName: String { "\(owner)/\(name)" }
}

public struct PromptLinkPullRequest: Sendable, Equatable, Hashable {
    public let repository: PromptLinkRepository
    public let number: Int

    public init(repository: PromptLinkRepository, number: Int) {
        self.repository = repository
        self.number = number
    }

    public var url: String {
        "https://github.com/\(repository.owner)/\(repository.name)/pull/\(number)"
    }
}

public enum NewThreadLink: Sendable, Equatable {
    case new(prompt: LinkedPrompt, repository: PromptLinkRepository?, provider: String?, model: String?)
    case pullRequest(PromptLinkPullRequest, prompt: LinkedPrompt?)
}

public struct PromptLinkError: Error, Sendable, Equatable {
    private let english: GoatL10nSourceText

    /// In the app's language of the moment, as a link can arrive before the language is known.
    public var message: String { GoatL10n.sourceText(english) }

    init(_ english: GoatL10nSourceText) {
        self.english = english
    }

    /// The same for words held in a constant.
    @_disfavoredOverload
    public init(_ message: String) {
        english = GoatL10nSourceText(stringLiteral: message)
    }

    public static func == (left: PromptLinkError, right: PromptLinkError) -> Bool {
        left.english.text == right.english.text
    }
}

public enum PromptLinkTarget: Sendable, Equatable {
    case newThread(NewThreadLink)
    case threadPrompt(environmentID: String, threadID: String, prompt: LinkedPrompt?)
    case threadReference(threadID: String)
}

public enum PromptLinkResolution: Sendable, Equatable {
    case resolved(PromptLinkTarget)
    case failed(message: String)
    case notHandled
}

public enum PromptLinkDraftAction: String, Sendable, Equatable {
    case fill
    case keep
    case ask
}

public enum PromptLinksResolver {
    public static let maxPromptLength = 8_000
    public static let legacyHostedOrigin = "https://app.t3.codes"
    public static let productionScheme = "goat2"
    public static let threadLinkProtocols = ["goat-thread", "t3-thread"]
    public static let promptLinkParamKeys = ["prompt", "repo", "pr", "provider", "model"]
    public static var noticeTitle: String { GoatL10n.sourceText("Prompt from a link") }

    public static func sanitize(_ raw: String) -> LinkedPrompt {
        let normalized = normalizePromptNewlines(raw)
        var hiddenCharacters = 0
        var visible: [Unicode.Scalar] = []
        visible.reserveCapacity(normalized.count)
        for scalar in normalized {
            if isHiddenScalar(scalar.value) {
                hiddenCharacters += 1
            } else {
                visible.append(scalar)
            }
        }
        var kept: [Unicode.Scalar] = []
        kept.reserveCapacity(visible.count)
        for index in visible.indices {
            let scalar = visible[index]
            if scalar.value != 0x200D {
                kept.append(scalar)
                continue
            }
            let previous = index > visible.startIndex ? visible[index - 1].value : nil
            let next = index + 1 < visible.endIndex ? visible[index + 1].value : nil
            if let previous, let next, isEmojiPart(previous), isEmojiPart(next) {
                kept.append(scalar)
            } else {
                hiddenCharacters += 1
            }
        }
        let text = jsTrim(String(String.UnicodeScalarView(kept)))
        return LinkedPrompt(text: text, hiddenCharacters: hiddenCharacters)
    }

    public static func parseRepository(_ value: String) -> PromptLinkRepository? {
        let trimmed = jsTrim(value)
        if let parts = gitHubRepoParts(trimmed) ?? shortRepoParts(trimmed) {
            return repositoryOf(owner: parts.owner, name: parts.name)
        }
        return nil
    }

    public static func parsePullRequest(_ value: String) -> PromptLinkPullRequest? {
        let trimmed = jsTrim(value)
        return gitHubPullRequest(trimmed) ?? shortPullRequest(trimmed)
    }

    public static func parseNewThreadLink(query: String) -> Result<NewThreadLink, PromptLinkError> {
        let params = SearchParams(query)
        let prompt: LinkedPrompt?
        switch readPrompt(params) {
        case .success(let value):
            prompt = value
        case .failure(let error):
            return .failure(error)
        }
        if params.contains("pr") {
            guard let raw = params.first("pr"), let pullRequest = parsePullRequest(raw) else {
                return .failure(PromptLinkError("This link names a pull request GOAT cannot read."))
            }
            return .success(.pullRequest(pullRequest, prompt: prompt))
        }
        guard let prompt else {
            return .failure(PromptLinkError("This link has no prompt."))
        }
        let repository: PromptLinkRepository?
        if params.contains("repo") {
            guard let raw = params.first("repo"), let parsed = parseRepository(raw) else {
                return .failure(PromptLinkError("This link names a repository GOAT cannot read."))
            }
            repository = parsed
        } else {
            repository = nil
        }
        return .success(
            .new(
                prompt: prompt,
                repository: repository,
                provider: optionalParam(params, "provider")?.lowercased(),
                model: optionalParam(params, "model")
            )
        )
    }

    public static func parseThreadLinkPrompt(query: String) -> Result<LinkedPrompt?, PromptLinkError> {
        readPrompt(SearchParams(query))
    }

    public static func withoutPromptLinkParams(query: String) -> String {
        var params = SearchParams(query)
        for key in promptLinkParamKeys {
            params.removeAll(named: key)
        }
        let rest = params.serialized()
        return rest.isEmpty ? "" : "?" + rest
    }

    public static func searchFromParams(
        _ params: [String: [String]],
        keys: [String] = promptLinkParamKeys
    ) -> String? {
        var search = SearchParams()
        for key in keys {
            guard let values = params[key], let first = values.first else { continue }
            search.set(key, first)
        }
        let serialized = search.serialized()
        return serialized.isEmpty ? nil : serialized
    }

    public static func buildNewThreadLink(
        prompt: String,
        repository: PromptLinkRepository? = nil,
        provider: String? = nil,
        model: String? = nil,
        origin: String? = nil
    ) -> String {
        var params = SearchParams()
        params.set("prompt", prompt)
        if let repository {
            params.set("repo", repository.fullName)
        }
        if let provider, !provider.isEmpty {
            params.set("provider", provider)
            if let model, !model.isEmpty {
                params.set("model", model)
            }
        }
        let query = params.serialized()
        let suffix = query.isEmpty ? "" : "?" + query
        // RN 'new URL("/new", origin)' throws for a non-URL origin. Only a credential-free http(s) origin with a host
        // builds a web link; anything else opens the app directly, like a missing origin.
        guard let origin, let base = ParsedLink(origin), base.isHTTP, !base.hostname.isEmpty,
              base.username.isEmpty, base.password.isEmpty
        else {
            return deepLink(appPath: "/new" + suffix)
        }
        return base.origin + "/new" + suffix
    }

    public static func appPath(_ value: String, hostedAppURL: String? = nil) -> String? {
        guard let url = ParsedLink(value) else { return nil }
        if isAppScheme(url.scheme) {
            if url.host == "new", url.pathname.isEmpty || url.pathname == "/" {
                return "/new" + url.search
            }
            if url.host == "threads", let thread = threadSegments(url.pathname) {
                return "/" + thread.environment + "/" + thread.thread + url.search
            }
            return nil
        }
        let hostedOrigin = hostedAppURL.flatMap { ParsedLink($0)?.origin }
        guard url.origin == legacyHostedOrigin || (hostedOrigin != nil && url.origin == hostedOrigin) else {
            return nil
        }
        if url.pathname == "/new" {
            return "/new" + url.search
        }
        if SearchParams(url.search).contains("prompt"), let thread = threadSegments(url.pathname) {
            return "/" + thread.environment + "/" + thread.thread + url.search
        }
        return nil
    }

    public static func deepLink(appPath: String, scheme: String = productionScheme) -> String {
        let withoutHash: String
        if let hash = appPath.firstIndex(of: "#") {
            withoutHash = String(appPath[..<hash])
        } else {
            withoutHash = appPath
        }
        let path: String
        let search: String
        if let query = withoutHash.firstIndex(of: "?") {
            path = String(withoutHash[..<query])
            let rawQuery = withoutHash[withoutHash.index(after: query)...]
            search = rawQuery.isEmpty ? "" : "?" + rawQuery
        } else {
            path = withoutHash
            search = ""
        }
        let host = path == "/new" ? "new" : "threads" + path
        return scheme + "://" + host + search
    }

    public static func parseThreadLinkHref(_ href: String) -> String? {
        for protocolName in threadLinkProtocols {
            let prefix = protocolName + "://v1/"
            if href.hasPrefix(prefix) {
                let identifier = jsTrim(String(href.dropFirst(prefix.count)))
                return identifier.isEmpty ? nil : identifier
            }
        }
        return nil
    }

    public static func formatThreadLink(threadID: String, label: String, href: String? = nil) -> String {
        let destinationHref = href ?? "goat-thread://v1/" + threadID
        var cleaned = ""
        for scalar in label.unicodeScalars {
            if scalar == "[" || scalar == "]" || scalar == "\\" || scalar == "\r" || scalar == "\n" {
                cleaned.append(" ")
            } else {
                cleaned.append(Character(scalar))
            }
        }
        var collapsed = ""
        var pendingSpace = false
        for scalar in cleaned.unicodeScalars {
            if isJSWhitespace(scalar) {
                pendingSpace = true
            } else {
                if pendingSpace, !collapsed.isEmpty {
                    collapsed.append(" ")
                }
                pendingSpace = false
                collapsed.append(Character(scalar))
            }
        }
        let text = collapsed.isEmpty ? threadID : collapsed
        let wrapped = destinationHref.contains("(") || destinationHref.contains(")")
        let destination = wrapped ? "<" + destinationHref + ">" : destinationHref
        return "[" + text + "](" + destination + ")"
    }

    public static func trimBareURL(_ candidate: String) -> String {
        var scalars = Array(candidate.unicodeScalars)
        let trailing: Set<UInt32> = [
            Unicode.Scalar(".").value,
            Unicode.Scalar(",").value,
            Unicode.Scalar("!").value,
            Unicode.Scalar("?").value,
            Unicode.Scalar(":").value,
            Unicode.Scalar(";").value,
            Unicode.Scalar("\"").value,
            Unicode.Scalar("]").value,
        ]
        while let last = scalars.last {
            if trailing.contains(last.value) {
                scalars.removeLast()
                continue
            }
            if last == ")" {
                var open = 0
                var close = 0
                for scalar in scalars {
                    if scalar == "(" { open += 1 }
                    if scalar == ")" { close += 1 }
                }
                if close > open {
                    scalars.removeLast()
                    continue
                }
            }
            break
        }
        return String(String.UnicodeScalarView(scalars))
    }

    public static func safeExternalURL(_ raw: String) -> String? {
        if raw.isEmpty || raw.unicodeScalars.contains(where: isForbiddenURLScalar) { return nil }
        guard let url = ParsedLink(raw), url.isHTTP, !url.hostname.isEmpty else { return nil }
        if !url.username.isEmpty || !url.password.isEmpty { return nil }
        return url.href
    }

    public static func resolve(_ link: String, hostedAppURL: String? = nil) -> PromptLinkResolution {
        let trimmed = jsTrim(link)
        if let threadID = parseThreadLinkHref(trimmed) {
            return .resolved(.threadReference(threadID: threadID))
        }
        guard let path = appPath(trimmed, hostedAppURL: hostedAppURL) else {
            return .notHandled
        }
        let route = splitRoute(path)
        if route.path == "/new" {
            switch parseNewThreadLink(query: route.query) {
            case .success(let parsed):
                return .resolved(.newThread(parsed))
            case .failure(let error):
                return .failed(message: error.message)
            }
        }
        if let thread = threadSegments(route.path) {
            switch parseThreadLinkPrompt(query: route.query) {
            case .success(let prompt):
                return .resolved(
                    .threadPrompt(environmentID: thread.environment, threadID: thread.thread, prompt: prompt)
                )
            case .failure(let error):
                return .failed(message: error.message)
            }
        }
        return .notHandled
    }

    public static func notice(
        hiddenCharacters: Int,
        modelUnavailable: Bool = false,
        pullRequestUnavailable: Int? = nil
    ) -> String {
        var lines = [
            hiddenCharacters > 0
                ? GoatL10n.sourceText("This prompt had hidden characters, it may be malicious. They were removed. Read it before you send.")
                : GoatL10n.sourceText("This prompt came from a link. Read it before you send."),
        ]
        if modelUnavailable {
            lines.append(GoatL10n.sourceText("The requested model is not available, so your default is used."))
        }
        if let pullRequestUnavailable {
            lines.append(
                GoatL10n.sourceText("Pull request #\(pullRequestUnavailable) could not be loaded, so this task starts from your default branch.")
            )
        }
        return lines.joined(separator: "\n\n")
    }

    public static func draftAction(currentText: String, prompt: String) -> PromptLinkDraftAction {
        if jsTrim(currentText).isEmpty { return .fill }
        return currentText == prompt ? .keep : .ask
    }
}
