import XCTest
@testable import GoatMobileiOSCore

final class ComposerSecretScannerTests: XCTestCase {
    /// Built at run time, so the source holds no key.
    private func body(_ length: Int) -> String {
        String((0..<length).map { Array("aB3dE5gH7jK9mN2pQ4rS6tU8")[$0 % 24] })
    }

    private func value(_ text: String, _ match: ComposerSecretScanner.Match) -> String { String(text[match.range]) }

    private func samples() -> [(rule: String, name: String, key: String)] {
        let upper = String(body(40).uppercased().prefix(16))
        return [
            ("openai-style-key", "API_KEY", "sk-" + body(16)), ("github-token", "GITHUB_TOKEN", "ghp_" + body(20)),
            ("github-pat", "GITHUB_PAT", "github_pat_" + body(20)), ("gitlab-token", "GITLAB_TOKEN", "glpat-" + body(20) + ".01.x"),
            ("xai-api-key", "XAI_API_KEY", "xai-" + body(20)), ("google-api-key", "GOOGLE_API_KEY", "AIza" + body(35)),
            ("google-aq-key", "GOOGLE_API_KEY", "AQ." + body(20)), ("google-oauth-token", "GOOGLE_OAUTH_TOKEN", "ya29.a0." + body(20)),
            ("slack-token", "SLACK_TOKEN", "xoxb-" + body(10)), ("goat-mcp-token", "GOAT_MCP_TOKEN", "goat_mcp_" + body(20)),
            ("goat-share-token", "GOAT_SHARE_TOKEN", "g2s1." + body(6) + "." + body(6)), ("aws-access-key", "AWS_ACCESS_KEY", "AKIA" + upper),
            ("goat-public-webhook-token", "GOAT_WEBHOOK_TOKEN", "whpub_" + body(20)), ("stripe-key", "STRIPE_KEY", "sk_live_" + body(20)), ("huggingface-token", "HF_TOKEN", "hf_" + body(20)),
            ("npm-token", "NPM_TOKEN", "npm_" + body(20)), ("pypi-token", "PYPI_TOKEN", "pypi-" + body(20)),
            ("groq-api-key", "GROQ_API_KEY", "gsk_" + body(20)), ("perplexity-api-key", "PERPLEXITY_API_KEY", "pplx-" + body(20)),
            ("linear-api-key", "LINEAR_API_KEY", "lin_api_" + body(20)), ("jwt", "JWT_TOKEN", "eyJ" + body(8) + "." + body(8) + "." + body(8)),
        ]
    }

    func testEveryTokenRuleFindsExactlyTheKeyNextToHangulAndEmoji() {
        for (rule, name, key) in samples() {
            for text in [key, "이 키 \(key) 를 써줘", "🔑\(key)\n끝", "키는\(key)"] {
                let found = ComposerSecretScanner.matches(in: text)
                XCTAssertEqual(found.map(\.ruleID), [rule], rule)
                XCTAssertEqual(found.first.map { value(text, $0) }, key, rule)
                XCTAssertEqual(found.first?.suggestedName, name)
            }
            XCTAssertEqual(ComposerSecretScanner.matches(in: "Authorization: Bearer \(key)").map(\.ruleID), [rule], rule)
        }
    }

    func testShortTokensAndPlainTextAreLeftAlone() {
        for text in ["", "sk-loading", "AIza" + body(34), "AQ." + body(19), "AKIA123", "task-" + body(20), "안녕하세요 배포해줘", "eyJ", "-----BEGIN CERTIFICATE-----"] {
            XCTAssertFalse(ComposerSecretScanner.containsSecret(text), text)
        }
    }

    /// The shared fixtures decide for every token rule this scanner has.
    func testSharedRedactionFixturesAgree() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../../../packages/secret-redaction").standardized
        let rules = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: root.appendingPathComponent("rules.json"))) as? [String: Any])
        let fixtures = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: root.appendingPathComponent("fixtures.json"))) as? [String: Any])
        let supported = Set(samples().map(\.rule)).union(["pem-private-key-block", "pem-private-key-header"]).subtracting(["google-aq-key"])
        let patterns = try XCTUnwrap(rules["text"] as? [[String: Any]]).compactMap { rule -> (String, NSRegularExpression)? in
            guard let id = rule["id"] as? String, supported.contains(id), let pattern = rule["pattern"] as? String else { return nil }
            return (id, try NSRegularExpression(pattern: pattern))
        }
        XCTAssertEqual(patterns.count, supported.count)
        var hits = 0
        for entry in try XCTUnwrap(fixtures["texts"] as? [[String: Any]]) {
            let input = (entry["input"] as? String) ?? (entry["inputParts"] as? [String] ?? []).joined()
            let expected = patterns.contains { $0.1.firstMatch(in: input, range: NSRange(input.startIndex..., in: input)) != nil }
            let found = ComposerSecretScanner.matches(in: input).contains { supported.contains($0.ruleID) }
            if expected {
                hits += 1
                XCTAssertTrue(ComposerSecretScanner.containsSecret(input), "missed: \(input.prefix(60))")
            } else {
                XCTAssertFalse(found, "extra: \(input.prefix(60))")
            }
        }
        XCTAssertGreaterThan(hits, 20)
    }

    func testAssignmentsUseTheVariableNameAndSkipPublicOnes() {
        let key = "sk-" + body(20)
        for text in ["OPENAI_KEY=\(key)", "export OPENAI_KEY = \"\(key)\"", "OPENAI_KEY='\(key)' npm start"] {
            let found = ComposerSecretScanner.matches(in: text)
            XCTAssertEqual(found.map(\.suggestedName), ["OPENAI_KEY"], text)
            XCTAssertEqual(found.first.map { value(text, $0) }, key)
        }
        XCTAssertEqual(ComposerSecretScanner.matches(in: "DB_PASSWORD=correct-horse").map(\.suggestedName), ["DB_PASSWORD"])
        for text in ["VITE_API_KEY=\(key)", "NEXT_PUBLIC_TOKEN=\"\(key)\"", "API_KEY=<your-api-key>", "API_KEY=$OTHER_KEY", "API_KEY=[secret:API_KEY]",
                     "API_KEY=vault:API_KEY", "token = getToken()", "if token == expected_1", "https://a.com/?token=abcdef123456", "API_KEY=process.env.KEY"] {
            XCTAssertFalse(ComposerSecretScanner.containsSecret(text), text)
        }
        XCTAssertEqual(ComposerSecretScanner.matches(in: "VITE_A_KEY=\(key)\nB_KEY=\(key)").map(\.suggestedName), ["B_KEY"])
    }

    func testPasswordsInAddressesAndJSON() {
        let address = "postgres://app:" + body(9) + "@db.example.com/main"
        XCTAssertEqual(ComposerSecretScanner.replacingSecrets(in: address) { $0.suggestedName }, "postgres://app:URL_PASSWORD@db.example.com/main")
        let pair = #"{"apiKey": "\#(body(12))", "count": 3}"#
        XCTAssertEqual(ComposerSecretScanner.replacingSecrets(in: pair) { $0.suggestedName }, #"{"apiKey": "apiKey", "count": 3}"#)
        for text in ["https://a.com:8080/x@y", "https://a.com/a:b@c", "ssh://git@github.com/x", "postgres://app:$PASS@db", #"{"token": 3}"#,
                     #"{"apiKey": "<your key here>"}"#, #"{"title": "a long title 123"}"#, "12:30 회의"] {
            XCTAssertFalse(ComposerSecretScanner.containsSecret(text), text)
        }
    }

    func testOrdinaryWordsStayInSavedDrafts() {
        for text in ["npm_config_registry", "hf_transformers", "pypi-publish", "sk-loading", "pypi-server2", "Compare xai-grok-4",
                     "xai-grok-4-fast-reasoning", "http://localhost:8080", "http://localhost:PORT", "http://localhost:3000이야",
                     "http://localhost:18789.", "http://localhost:포트번호예요", "https://a.com:443/x"] {
            XCTAssertEqual(ComposerSecretScanner.redactedForStorage(text), text)
            XCTAssertFalse(ComposerSecretScanner.containsSecret(text), text)
        }
        XCTAssertEqual(ComposerSecretScanner.redactedForStorage("postgres://app:hunter2x"), "postgres://app:URL_PASSWORD")
    }

    func testAKeyIsNeverUsedAsAName() {
        let key = "sk-" + body(20), other = "ghp_" + body(20)
        let found = ComposerSecretScanner.matches(in: "\(other)=\(key)")
        XCTAssertFalse(found.map(\.suggestedName).contains { $0.contains(body(10)) })
        XCTAssertTrue(ComposerSecretScanner.looksLikeSecret(key))
        XCTAssertFalse(ComposerSecretScanner.isValidName(other))
        XCTAssertFalse(ComposerSecretScanner.isValidName(body(40)))
        XCTAssertTrue(ComposerSecretScanner.isValidName("OPENAI_API_KEY"))
        XCTAssertFalse(ComposerSecretScanner.isValidName("1KEY"))
        XCTAssertFalse(ComposerSecretScanner.isValidName("키"))
    }

    func testSeveralKeysGetDifferentNamesWithoutTheirCharacters() {
        let text = "sk-" + body(20) + " and sk-" + body(24)
        XCTAssertEqual(ComposerSecretScanner.matches(in: text).map(\.suggestedName), ["API_KEY", "API_KEY_2"])
        XCTAssertEqual(ComposerSecretScanner.replacingSecrets(in: text) { $0.suggestedName }, "API_KEY and API_KEY_2")
    }

    func testPrivateKeysAreTakenWhole() {
        let line = body(64), marker = "PRIVATE" + " KEY-----"
        let block = "-----BEGIN RSA \(marker)\nProc-Type: 4,ENCRYPTED\n\n\(line)\n\(line)\n-----END RSA \(marker)"
        XCTAssertEqual(ComposerSecretScanner.replacingSecrets(in: "키:\n\(block)\n끝") { $0.suggestedName }, "키:\nPRIVATE_KEY\n끝")
        let cut = "-----BEGIN \(marker)\n\(line)\n\(line)"
        XCTAssertEqual(ComposerSecretScanner.replacingSecrets(in: cut) { $0.suggestedName }, "PRIVATE_KEY")
    }

    func testTypingAKeyNeverStoresMoreThanAFewCharactersOfIt() {
        for (rule, _, key) in samples() where rule != "goat-share-token" {
            for length in 1...key.count {
                let typed = String(key.prefix(length))
                let stored = ComposerSecretScanner.redactedForStorage("메모 " + typed)
                let prefixLength = key.count - (key.range(of: body(6)).map { key.distance(from: $0.lowerBound, to: key.endIndex) } ?? 0)
                if length >= prefixLength + 8 {
                    XCTAssertFalse(stored.contains(key.prefix(prefixLength + 6)), "\(rule) at \(length)")
                }
            }
        }
        XCTAssertEqual(ComposerSecretScanner.redactedForStorage("안녕 sk-1"), "안녕 sk-1")
    }

    func testTimeGrowsWithTheTextOnly() {
        let patterns = ["sk-a ", "eyJaaaaa.", "-----BEGIN PRIVATE" + " KEY-----\nAAAA\n", "a=", "token=", "API_KEY = ", "Bearer ", "xoxb-", "ya29.a.", "a://a:", "\"token\":\"a", "https://"]
        for pattern in patterns {
            func best(_ size: Int) -> Double {
                let text = String(repeating: pattern, count: size / pattern.utf8.count)
                return (0..<3).map { _ in
                    let start = ContinuousClock.now
                    _ = ComposerSecretScanner.matches(in: text)
                    return Double((ContinuousClock.now - start).components.attoseconds) / 1e18 + Double((ContinuousClock.now - start).components.seconds)
                }.min() ?? 0
            }
            // 8 times the text: about 8 times the time, where a rescan would take 64 times. The rest is room for a busy machine.
            let small = best(4 * 1024), large = best(32 * 1024)
            XCTAssertLessThan(large, max(small, 0.0002) * 32, pattern)
        }
    }
}
