import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Redactor coverage moved verbatim from the deleted M4C/Wave 7F settings test files (lane s9).
final class DiagnosticsRedactorTests: XCTestCase {
    func testDiagnosticsRedactorScrubsTokensCookiesJWTsQueryParamsEncodedUrlsAndTruncatedKeys() throws {
        let rawInput = """
        Authorization: Bearer ghp_SuperSecretToken1234567890
        {"Authorization": "Basic dXNlcjpwYXNzMTIz", "privateKey": "priv_camel_secret", "pairingCode": "PAIR-CAMEL-1", "sessionId": "sess_camel_99"}
        Basic dXNlcjpwYXNz
        Bearer abcd12
        Cookie: session_id=abc123secretcookie; theme=dark
        Set-Cookie: sid=live_cookie_value_999; HttpOnly
        {"access_token": "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJqdW4ifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c", "api_key": "sk-live-secret-9876543210abcdef", "pairing_code": "PAIR-998877"}
        url=https://alice:superpass@relay.goat.si/ws?token=query_secret_xyz&accessToken=camel_tok_88&route=pen_relay
        pairingUrl=https%3A%2F%2Fhost.goat.si%3Ftoken%3Dnested_secret_777&other=ok
        redirect=https%3A%2F%2Fapp.goat.si%2Fcb%3Ftoken%3Dredirect_secret_123%26api_key%3Dredirect_key_456
        encoded=auth=Bearer%20eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ4In0.abcdef123456
        token%3Dghp_PercentPrefixedSecret12345
        -----begin rsa private key-----
        MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCtruncatedsecret
        """

        let redacted = try DiagnosticsRedactor.safeRedactedExport(rawInput)
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(redacted))

        let forbiddenSubstrings = [
            "ghp_SuperSecretToken1234567890",
            "dXNlcjpwYXNzMTIz",
            "dXNlcjpwYXNz",
            "abcd12",
            "priv_camel_secret",
            "PAIR-CAMEL-1",
            "sess_camel_99",
            "abc123secretcookie",
            "live_cookie_value_999",
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
            "sk-live-secret-9876543210abcdef",
            "PAIR-998877",
            "superpass",
            "query_secret_xyz",
            "camel_tok_88",
            "nested_secret_777",
            "redirect_secret_123",
            "redirect_key_456",
            "eyJhbGciOiJIUzI1NiJ9",
            "ghp_PercentPrefixedSecret12345",
            "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCtruncatedsecret",
        ]
        for secret in forbiddenSubstrings {
            XCTAssertFalse(redacted.contains(secret), "Raw secret leaked into diagnostics export: \(secret)")
        }
        XCTAssertTrue(redacted.contains("[REDACTED]"))
        XCTAssertTrue(redacted.contains("[REDACTED_PRIVATE_KEY]"))
        XCTAssertEqual(
            DiagnosticsRedactor.sanitizeFilename("../../evil/diag-6448.txt"),
            "diag-6448.txt"
        )
        XCTAssertEqual(
            DiagnosticsRedactor.sanitizeFilename(".."),
            DiagnosticsRedactor.defaultExportFilename
        )
    }

    // MARK: - P0-1: DiagnosticsRedactor Secret Leak, Escaped JSON, Residual & Idempotency Coverage

    func testDiagnosticsRedactorScrubsPairCodesSignaturesKeysInJSONQueryAndText() throws {
        let rawInput = """
        {"code": "PAIR-112233", "pair_code": "PC-445566", "pairCode": "PC-778899", "sig": "sig_raw_001", "signature": "signature_raw_002", "key": "raw_key_003", "secret": "raw_sec_004", "token": "raw_tok_005", "password": "raw_pw_006", "cookie": "raw_ck_007"}
        {"pair_code": 849201, "code": 774411}
        url=https://host.goat.si/pair?pair_code=QP_111&pairCode=QP_222&code=QP_333&sig=QP_444&signature=QP_555&key=QP_666&ok=true&status_code=200
        encoded=https%3A%2F%2Fhost.goat.si%2Fpair%3Fpair_code%3DENC_PC_1%26pairCode%3DENC_PC_2%26sig%3DENC_SIG_3%26signature%3DENC_SIG_4
        text pair_code=TXT_PC_1 pairCode=TXT_PC_2 code: TXT_CODE_3 sig=TXT_SIG_4 signature: TXT_SIG_5 key=TXT_KEY_6
        """

        let redacted = try DiagnosticsRedactor.safeRedactedExport(rawInput)
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(redacted))

        let forbiddenSubstrings = [
            "PAIR-112233",
            "PC-445566",
            "PC-778899",
            "sig_raw_001",
            "signature_raw_002",
            "raw_key_003",
            "raw_sec_004",
            "raw_tok_005",
            "raw_pw_006",
            "raw_ck_007",
            "849201",
            "774411",
            "QP_111",
            "QP_222",
            "QP_333",
            "QP_444",
            "QP_555",
            "QP_666",
            "ENC_PC_1",
            "ENC_PC_2",
            "ENC_SIG_3",
            "ENC_SIG_4",
            "TXT_PC_1",
            "TXT_PC_2",
            "TXT_CODE_3",
            "TXT_SIG_4",
            "TXT_SIG_5",
            "TXT_KEY_6",
        ]
        for secret in forbiddenSubstrings {
            XCTAssertFalse(redacted.contains(secret), "Secret leaked after redaction: \(secret)")
        }
        // Safe non-secret parameters and status_code remain intact
        XCTAssertTrue(redacted.contains("ok=true"))
        XCTAssertTrue(redacted.contains("status_code=200"))

        // P2-1: Redaction must be strictly idempotent (repeated redaction must not corrupt markers)
        let redactedTwice = DiagnosticsRedactor.redact(redacted)
        XCTAssertEqual(redactedTwice, redacted)
        XCTAssertFalse(redactedTwice.contains("[REDACTED]]"))
    }

    func testDiagnosticsRedactorHandlesEscapedJSONStringsStructuredJSONAndIndependentResidualChecks() throws {
        // Standalone JSON payload with escaped quotes and nested objects
        let structuredJSON = #"{"outer":{"secret":"abc\"def_leaked_1","pair_code":849201,"sig":"sig\"tail_leaked_2"},"safe":"keep_me"}"#
        XCTAssertTrue(DiagnosticsRedactor.containsResidualSecret(structuredJSON))
        XCTAssertTrue(DiagnosticsRedactor.containsResidualSecret(#"{"code": 774411}"#))
        XCTAssertTrue(DiagnosticsRedactor.containsResidualSecret("pair_code=RAW_CODE_99"))
        XCTAssertTrue(DiagnosticsRedactor.containsResidualSecret("sig=raw_signature_99"))

        let scrubbedJSON = try DiagnosticsRedactor.safeRedactedExport(structuredJSON)
        XCTAssertFalse(scrubbedJSON.contains("abc"))
        XCTAssertFalse(scrubbedJSON.contains("def_leaked_1"))
        XCTAssertFalse(scrubbedJSON.contains("849201"))
        XCTAssertFalse(scrubbedJSON.contains("tail_leaked_2"))
        XCTAssertTrue(scrubbedJSON.contains("keep_me"))
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(scrubbedJSON))
        XCTAssertEqual(DiagnosticsRedactor.redact(scrubbedJSON), scrubbedJSON)

        // Mixed log line containing embedded escaped JSON string + benign HTTP status code
        let embeddedLine = #"event payload={"secret":"first\"second_leaked","token":"tok\"tail_leaked"} HTTP status code: 404 status_code=200"#
        let scrubbedLine = try DiagnosticsRedactor.safeRedactedExport(embeddedLine)
        XCTAssertFalse(scrubbedLine.contains("second_leaked"))
        XCTAssertFalse(scrubbedLine.contains("tail_leaked"))
        XCTAssertTrue(scrubbedLine.contains("HTTP status code: 404"))
        XCTAssertTrue(scrubbedLine.contains("status_code=200"))
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(scrubbedLine))
        XCTAssertEqual(DiagnosticsRedactor.redact(scrubbedLine), scrubbedLine)

        // JSON with non-sensitive keys whose decoded string leaves contain URL userinfo / auth headers
        let leafJSON = #"{"url":"https://leaf_secret_token@relay.goat.si/ws","note":"Authorization: Token leaf_tok_99","safe":"ok"}"#
        XCTAssertTrue(DiagnosticsRedactor.containsResidualSecret(leafJSON))
        let scrubbedLeafJSON = try DiagnosticsRedactor.safeRedactedExport(leafJSON)
        XCTAssertFalse(scrubbedLeafJSON.contains("leaf_secret_token"))
        XCTAssertFalse(scrubbedLeafJSON.contains("leaf_tok_99"))
        XCTAssertTrue(scrubbedLeafJSON.contains("https://[REDACTED]@relay.goat.si/ws"))
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(scrubbedLeafJSON))
        XCTAssertEqual(DiagnosticsRedactor.redact(scrubbedLeafJSON), scrubbedLeafJSON)
    }

    func testDiagnosticsRedactorScrubsSingleTokenURLUserinfo() throws {
        let rawInput = """
        dial https://single_secret_token_99@relay.goat.si/ws
        stream wss://ghp_SingleTokenUserinfo123456@host.local:8443/stream
        pair http://alice:secretpass@192.168.1.42:8443/api
        """

        XCTAssertTrue(DiagnosticsRedactor.containsResidualSecret("https://leaked_single_token@relay.goat.si/ws"))

        let redacted = try DiagnosticsRedactor.safeRedactedExport(rawInput)
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(redacted))
        XCTAssertFalse(redacted.contains("single_secret_token_99"))
        XCTAssertFalse(redacted.contains("ghp_SingleTokenUserinfo123456"))
        XCTAssertFalse(redacted.contains("alice:secretpass"))
        XCTAssertTrue(redacted.contains("https://[REDACTED]@relay.goat.si/ws"))
        XCTAssertTrue(redacted.contains("wss://[REDACTED]@host.local:8443/stream"))
        XCTAssertTrue(redacted.contains("http://[REDACTED]:[REDACTED]@192.168.1.42:8443/api"))
        XCTAssertEqual(DiagnosticsRedactor.redact(redacted), redacted)
    }

    func testDiagnosticsRedactorScrubsNonBearerAuthorizationHeaders() throws {
        let rawInput = """
        Authorization: Basic dXNlcjpwYXNzMTIz
        Authorization: Token tok_non_bearer_12345
        Authorization: Digest username="jun", realm="goat", nonce="dcd98b7102dd2f0e", response="6629fae49393a053"
        Authorization: ApiKey ak_secret_api_key_999
        Authorization: AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20261219/us-east-1/s3/aws4_request
        Proxy-Authorization: CustomScheme custom_secret_val_42
        {"Authorization": "Token json_tok_secret_11", "Proxy-Authorization": "ApiKey json_ak_secret_22"}
        """

        XCTAssertTrue(DiagnosticsRedactor.containsResidualSecret("Authorization: Token leaked_tok_abc123"))
        XCTAssertTrue(DiagnosticsRedactor.containsResidualSecret("Authorization: ApiKey leaked_ak_abc123"))
        XCTAssertTrue(DiagnosticsRedactor.containsResidualSecret("Authorization: Digest username=\"jun\", response=\"deadbeef\""))

        let redacted = try DiagnosticsRedactor.safeRedactedExport(rawInput)
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(redacted))

        let forbiddenSubstrings = [
            "dXNlcjpwYXNzMTIz",
            "tok_non_bearer_12345",
            "dcd98b7102dd2f0e",
            "6629fae49393a053",
            "ak_secret_api_key_999",
            "AKIAIOSFODNN7EXAMPLE",
            "custom_secret_val_42",
            "json_tok_secret_11",
            "json_ak_secret_22",
        ]
        for secret in forbiddenSubstrings {
            XCTAssertFalse(redacted.contains(secret), "Non-Bearer Authorization secret leaked: \(secret)")
        }
        XCTAssertEqual(DiagnosticsRedactor.redact(redacted), redacted)
    }

    func testDiagnosticsRedactorScrubsVendorTailscaleGeminiOpenAIAnthropicGitHubAndGoatTokens() throws {
        let tokens = [
            "tskey-auth-k123456CNTRL-secretTailscaleKey99",
            "tskey-api-k987654CNTRL-anotherTailscaleKey",
            "AIzaSyDaGmWKa4JsXZ-HjGw7ISLn_3namBGewQe",
            "sk-ant-api03-secretAnthropicKey1234567890",
            "sk-proj-secretOpenAIKey1234567890",
            "ghp_SuperSecretGitHubToken1234567890",
            "github_pat_11ABCDEF0123456789_secretToken",
            "goat_live_secretToken987654321",
        ]

        for token in tokens {
            XCTAssertTrue(
                DiagnosticsRedactor.containsResidualSecret("leaked=\(token)"),
                "containsResidualSecret must detect vendor token: \(token)"
            )
            let redacted = try DiagnosticsRedactor.safeRedactedExport("event payload \(token) done")
            XCTAssertFalse(redacted.contains(token), "Vendor token leaked: \(token)")
            XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(redacted))
        }
    }

    func testDiagnosticsRedactorSanitizesExportedFilenamesAgainstTraversalAndSecrets() {
        XCTAssertEqual(
            DiagnosticsRedactor.sanitizeFilename("../../evil/diag-6448.txt"),
            "diag-6448.txt"
        )
        XCTAssertEqual(
            DiagnosticsRedactor.sanitizeFilename("..\\..\\windows\\secret.txt"),
            "secret.txt"
        )
        XCTAssertEqual(
            DiagnosticsRedactor.sanitizeFilename("%2e%2e%2fdiag.txt"),
            DiagnosticsRedactor.defaultExportFilename
        )
        XCTAssertEqual(
            DiagnosticsRedactor.sanitizeFilename(".hidden"),
            DiagnosticsRedactor.defaultExportFilename
        )
        XCTAssertEqual(
            DiagnosticsRedactor.sanitizeFilename(".."),
            DiagnosticsRedactor.defaultExportFilename
        )

        let secretFilename = "diag-tskey-auth-k123456CNTRL-secretTailscaleKey99-goat_live_secretToken9876.txt"
        let sanitized = DiagnosticsRedactor.sanitizeFilename(secretFilename)
        XCTAssertFalse(sanitized.contains("tskey-auth"))
        XCTAssertFalse(sanitized.contains("goat_live_secretToken9876"))
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(sanitized))

        let querySecretFilename = "diag.txt?token=raw_filename_tok_999#frag"
        let sanitizedQuery = DiagnosticsRedactor.sanitizeFilename(querySecretFilename)
        XCTAssertFalse(sanitizedQuery.contains("raw_filename_tok_999"))
        XCTAssertFalse(sanitizedQuery.contains("?"))
        XCTAssertFalse(sanitizedQuery.contains("#"))
    }

    // MARK: - P0-2: Pre-compiled Static Regexes & Fail-Closed Engine Guarantee

    func testDiagnosticsRedactorPrecompilesStaticRegexesAndFailsClosedOnRegexCompilationFailure() {
        XCTAssertFalse(DiagnosticsRedactor.hasCompilationFailure)
        XCTAssertGreaterThan(DiagnosticsRedactor.compiledRuleCount, 0)
        XCTAssertGreaterThan(DiagnosticsRedactor.compiledResidualPatternCount, 0)

        let brokenRule = DiagnosticsRedactor.CompiledRedactionRule(
            pattern: "[unclosed-regex-group",
            replacement: "[REDACTED]",
            options: []
        )
        let brokenResidual = DiagnosticsRedactor.CompiledResidualPattern(
            pattern: "[unclosed-residual",
            options: []
        )

        let rawSecret = "Authorization: Bearer super_secret_raw_token_12345"

        let failedRedaction = DiagnosticsRedactor.redact(rawSecret, using: [brokenRule])
        XCTAssertEqual(failedRedaction, DiagnosticsRedactor.failClosedRedactionMarker)
        XCTAssertFalse(failedRedaction.contains("super_secret_raw_token_12345"))

        XCTAssertTrue(DiagnosticsRedactor.containsResidualSecret("clean text", using: [brokenResidual]))

        XCTAssertThrowsError(
            try DiagnosticsRedactor.safeRedactedExport(
                rawSecret,
                usingRules: [brokenRule],
                residualPatterns: []
            )
        ) { error in
            guard case DiagnosticsRedactionError.redactionFailed = error else {
                XCTFail("Expected DiagnosticsRedactionError.redactionFailed, got \(error)")
                return
            }
        }

        XCTAssertThrowsError(
            try DiagnosticsRedactor.safeRedactedExport(
                "clean text",
                usingRules: [],
                residualPatterns: [brokenResidual]
            )
        ) { error in
            guard case DiagnosticsRedactionError.redactionFailed = error else {
                XCTFail("Expected DiagnosticsRedactionError.redactionFailed, got \(error)")
                return
            }
        }
    }
}
