import Foundation

/// Copy of the secret screens. Route, skip and receipt lines are the text shared with web and Android.
enum SecretVaultL10n {
    /// Korean comes from the code, because its particle depends on the name before it and a catalog entry cannot choose one.
    /// Every other language comes from the catalog.
    static func pick(_ ko: String, _ en: GoatL10nSourceText, _ locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.isKoreanLocale(locale) ? ko : GoatL10n.sourceText(en, locale: locale)
    }

    /// The same for English that has another meaning elsewhere in the app.
    static func pick(_ ko: String, _ en: GoatL10nSourceText, context: String) -> String {
        GoatL10n.isKoreanLocale() ? ko : GoatL10n.sourceTextInContext(context, en)
    }

    /// For text that is translated already. It is generic because Swift would prefer a plain String here for a literal, and
    /// the literal would then never reach the catalog.
    @_disfavoredOverload
    static func pick(_ ko: String, _ translated: some StringProtocol, _ locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.isKoreanLocale(locale) ? ko : String(translated)
    }

    /// The Korean particle after a name: 맥북과, 스튜디오와. Latin names keep the shared text's form.
    static func particle(_ name: String, _ afterVowel: String, _ afterConsonant: String) -> String {
        guard let last = name.unicodeScalars.last?.value else { return afterVowel }
        let endsInConsonant = (0xAC00...0xD7A3).contains(last) ? (last - 0xAC00) % 28 != 0 : [48, 49, 51, 54, 55, 56].contains(last)
        return name + (endsInConsonant ? afterConsonant : afterVowel)
    }

    /// 로 after a vowel or ㄹ, 으로 otherwise. Latin names keep the shared text's form. The quote, if any, follows the name.
    static func by(_ name: String, quote: String = "") -> String {
        let last = name.unicodeScalars.last?.value ?? 0
        let isShort = (0xAC00...0xD7A3).contains(last) ? [0, 8].contains((last - 0xAC00) % 28) : [49, 50, 52, 53, 55, 56, 57].contains(last)
        return name + quote + (isShort ? "로" : "으로")
    }

    // MARK: Route

    struct RouteCopy: Equatable { let badge: String; let detail: String? }

    static func route(_ tier: SecretRouteTrustTier, machine: String, hub: String?, locale: Locale = GoatL10n.activeLocale) -> RouteCopy {
        // A hub without a name has sentences of its own, because "this hub" changes its form inside a sentence in many languages.
        let koHub = hub ?? "이 허브"
        func copy(_ ko: String, _ en: GoatL10nSourceText, _ koDetail: String, _ enDetail: GoatL10nSourceText) -> RouteCopy {
            RouteCopy(badge: pick(ko, en, locale), detail: pick(koDetail, enDetail, locale))
        }
        return switch tier {
        case .local:
            copy("이 기기 안에서만 처리돼요", "Processed on this device only",
                 "외부 네트워크를 거치지 않고 이 기기 내부에서만 처리돼요.", "It never leaves this device.")
        case .directEncrypted:
            copy("\(particle(machine, "와", "과")) 암호화해 직접 연결됨", "Encrypted direct to \(machine)",
                 "중계 서버 없이 \(particle(machine, "와", "과")) 직접 암호화 연결되어 있어요.", "Connected to \(machine) with no relay in between.")
        case .penRelaySealed:
            copy("\(machine)만 열 수 있어요 · 중계 경유", "Sealed for \(machine) · via relay",
                 "GOAT 중계 서버를 지나지만 일회용 봉투로 잠겨 \(machine)만 열 수 있어요. 서버는 연결 시각, IP, 패딩된 크기만 볼 수 있어요.",
                 "It passes a GOAT relay, sealed so that only \(machine) can open it. The relay sees the time, IP address and padded size.")
        case .hubForwardedSealed:
            copy("\(particle(koHub, "는", "은")) 전달만 하고 \(machine)만 열어요",
                 hub.map { "Forwarded via \($0) · sealed for \(machine)" } ?? "Forwarded via this hub · sealed for \(machine)",
                 "\(particle(koHub, "는", "은")) 암호화된 봉투를 전달할 뿐 내용을 열 수 없어요.",
                 hub.map { "\($0) passes on a sealed envelope and cannot open it." } ?? "This hub passes on a sealed envelope and cannot open it.")
        case .hubWebRelayed:
            copy("\(particle(koHub, "를", "을")) 신뢰할 때만 입력하세요",
                 hub.map { "Only enter if you trust \($0)" } ?? "Only enter if you trust this hub",
                 "이 웹 화면을 제공한 \(koHub)도 신뢰할 수 있는 경우에만 입력하세요.",
                 hub.map { "\($0) serves this page and could read what you enter." } ?? "This hub serves this page and could read what you enter.")
        case .directUnpinnedSas:
            copy("6자리 안전 번호 확인 필요", "Verify 6-digit safety code",
                 "\(machine) 화면의 6자리 번호와 일치하는지 먼저 확인해 주세요.", "Check that it matches the six digits on \(machine) first.")
        case .unverified:
            copy("안전한 연결을 확인하지 못했어요", "Could not verify a secure connection",
                 "호스트 신원 검증에 실패했거나 메시 잠금(pen lock)이 꺼져 있어 입력칸을 잠갔어요.",
                 "The machine could not be verified, or its mesh lock is off, so entry is locked.")
        }
    }

    static func route(_ state: SecretRouteState, machine: String, locale: Locale = GoatL10n.activeLocale) -> RouteCopy {
        switch state {
        case .checking:
            RouteCopy(badge: pick("연결을 확인하는 중", "Checking the connection", locale), detail: nil)
        case .notReported:
            RouteCopy(badge: pick("연결 보안 정보를 호스트가 보고하지 않았어요", "Connection details not reported by host", locale), detail: nil)
        case .hubUnconfirmed(let hub, _, let trusted):
            RouteCopy(
                badge: trusted
                    ? route(.hubWebRelayed, machine: machine, hub: hub, locale: locale).badge
                    : pick("중계 허브가 볼 수 있어요", "The hub could read this", locale),
                detail: pick("대상 기기 전용 봉투를 확인하지 못했어요. 중계 허브도 내용을 볼 수 있으므로 허브를 믿을 때만 입력하세요.",
                             "Target-only sealing was not confirmed on this hop. The forwarding hub can read what you enter — unlock only if you trust it.", locale)
            )
        case .failed:
            RouteCopy(
                badge: pick("연결을 확인하지 못했어요", "Could not check the connection", locale),
                detail: pick("다시 확인할 때까지 입력칸을 잠갔어요.", "Entry is locked until the check succeeds.", locale)
            )
        case .originMismatch:
            RouteCopy(
                badge: pick("사이트 주소가 서로 달라요", "The site addresses do not match", locale),
                detail: pick("이 요청에 서로 다른 사이트 주소가 들어 있어 입력칸을 잠갔어요. 거절하고 다시 요청하게 하세요.",
                             "This request names two different sites, so entry is locked. Decline it and have the agent ask again.", locale)
            )
        case .sealed(let sealed):
            // Every name here is this phone's own.
            route(.hubForwardedSealed, machine: sealed.name, hub: sealed.hub, locale: locale)
        case .offerRefused:
            RouteCopy(
                badge: pick("다른 컴퓨터의 응답일 수 있어요", "This may come from another computer", locale),
                detail: pick("확인해 둔 \(machine)의 키와 맞지 않아 입력칸을 잠갔어요. 화면의 코드를 스캔해 다시 확인하세요.",
                             "It does not match the key of \(machine) that you checked, so entry is locked. Scan the code on its screen to check again.", locale)
            )
        case .reported(let intake):
            // The names in a report are the host's own words, so they are not shown.
            route(intake.route.tier, machine: machine, hub: nil, locale: locale)
        }
    }

    /// The Inbox, which has no secret fields of its own.
    static func openThreadToAnswer(_ locale: Locale = GoatL10n.activeLocale) -> String {
        pick("비밀 정보는 스레드에서 사이트와 연결을 확인한 뒤 입력해요.", "Enter it in the thread, where the site and connection are checked first.", locale)
    }

    static func cardHoldsKey(_ locale: Locale = GoatL10n.activeLocale) -> String {
        pick("카드에 적은 글에 키가 들어 있어 보내지 않았어요. 필요하면 메시지로 직접 보내 주세요.",
             "The text in the card contains a key, so it was not sent. Send it as a message if you need to.", locale)
    }

    static func way(_ way: SecretPrivateWay, locale: Locale = GoatL10n.activeLocale) -> String {
        switch way {
        case .checkCode: pick("이 컴퓨터 확인하기", "Check this computer", locale)
        case .scan: pick("컴퓨터 화면의 코드 스캔", "Scan the computer's code", locale)
        case .setUp: pick("비공개 전송 설정", "Set up private sending", locale)
        }
    }

    static func machineCheck(_ problem: MachineCheckProblem, machine: String, locale: Locale = GoatL10n.activeLocale) -> String {
        switch problem {
        case .offline: pick("\(machine)에 직접 연결되어 있지 않아요. 연결된 뒤 다시 시도하거나 화면의 코드를 스캔하세요.",
                            "This phone has no direct connection to \(machine). Try again once connected, or scan its code.", locale)
        case .windowNotOpen: pick("\(machine)에서 GOAT 창을 연 뒤 다시 시도해 주세요. 번호는 그 창에 보여요.",
                                  "Open the GOAT window on \(machine) and try again. The number shows there.", locale)
        case .busy: pick("\(machine)에서 다른 폰을 확인하는 중이에요. 잠시 뒤 다시 시도해 주세요.", "\(machine) is checking another phone. Try again in a moment.", locale)
        case .tooMany: pick("확인을 너무 여러 번 시도했어요. 몇 분 뒤 다시 시도해 주세요.", "Too many checks were started. Try again in a few minutes.", locale)
        case .notSupported: pick("\(machine)에서는 번호로 확인할 수 없어요. 화면의 코드를 스캔해 확인하세요.",
                                 "\(machine) cannot be checked with a number. Scan the code on its screen instead.", locale)
        case .otherMachine: pick("저장된 \(machine)의 키와 달라요. 아무것도 입력하지 말고 화면의 코드를 스캔해 확인하세요.",
                                 "The keys differ from the saved ones of \(machine). Enter nothing, and scan the code on its screen to check.", locale)
        case .expired: pick("시간이 지나 번호를 지웠어요. 다시 시도하면 새 번호가 나와요.", "Time ran out, so the number is gone. Try again for a new one.", locale)
        case .notSaved: pick("확인을 저장하지 못했어요. 폰 잠금을 풀고 다시 시도해 주세요.", "The check could not be saved. Unlock the phone and try again.", locale)
        case .failed: pick("확인하지 못했어요. 다시 시도해 주세요.", "The check did not work. Try again.", locale)
        }
    }

    static func trustHub(_ locale: Locale = GoatL10n.activeLocale) -> String { pick("허브를 신뢰하고 잠금 풀기", "Trust hub and unlock", locale) }

    // MARK: Skip notices

    static func skip(_ reason: SecretVaultSkipReason, machine: String, locale: Locale = GoatL10n.activeLocale) -> String {
        switch reason {
        case .idpBlocked: pick("Google·Apple·GitHub 등 계정 로그인은 보안을 위해 직접 입력해 주세요.", "Sign in directly for Google, Apple, GitHub, and other identity providers.", locale)
        case .originMismatch: pick("현재 페이지 주소가 저장된 사이트와 달라 자동 입력을 멈췄어요.", "Auto-fill paused because the page address does not match the saved site.", locale)
        case .insecureOrigin: pick("암호화되지 않은 HTTP 페이지에는 비밀번호를 자동 입력하지 않아요.", "GOAT will not auto-fill passwords on unencrypted HTTP pages.", locale)
        case .accountChoice: pick("이 사이트에 저장된 계정이 여러 개예요. 사용할 계정을 선택해 주세요.", "Multiple accounts are saved for this site. Choose one to continue.", locale)
        case .vaultLocked: pick("대상 기기의 금고가 잠겨 있어 먼저 잠금을 풀어야 해요.", "The vault on the target machine is locked. Unlock it to continue.", locale)
        case .otherMachine: pick("이 사이트 로그인은 다른 기기 금고에 있어요. 이번만 입력하거나 \(machine)에도 저장할 수 있어요.", "This login is saved on another machine. Enter once or save to \(machine).", locale)
        case .sandboxBypass: pick("샌드박스 보호가 꺼져 있어 저장 항목을 사용할 수 없어요. 1회 입력만 가능해요.", "Saved Vault items are unavailable while sandbox protection is off. One-time entry only.", locale)
        case .noSecret: pick("이 사이트에 저장된 비밀번호가 없어요. 새로 입력하거나 직접 로그인해 주세요.", "No saved credential for this site. Enter it now or sign in directly.", locale)
        case .fieldKind: pick("이 입력칸은 자동 입력을 지원하지 않아 직접 확인이 필요해요.", "This field type cannot be auto-filled safely. Check it directly.", locale)
        case .agentScript: pick("페이지 스크립트 실행 중에는 자동 입력을 건너뛰었어요.", "Skipped auto-fill while an agent script is active on this page.", locale)
        }
    }

    // MARK: Receipts

    static func receipt(_ kind: SecretReceiptKind, locale: Locale = GoatL10n.activeLocale) -> String {
        switch kind {
        case .delivered(let machine, let origin?, false):
            pick("\(origin)에 쓸 수 있도록 \(machine)에 전달했어요.", "Delivered to \(machine) for \(origin).", locale)
        case .delivered(let machine, let origin?, true):
            pick("\(origin)에 쓸 수 있도록 \(machine)에 안전하게 전달했어요.", "Delivered securely to \(machine) for \(origin).", locale)
        case .delivered(let machine, nil, _):
            pick("\(machine)에 전달했어요.", "Delivered to \(machine).", locale)
        case .entered(let origin):
            pick("\(origin)에 입력했어요. GOAT에 보관한 값은 지웠어요.", "Entered on \(origin). The temporary value was erased.", locale)
        case .vaultItemUsed(let name, let machine):
            pick("\(machine) 금고의 '\(by(name, quote: "'")) 입력했어요.", "Filled using '\(name)' from \(machine) Vault.", locale)
        case .fileReadable(let ttl):
            if let ttl, ttl <= 3600 {
                pick("이 작업의 명령이 값을 읽을 수 있어요. 작업 종료 또는 최대 1시간 후 삭제돼요.", "Commands in this task can read the value. Deleted when the turn ends (max 1 hour).", locale)
            } else {
                pick("이 작업의 명령이 24시간 동안 값을 읽을 수 있어요.", "Commands in this task can read the value for 24 hours.", locale)
            }
        case .skipped(let label):
            pick("\(label) · 입력을 건너뛰었어요.", "\(label) · Skipped.", locale)
        }
    }

    static func notice(_ notice: SecretFlowNotice, locale: Locale = GoatL10n.activeLocale) -> String {
        switch notice {
        case .routeChanged: pick("연결 보호 수준이 바뀌어 전송을 멈췄어요. 다시 확인해 주세요.", "Connection protection changed, so sending stopped. Review and confirm again.", locale)
        case .routeLocked: pick("안전한 연결을 확인할 때까지 보낼 수 없어요.", "Nothing can be sent until the connection is verified.", locale)
        case .answeredElsewhere: pick("이 요청은 이미 끝났어요. 더 보낸 것은 없어요.", "This request is already closed. Nothing more was sent.", locale)
        case .sendFailed: pick("전달됐는지 확인하지 못했어요. 입력한 값은 그대로 있으니 다시 시도해 주세요.", "Delivery could not be confirmed. Your entry is still here, so you can try again.", locale)
        case .saveRefused: pick("금고에 저장하지 못했어요. 저장하지 않고 한 번만 보낼 수 있어요.", "It could not be saved to the vault. You can still send it once.", locale)
        case .savedEarlierValue(let name):
            pick("금고의 '\(name)'에는 앞서 입력한 값이 저장돼 있어요. 지금 값은 저장 없이 한 번만 보내고, 금고의 항목은 따로 고쳐 주세요.",
                 "'\(name)' in the vault holds the value you entered before. Send this one once without saving, then correct the vault entry.", locale)
        case .approvalCancelled: pick("확인을 취소해서 보내지 않았어요. 입력한 값은 그대로 있어요.", "You cancelled, so nothing was sent. Your entry is still here.", locale)
        case .ownerNotConfirmed: pick("Face ID, Touch ID나 암호로 확인하지 못해 보내지 않았어요. 폰 설정에서 암호를 켰는지 확인해 주세요.",
                                      "Nothing was sent, because Face ID, Touch ID or the passcode did not confirm you. Check that a passcode is on in the phone's settings.", locale)
        case .notSealed: pick("값을 잠그지 못해 보내지 않았어요. 다시 시도해 주세요.", "The value could not be locked, so nothing was sent. Try again.", locale)
        case .referenceRefused: pick("1Password 참조와 저장된 항목은 다른 컴퓨터를 거쳐 보낼 수 없어요. 값을 직접 입력해 주세요.",
                                     "A 1Password reference or saved item cannot be sent through another computer. Enter the value itself.", locale)
        case .sealedUnclear: pick("보냈지만 도착했는지 확인하지 못했어요. 같은 값을 두 번 보내지 않아요. 요청이 남아 있으면 거절하고 에이전트가 다시 요청하게 하세요.",
                                  "It was sent, and its arrival could not be confirmed. GOAT does not send it twice. If the request stays open, decline it and have the agent ask again.", locale)
        case .cardGone: pick("고른 카드가 바뀌었거나 이 요청에 더 쓸 수 없어요. 카드를 다시 골라 주세요.",
                             "The card you chose changed or can no longer be used for this request. Choose a card again.", locale)
        case .saveUncertain: pick("금고에 저장됐는지 확인하지 못했어요. 다시 확인하거나 저장 없이 한 번만 보내세요.", "The vault save could not be confirmed. Check again, or send it once without saving.", locale)
        }
    }

    /// The question before a saved card is used.
    static func useCard(_ name: String, site: String, machine: String, _ locale: Locale = GoatL10n.activeLocale) -> String {
        pick("\(machine)에 저장된 \(name) 카드를 \(site)에서 써요.", "Use \(name), saved on \(machine), at \(site).", locale)
    }

    // MARK: Paste warning and privacy

    static func pasteWarningTitle(_ locale: Locale = GoatL10n.activeLocale) -> String { pick("메시지에 키가 들어 있어요", "This message contains a key", locale) }
    static func pasteWarningBody(keepsPrivate: Bool = true, _ locale: Locale = GoatL10n.activeLocale) -> String {
        guard keepsPrivate else {
            return pick("그대로 보내면 AI와 대화 기록에 키가 남아요. 지우면 글에는 이름만 남아요.", "Sent as text, the key reaches the AI and stays in the conversation. Removing it leaves only its name.", locale)
        }
        return pick("그대로 보내면 AI와 대화 기록에 키가 남아요. 비공개로 두면 이름만 보내요.", "Sent as text, the key reaches the AI and stays in the conversation. Kept private, only its name is sent.", locale)
    }
    static func pasteConfirmTitle(_ locale: Locale = GoatL10n.activeLocale) -> String { pick("키를 글로 보낼까요?", "Send the key as text?", locale) }
    static func pasteConfirmBody(_ locale: Locale = GoatL10n.activeLocale) -> String {
        pick("보낸 뒤에는 되돌릴 수 없어요. 보냈다면 키를 새로 발급하세요.", "This cannot be undone. If you send it, replace the key afterwards.", locale)
    }
    static func chipLifetime(_ locale: Locale = GoatL10n.activeLocale) -> String {
        pick("키는 이 대화를 여는 동안과 나간 뒤 2분까지 이 폰의 메모리에만 있어요. 메시지에는 이름만 들어가고, 에이전트가 요청해야 쓸 수 있어요.",
             "The key stays in this phone's memory while the thread is open and for 2 minutes after you leave. The message carries only its name, and the agent has to ask for it.", locale)
    }
    static func privacyShield(_ locale: Locale = GoatL10n.activeLocale) -> String { pick("비밀 정보를 가렸어요", "Secret hidden", locale) }
}
