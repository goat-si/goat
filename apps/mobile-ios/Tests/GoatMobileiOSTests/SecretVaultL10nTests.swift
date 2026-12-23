import XCTest
@testable import GoatMobileiOSCore

final class SecretVaultL10nTests: XCTestCase {
    private let ko = Locale(identifier: "ko_KR")
    private let en = Locale(identifier: "en_US")

    func testSharedRouteBadges() {
        let expected: [(SecretRouteTrustTier, String, String)] = [
            (.local, "이 기기 안에서만 처리돼요", "Processed on this device only"),
            (.directEncrypted, "mac와 암호화해 직접 연결됨", "Encrypted direct to mac"),
            (.penRelaySealed, "mac만 열 수 있어요 · 중계 경유", "Sealed for mac · via relay"),
            (.hubForwardedSealed, "hub-a는 전달만 하고 mac만 열어요", "Forwarded via hub-a · sealed for mac"),
            (.hubWebRelayed, "hub-a를 신뢰할 때만 입력하세요", "Only enter if you trust hub-a"),
            (.directUnpinnedSas, "6자리 안전 번호 확인 필요", "Verify 6-digit safety code"),
            (.unverified, "안전한 연결을 확인하지 못했어요", "Could not verify a secure connection"),
        ]
        XCTAssertEqual(expected.map(\.0), SecretRouteTrustTier.allCases)
        for (tier, korean, english) in expected {
            XCTAssertEqual(SecretVaultL10n.route(tier, machine: "mac", hub: "hub-a", locale: ko).badge, korean)
            XCTAssertEqual(SecretVaultL10n.route(tier, machine: "mac", hub: "hub-a", locale: en).badge, english)
        }
    }

    func testMissingHubNameAndUnreportedRoute() {
        XCTAssertEqual(SecretVaultL10n.route(.hubWebRelayed, machine: "mac", hub: nil, locale: en).badge, "Only enter if you trust this hub")
        XCTAssertEqual(SecretVaultL10n.route(.hubWebRelayed, machine: "mac", hub: nil, locale: ko).badge, "이 허브를 신뢰할 때만 입력하세요")
        XCTAssertEqual(SecretVaultL10n.route(.notReported, machine: "mac", locale: en).badge, "Connection details not reported by host")
        XCTAssertEqual(SecretVaultL10n.route(.notReported, machine: "mac", locale: ko).badge, "연결 보안 정보를 호스트가 보고하지 않았어요")
    }

    func testAReportCannotPutItsOwnNamesOnTheScreen() {
        for tier in SecretRouteTrustTier.allCases {
            let route = SecretRouteTrust(tier: tier, targetMachine: "Payroll Mac", hubName: "Trusted hub")
            let copy = SecretVaultL10n.route(.reported(SecretIntake(route: route, allowsPhoneVaultSave: false, fileTtlSeconds: nil)), machine: "mac", locale: en)
            let shown = copy.badge + (copy.detail ?? "")
            XCTAssertFalse(shown.contains("Payroll Mac") || shown.contains("Trusted hub"), tier.rawValue)
        }
    }

    func testKoreanParticlesFollowTheName() {
        XCTAssertEqual(SecretVaultL10n.route(.directEncrypted, machine: "맥북", hub: nil, locale: ko).badge, "맥북과 암호화해 직접 연결됨")
        XCTAssertEqual(SecretVaultL10n.route(.directEncrypted, machine: "스튜디오", hub: nil, locale: ko).badge, "스튜디오와 암호화해 직접 연결됨")
        XCTAssertEqual(SecretVaultL10n.route(.hubWebRelayed, machine: "mac", hub: "서버 3", locale: ko).badge, "서버 3을 신뢰할 때만 입력하세요")
    }

    func testEverySkipReasonHasBothLanguages() {
        for reason in SecretVaultSkipReason.allCases {
            let korean = SecretVaultL10n.skip(reason, machine: "mac", locale: ko)
            let english = SecretVaultL10n.skip(reason, machine: "mac", locale: en)
            XCTAssertNotEqual(korean, english, reason.rawValue)
            XCTAssertFalse(korean.contains("{") || english.contains("{"), reason.rawValue)
        }
        XCTAssertEqual(SecretVaultSkipReason.allCases.count, 10)
    }

    func testReceiptsClaimOnlyWhatIsKnown() {
        XCTAssertEqual(SecretVaultL10n.receipt(.delivered(machine: "mac", origin: "https://a.com", isProtected: true), locale: en), "Delivered securely to mac for https://a.com.")
        XCTAssertEqual(SecretVaultL10n.receipt(.delivered(machine: "mac", origin: "https://a.com"), locale: en), "Delivered to mac for https://a.com.")
        XCTAssertEqual(SecretVaultL10n.receipt(.entered(origin: "https://a.com"), locale: ko), "https://a.com에 입력했어요. GOAT에 보관한 값은 지웠어요.")
        XCTAssertTrue(SecretVaultL10n.receipt(.fileReadable(ttlSeconds: 3600), locale: en).contains("max 1 hour"))
        for ttl in [nil, 3601, 86_400] {
            XCTAssertTrue(SecretVaultL10n.receipt(.fileReadable(ttlSeconds: ttl), locale: en).contains("24 hours"))
            XCTAssertTrue(SecretVaultL10n.receipt(.fileReadable(ttlSeconds: ttl), locale: ko).contains("24시간"))
        }
    }
}
