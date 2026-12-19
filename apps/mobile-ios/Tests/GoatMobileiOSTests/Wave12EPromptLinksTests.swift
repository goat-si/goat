import Foundation
import XCTest
@testable import GoatMobileiOSCore

// Wave 12E-iOS: prompt links (RN promptLinks.ts, threadLinks.ts, safeHttpUrl.ts, markdown bare URL end).
final class Wave12EPromptLinksTests: XCTestCase, Wave12EFixtures {
    // MARK: - Prompt links

    func testSanitizeRemovesTheExactHiddenSetAndKeepsEmojiJoiners() {
        var prompt = PromptLinksResolver.sanitize("Fix\u{200B} the bug\u{202E}")
        XCTAssertEqual(prompt, LinkedPrompt(text: "Fix the bug", hiddenCharacters: 2))
        prompt = PromptLinksResolver.sanitize("a\r\nb\rc\u{2028}d\u{2029}e")
        XCTAssertEqual(prompt, LinkedPrompt(text: "a\nb\nc\nd\ne", hiddenCharacters: 0))
        XCTAssertEqual(PromptLinksResolver.sanitize("👨\u{200D}👩\u{200D}👧 family"), LinkedPrompt(text: "👨\u{200D}👩\u{200D}👧 family", hiddenCharacters: 0))
        XCTAssertEqual(PromptLinksResolver.sanitize("❤\u{FE0F}\u{200D}🔥"), LinkedPrompt(text: "❤\u{FE0F}\u{200D}🔥", hiddenCharacters: 0))
        XCTAssertEqual(PromptLinksResolver.sanitize("a\u{200D}b").hiddenCharacters, 1)
        XCTAssertEqual(PromptLinksResolver.sanitize("👍\u{200D}b").hiddenCharacters, 1)
        XCTAssertEqual(PromptLinksResolver.sanitize("\u{200D}👍").hiddenCharacters, 1)
        let hidden = "\u{0000}\u{0008}\u{000B}\u{001F}\u{007F}\u{009F}\u{00AD}\u{034F}\u{061C}\u{115F}\u{1160}\u{17B4}\u{180B}\u{200C}\u{200E}\u{202A}\u{2060}\u{206F}\u{3164}\u{FE00}\u{FEFF}\u{FFA0}\u{FFF0}\u{1BCA0}\u{1D173}\u{E0041}\u{E0FFF}"
        XCTAssertEqual(PromptLinksResolver.sanitize("ok" + hidden), LinkedPrompt(text: "ok", hiddenCharacters: hidden.unicodeScalars.count))
        // Tab, newline and ordinary format-free text stay.
        XCTAssertEqual(PromptLinksResolver.sanitize("  a\tb\n  "), LinkedPrompt(text: "a\tb", hiddenCharacters: 0))
        XCTAssertEqual(PromptLinksResolver.sanitize("\u{FE0E}x").hiddenCharacters, 0, "U+FE0E is outside FE00-FE0D")
    }

    func testPromptLimitsAndHiddenOnlyPromptsAreRefused() {
        let limit = String(repeating: "a", count: 8_000)
        if case .success(let link) = PromptLinksResolver.parseNewThreadLink(query: "prompt=" + limit) {
            XCTAssertEqual(link, .new(prompt: LinkedPrompt(text: limit, hiddenCharacters: 0), repository: nil, provider: nil, model: nil))
        } else {
            XCTFail("8,000 characters open")
        }
        XCTAssertEqual(
            PromptLinksResolver.parseNewThreadLink(query: "prompt=" + limit + "a"),
            .failure(PromptLinkError("This prompt is longer than 8,000 characters, so GOAT did not open it."))
        )
        XCTAssertEqual(
            PromptLinksResolver.parseNewThreadLink(query: "prompt=%E2%80%8B%20"),
            .failure(PromptLinkError("This prompt had only hidden characters, so it may be malicious. GOAT did not open it."))
        )
        XCTAssertEqual(PromptLinksResolver.parseNewThreadLink(query: "repo=goat-si/goat"), .failure(PromptLinkError("This link has no prompt.")))
        XCTAssertEqual(PromptLinksResolver.parseNewThreadLink(query: "prompt=+++"), .failure(PromptLinkError("This link has no prompt.")))
    }

    func testRepositoryAndPullRequestForms() {
        XCTAssertEqual(PromptLinksResolver.parseRepository("https://www.github.com/goat-si/goat/"), PromptLinkRepository(owner: "goat-si", name: "goat"))
        XCTAssertEqual(PromptLinksResolver.parseRepository(" goat-si/goat.GIT "), PromptLinkRepository(owner: "goat-si", name: "goat"))
        XCTAssertNil(PromptLinksResolver.parseRepository("../etc"))
        XCTAssertNil(PromptLinksResolver.parseRepository("goat-si/..."))
        XCTAssertNil(PromptLinksResolver.parseRepository("-bad/x"))
        XCTAssertNil(PromptLinksResolver.parseRepository("https://gitlab.com/goat-si/goat"))
        XCTAssertNil(PromptLinksResolver.parseRepository("https://user:pw@github.com/goat-si/goat"))
        let pr = PromptLinkPullRequest(repository: PromptLinkRepository(owner: "goat-si", name: "goat"), number: 42)
        XCTAssertEqual(PromptLinksResolver.parsePullRequest("goat-si/goat/42"), pr)
        XCTAssertEqual(PromptLinksResolver.parsePullRequest("goat-si/goat#42"), pr)
        XCTAssertEqual(PromptLinksResolver.parsePullRequest("https://github.com/goat-si/goat/pull/42/files"), pr)
        XCTAssertNil(PromptLinksResolver.parsePullRequest("goat-si/goat#0"))
        XCTAssertNil(PromptLinksResolver.parsePullRequest("goat-si/goat#99999999999999999999"))
        XCTAssertEqual(pr.url, "https://github.com/goat-si/goat/pull/42")
    }

    func testNewThreadLinkParsing() {
        XCTAssertEqual(
            PromptLinksResolver.parseNewThreadLink(query: "prompt=Fix+it&repo=https%3A%2F%2Fgithub.com%2Fgoat-si%2Fgoat.git&provider=+Codex+&model=+gpt-6+"),
            .success(.new(prompt: LinkedPrompt(text: "Fix it", hiddenCharacters: 0), repository: PromptLinkRepository(owner: "goat-si", name: "goat"), provider: "codex", model: "gpt-6"))
        )
        XCTAssertEqual(
            PromptLinksResolver.parseNewThreadLink(query: "prompt=x&model=Opus"),
            .success(.new(prompt: LinkedPrompt(text: "x", hiddenCharacters: 0), repository: nil, provider: nil, model: "Opus")),
            "Parse keeps a model without a provider"
        )
        XCTAssertEqual(
            PromptLinksResolver.parseNewThreadLink(query: "pr=goat-si%2Fgoat%2342&prompt=Review&repo=..%2Fetc&provider=codex"),
            .success(.pullRequest(PromptLinkPullRequest(repository: PromptLinkRepository(owner: "goat-si", name: "goat"), number: 42), prompt: LinkedPrompt(text: "Review", hiddenCharacters: 0)))
        )
        XCTAssertEqual(
            PromptLinksResolver.parseNewThreadLink(query: "pr=goat-si/goat/7"),
            .success(.pullRequest(PromptLinkPullRequest(repository: PromptLinkRepository(owner: "goat-si", name: "goat"), number: 7), prompt: nil))
        )
        XCTAssertEqual(PromptLinksResolver.parseNewThreadLink(query: "pr=nope&prompt=x"), .failure(PromptLinkError("This link names a pull request GOAT cannot read.")))
        XCTAssertEqual(PromptLinksResolver.parseNewThreadLink(query: "prompt=x&repo=..%2Fetc"), .failure(PromptLinkError("This link names a repository GOAT cannot read.")))
        XCTAssertEqual(PromptLinksResolver.parseThreadLinkPrompt(query: "prompt=Fix+it"), .success(LinkedPrompt(text: "Fix it", hiddenCharacters: 0)))
        XCTAssertEqual(PromptLinksResolver.parseThreadLinkPrompt(query: "panel=diff"), .success(nil))
        XCTAssertEqual(PromptLinksResolver.withoutPromptLinkParams(query: "prompt=x&panel=diff&model=m"), "?panel=diff")
        XCTAssertEqual(PromptLinksResolver.withoutPromptLinkParams(query: "prompt=x"), "")
    }

    func testRouteParamsRoundTripAndBuiltLinksParseBack() throws {
        let search = try XCTUnwrap(
            PromptLinksResolver.searchFromParams([
                "prompt": ["Fix the bug & add tests = done?"],
                "repo": ["goat-si/goat", "ignored/second"],
                "provider": ["codex"],
                "screen": ["NewTask"],
            ])
        )
        XCTAssertEqual(
            PromptLinksResolver.parseNewThreadLink(query: search),
            .success(.new(prompt: LinkedPrompt(text: "Fix the bug & add tests = done?", hiddenCharacters: 0), repository: PromptLinkRepository(owner: "goat-si", name: "goat"), provider: "codex", model: nil))
        )
        XCTAssertNil(PromptLinksResolver.searchFromParams([:]))
        XCTAssertNil(PromptLinksResolver.searchFromParams(["screen": ["NewTask"]]))

        let link = PromptLinksResolver.buildNewThreadLink(prompt: "Swear count & rating?", repository: PromptLinkRepository(owner: "goat-si", name: "goat"), model: "gpt-6")
        XCTAssertTrue(link.hasPrefix("goat2://new?"), link)
        XCTAssertFalse(link.contains("model="), "A model without a provider is not written")
        let query = String(link.dropFirst("goat2://new?".count))
        XCTAssertEqual(
            PromptLinksResolver.parseNewThreadLink(query: query),
            .success(.new(prompt: LinkedPrompt(text: "Swear count & rating?", hiddenCharacters: 0), repository: PromptLinkRepository(owner: "goat-si", name: "goat"), provider: nil, model: nil))
        )
        let hosted = PromptLinksResolver.buildNewThreadLink(prompt: "Hi", provider: "codex", model: "gpt-6", origin: "https://goat.example")
        XCTAssertTrue(hosted.hasPrefix("https://goat.example/new?"), hosted)
        XCTAssertTrue(hosted.contains("model=gpt-6"))
        XCTAssertEqual(PromptLinksResolver.deepLink(appPath: "/new?prompt=x"), "goat2://new?prompt=x")
        XCTAssertEqual(PromptLinksResolver.deepLink(appPath: "/env-1/thr_1?prompt=x", scheme: "goat2-dev"), "goat2-dev://threads/env-1/thr_1?prompt=x")
    }

    func testAppPathSchemeAndHostAllowlist() {
        XCTAssertEqual(PromptLinksResolver.appPath("goat2://new?prompt=x"), "/new?prompt=x")
        XCTAssertEqual(PromptLinksResolver.appPath("goat2://new/?prompt=x"), "/new?prompt=x")
        XCTAssertEqual(PromptLinksResolver.appPath("goat2-dev://threads/env-1/thr_1?prompt=x"), "/env-1/thr_1?prompt=x")
        XCTAssertEqual(PromptLinksResolver.appPath("goat2-preview://threads/env-1/thr_1/"), "/env-1/thr_1")
        XCTAssertEqual(PromptLinksResolver.appPath("goat://new"), "/new")
        XCTAssertEqual(PromptLinksResolver.appPath("goat-dev://new"), "/new")
        XCTAssertEqual(PromptLinksResolver.appPath("t3code://new?prompt=x"), "/new?prompt=x")
        XCTAssertEqual(PromptLinksResolver.appPath("t3code-dev://new"), "/new")
        XCTAssertNil(PromptLinksResolver.appPath("goat3://new"))
        XCTAssertNil(PromptLinksResolver.appPath("goat2://settings"))
        XCTAssertNil(PromptLinksResolver.appPath("goat2://app/index.html"))
        XCTAssertNil(PromptLinksResolver.appPath("goat2://threads/only-one"))
        XCTAssertEqual(PromptLinksResolver.appPath("https://app.t3.codes/new?prompt=x"), "/new?prompt=x")
        XCTAssertEqual(PromptLinksResolver.appPath("https://app.t3.codes/env-1/thr_1?prompt=x"), "/env-1/thr_1?prompt=x")
        XCTAssertNil(PromptLinksResolver.appPath("https://app.t3.codes/env-1/thr_1"), "A hosted thread path needs a prompt")
        XCTAssertNil(PromptLinksResolver.appPath("https://app.t3.codes/settings"))
        XCTAssertNil(PromptLinksResolver.appPath("https://evil.test/new?prompt=x"))
        XCTAssertNil(PromptLinksResolver.appPath("http://app.t3.codes/new"), "The origin includes the scheme")
        XCTAssertEqual(PromptLinksResolver.appPath("https://goat.example/new", hostedAppURL: "https://goat.example/app"), "/new")
        XCTAssertNil(PromptLinksResolver.appPath("javascript:alert(1)"))
        XCTAssertNil(PromptLinksResolver.appPath("not a url"))
    }

    func testThreadLinksAreParsedVerbatimAndFormattedWithoutOrphanParentheses() {
        XCTAssertEqual(PromptLinksResolver.parseThreadLinkHref("goat-thread://v1/thr_1"), "thr_1")
        XCTAssertEqual(PromptLinksResolver.parseThreadLinkHref("t3-thread://v1/thr_2"), "thr_2")
        XCTAssertEqual(PromptLinksResolver.parseThreadLinkHref("goat-thread://v1/thr%201"), "thr%201", "Ids are not percent-decoded")
        XCTAssertNil(PromptLinksResolver.parseThreadLinkHref("goat-thread://v1/   "))
        XCTAssertNil(PromptLinksResolver.parseThreadLinkHref("goat-thread://v2/thr_1"))
        XCTAssertNil(PromptLinksResolver.parseThreadLinkHref("goat://threads/thr_1"))
        XCTAssertEqual(PromptLinksResolver.formatThreadLink(threadID: "thr_1", label: "Fix [x]\nnow"), "[Fix x now](goat-thread://v1/thr_1)")
        XCTAssertEqual(PromptLinksResolver.formatThreadLink(threadID: "thr_1", label: "  "), "[thr_1](goat-thread://v1/thr_1)")
        XCTAssertEqual(PromptLinksResolver.formatThreadLink(threadID: "thr_(1)", label: "A"), "[A](<goat-thread://v1/thr_(1)>)")
        XCTAssertEqual(
            PromptLinksResolver.formatThreadLink(threadID: "thr_1", label: "Docs", href: "https://example.com/a_(b)"),
            "[Docs](<https://example.com/a_(b)>)"
        )
    }

    func testBareURLEndsBeforeTrailingPunctuationAndAnUnmatchedParenthesis() {
        let urls = [
            "https://x.com/dimasike_",
            "http://example.com/name__",
            "https://example.com/a_(b)_",
            "https://example.com/?name=value_",
            "https://example.com/name~",
            "https://example.com/name_~",
            "https://example.com/name-",
            "https://example.com/name/",
            "https://example.com/name%5F",
        ]
        for url in urls {
            for punctuation in ["", ".", ",", "!", "?", ":", ";", ")", "]", "\""] {
                XCTAssertEqual(PromptLinksResolver.trimBareURL(url + punctuation), url, url + punctuation)
            }
        }
        XCTAssertEqual(PromptLinksResolver.trimBareURL("https://example.com/a(b)"), "https://example.com/a(b)")
        XCTAssertEqual(PromptLinksResolver.trimBareURL("https://example.com/a))."), "https://example.com/a")
        XCTAssertEqual(PromptLinksResolver.trimBareURL("https://example.com/a'"), "https://example.com/a'", "Apostrophes are not peeled")
    }

    func testSafeExternalURLAllowsOnlyCredentialFreeHTTP() {
        XCTAssertEqual(PromptLinksResolver.safeExternalURL("https://Example.COM"), "https://example.com/")
        XCTAssertEqual(PromptLinksResolver.safeExternalURL("http://example.com/a?b=c#d"), "http://example.com/a?b=c#d")
        for unsafe in [
            "",
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "data:text/html,<script>1</script>",
            "file:///etc/passwd",
            "vbscript:msgbox(1)",
            "mailto:a@example.com",
            "tel:123",
            "goat2://new?prompt=x",
            "https://user:pw@example.com/",
            "https://user@example.com/",
            "https://example.com/a b",
            "https://example.com/\u{0007}",
            " https://example.com",
            "//example.com/a",
            "https:///path",
            "/relative",
        ] {
            XCTAssertNil(PromptLinksResolver.safeExternalURL(unsafe), unsafe)
        }
    }

    func testResolveRoutesEveryLinkKind() {
        XCTAssertEqual(
            PromptLinksResolver.resolve("  goat2://new?prompt=Fix+it  "),
            .resolved(.newThread(.new(prompt: LinkedPrompt(text: "Fix it", hiddenCharacters: 0), repository: nil, provider: nil, model: nil)))
        )
        XCTAssertEqual(PromptLinksResolver.resolve("goat-thread://v1/thr_9"), .resolved(.threadReference(threadID: "thr_9")))
        XCTAssertEqual(
            PromptLinksResolver.resolve("goat2://threads/env-1/thr_1?prompt=Hi"),
            .resolved(.threadPrompt(environmentID: "env-1", threadID: "thr_1", prompt: LinkedPrompt(text: "Hi", hiddenCharacters: 0)))
        )
        XCTAssertEqual(PromptLinksResolver.resolve("goat2://threads/env-1/thr_1"), .resolved(.threadPrompt(environmentID: "env-1", threadID: "thr_1", prompt: nil)))
        XCTAssertEqual(PromptLinksResolver.resolve("goat2://new?repo=goat-si/goat"), .failed(message: "This link has no prompt."))
        XCTAssertEqual(PromptLinksResolver.resolve("https://evil.test/new?prompt=x"), .notHandled)
        XCTAssertEqual(PromptLinksResolver.resolve("javascript:alert(1)"), .notHandled)
        XCTAssertEqual(PromptLinksResolver.resolve("goat3://new?prompt=x"), .notHandled)
        XCTAssertEqual(
            PromptLinksResolver.resolve("https://goat.example/new?prompt=x", hostedAppURL: "https://goat.example"),
            .resolved(.newThread(.new(prompt: LinkedPrompt(text: "x", hiddenCharacters: 0), repository: nil, provider: nil, model: nil)))
        )
    }

    func testNoticeAndDraftActions() {
        XCTAssertEqual(PromptLinksResolver.noticeTitle, "Prompt from a link")
        XCTAssertEqual(PromptLinksResolver.notice(hiddenCharacters: 0), "This prompt came from a link. Read it before you send.")
        XCTAssertEqual(
            PromptLinksResolver.notice(hiddenCharacters: 2, modelUnavailable: true, pullRequestUnavailable: 42),
            "This prompt had hidden characters, it may be malicious. They were removed. Read it before you send.\n\nThe requested model is not available, so your default is used.\n\nPull request #42 could not be loaded, so this task starts from your default branch."
        )
        XCTAssertEqual(PromptLinksResolver.draftAction(currentText: "  \n", prompt: "Fix it"), .fill)
        XCTAssertEqual(PromptLinksResolver.draftAction(currentText: "Fix it", prompt: "Fix it"), .keep)
        XCTAssertEqual(PromptLinksResolver.draftAction(currentText: "Mine", prompt: "Fix it"), .ask)
    }

    func testBuiltLinksOnlyUseACredentialFreeHTTPOrigin() {
        let unsafe = PromptLinksResolver.buildNewThreadLink(prompt: "Hi", origin: "javascript:alert(1)")
        XCTAssertTrue(unsafe.hasPrefix("goat2://new?"), unsafe)
        let credentialed = PromptLinksResolver.buildNewThreadLink(prompt: "Hi", origin: "https://user:pw@goat.example")
        XCTAssertFalse(credentialed.contains("user"), credentialed)
        XCTAssertTrue(credentialed.hasPrefix("goat2://new?"), credentialed)
        XCTAssertTrue(PromptLinksResolver.buildNewThreadLink(prompt: "Hi", origin: "https://goat.example/app").hasPrefix("https://goat.example/new?"))
    }

}
