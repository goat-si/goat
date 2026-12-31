package si.goat.mobile.features.secrets

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalConfiguration
import java.util.Locale

/**
 * Korean and English copy for every secret surface. The route, skip and receipt lines are shared word for word with the web and
 * iOS apps, so change them in all three places or in none.
 */
class SecretVaultText internal constructor(private val ko: Boolean) {
    private fun t(korean: String, english: String) = if (ko) korean else english

    /** The Korean particle after [word]. Names in other scripts get both forms. */
    private fun josa(word: String, afterConsonant: String, afterVowel: String): String {
        val last = word.lastOrNull() ?: return afterVowel
        return if (last !in '\uAC00'..'\uD7A3') "$word$afterConsonant($afterVowel)" else word + if ((last.code - 0xAC00) % 28 == 0) afterVowel else afterConsonant
    }

    private fun machine(name: String?) = name ?: t("대상 컴퓨터", "the target computer")
    private fun hub(name: String?) = name ?: t("이 허브", "this hub")

    // Card and sheet
    val requestBadge = t("비밀 값 요청", "Secret requested")
    val sheetTitle = t("GOAT 보안 입력", "GOAT secure entry")
    val enterSecurely = t("안전하게 입력", "Enter securely")
    val continueEntry = t("이어서 입력", "Continue entry")
    val decline = t("거절", "Decline")
    val close = t("닫기", "Close")
    val cancel = t("취소", "Cancel")
    val sendOnce = t("한 번만 보내기", "Send once")
    val saveAndSend = t("저장하고 보내기", "Save and send")
    val sending = t("보내는 중…", "Sending…")
    val takeOver = t("직접 조작", "Take over")
    val handBack = t("다시 맡기기", "Hand back")
    val agentNoteTitle = t("에이전트가 쓴 설명 · GOAT가 확인하지 않았어요", "Written by the agent · not checked by GOAT")
    val originLabel = t("입력될 주소", "Goes to")
    val originMissing = t("이 요청에는 웹 주소가 없어요", "This request has no web address")
    val originRejected = t("웹 주소를 확인하지 못해 입력칸을 잠갔어요", "The web address could not be checked, so input is locked")
    val originNotLoaded = t("이 요청의 웹 주소를 아직 불러오지 못했어요", "The web address of this request has not loaded yet")
    val startedOver = t(
        "요청 종류가 확인되어 입력칸이 바뀌었어요. 입력하던 값은 지웠으니 다시 입력해 주세요.",
        "The kind of request is now known and the fields changed. Your entry was cleared, so please enter it again.",
    )
    val timedOut = t("2분이 지나 입력하던 값을 지웠어요. 다시 입력해 주세요.", "Your entry was cleared after 2 minutes. Please enter it again.")
    val cannotCompare = t(
        "이 연결은 6자리 번호를 비교해야 하는데, 이 폰은 아직 번호를 받을 수 없어요. 해당 컴퓨터에서 직접 답해 주세요.",
        "This connection needs a 6-digit comparison, and this phone cannot get the number yet. Answer on that computer.",
    )
    fun gone(reason: SecretRequestGone, wasSending: Boolean) = when {
        reason == SecretRequestGone.CLOSED -> t("이 요청은 닫혔거나 다른 곳에서 답했어요.", "This request was closed or answered somewhere else.")
        wasSending -> t(
            "보내는 중에 연결이 끊겼어요. 전달됐는지는 다시 연결되면 확인할 수 있어요.",
            "The connection was lost while sending. Whether it arrived will show once you are connected again.",
        )
        else -> t("연결이 끊겼어요. 입력한 값은 그대로 있고, 다시 연결되면 보낼 수 있어요.", "Connection lost. Your entry is still here and can be sent once you are connected again.")
    }
    val inboxNote = t("연결과 주소를 확인할 수 있는 스레드에서만 입력해요.", "Secrets are entered in the thread, where the connection and the address are checked.")
    val openInThread = t("스레드에서 열기", "Open in thread")
    fun sentChip(name: String) = t("비밀 값 $name", "Secret $name")
    val previewCaption = t("에이전트 브라우저 화면 · 그림 속 주소는 믿지 마세요", "The agent's browser · do not trust an address inside the picture")
    val previewDescription = t("에이전트 브라우저 미리보기", "Preview of the agent's browser")
    val requestUnavailable = t(
        "이 요청을 처리하던 프로세스가 끝났어요. 실행을 중단하거나 다시 시작해 주세요.",
        "The provider process for this request is no longer available. Interrupt or restart the run to continue.",
    )
    val cannotAnswer = t("이 연결에서는 비밀 값 요청에 답할 수 없어요.", "This connection cannot answer secret requests.")
    val notSent = t("전달됐는지 확인하지 못했어요. 다시 시도해 주세요.", "Could not confirm that it was delivered. Try again.")
    val privacyNote = t(
        "이 폰에는 저장하지 않아요. 이 화면을 떠나고 2분이 지나면 지워져요.",
        "Not stored on this phone. Cleared 2 minutes after you leave this screen.",
    )
    val routeChanged = t(
        "연결 보호 수준이 바뀌어 전송을 멈췄어요. 다시 확인해 주세요.",
        "Connection protection changed, so sending stopped. Review and confirm again.",
    )
    val confirmAgain = t("확인했어요", "I reviewed it")
    val retryCheck = t("다시 확인", "Check again")
    val trustHub = t("허브를 믿고 열기", "Trust hub and unlock")

    // Sealed answers through a hub
    val checkMachine = t("이 컴퓨터 확인하기", "Check this computer")
    val scanMachine = t("컴퓨터 화면의 코드 스캔", "Scan the computer's code")
    val sent = t("보냈어요", "Sent")
    val sealedDelivered = t("봉인해서 보냈고, 컴퓨터가 받았어요.", "Sent sealed, and the computer received it.")
    val sealedUnclear = t(
        "보냈지만 도착했는지 확인하지 못했어요. 같은 값을 두 번 보내지 않아요. 요청이 남아 있으면 거절하고 에이전트가 다시 요청하게 하세요.",
        "It was sent, and its arrival could not be confirmed. GOAT does not send it twice. If the request stays open, decline it and have the agent ask again.",
    )
    fun offerRefused(machine: String?) = t(
        "확인해 둔 ${machine(machine)}의 키와 맞지 않아 입력칸을 잠갔어요. 화면의 코드를 스캔해 다시 확인하세요.",
        "It does not match the key of ${machine(machine)} that you checked, so entry is locked. Scan the code on its screen to check again.",
    )
    val sealedNeedsTyping = t(
        "저장된 항목과 1Password는 허브를 거치는 연결에서 쓸 수 없어요. 값을 직접 입력해 주세요.",
        "Saved items and 1Password do not work through a hub. Type the value instead.",
    )
    val sealCancelled = t("확인을 취소해서 보내지 않았어요. 입력한 값은 그대로 있어요.", "You cancelled, so nothing was sent. Your entry is still here.")
    val sealExpired = t("시간이 지나 보내지 않았어요. 다시 보내 주세요.", "That took too long, so nothing was sent. Send it again.")
    val sealNotSent = t("봉인해서 보내지 못했어요. 입력한 값은 그대로 있어요.", "Could not send it sealed. Your entry is still here.")
    fun sealKeyReplaced(hub: String?) = t(
        "이 폰의 지문이나 얼굴 정보가 바뀌어 서명 키를 더 쓸 수 없어요. ${hub(hub)}에 이 폰을 다시 페어링해 주세요. 보낸 것은 없어요.",
        "The fingerprints or face on this phone changed, so its signing key no longer works. Pair this phone with ${hub(hub)} again. Nothing was sent.",
    )
    val setupStart = t("비공개 전송 설정", "Set up private sending")
    val setupWorking = t("설정하는 중…", "Setting up…")
    fun setupWaits(hub: String?) = t(
        "${hub(hub)} 화면에서 이 폰의 키를 승인해 주세요. 승인하면 여기에 바로 반영돼요.",
        "Approve this phone's key on ${hub(hub)}. This card updates once you did.",
    )
    fun setupPairAgain(hub: String?) = t(
        "허브가 볼 수 없게 보내려면 ${hub(hub)}에 이 폰을 다시 페어링해 주세요.",
        "To send answers that the hub cannot read, pair this phone with ${hub(hub)} again.",
    )
    val setupNoBiometrics = t(
        "비공개 전송에는 지문이나 얼굴 잠금이 필요해요. 폰 설정에서 등록해 주세요.",
        "Private sending needs a fingerprint or face unlock. Add one in this phone's settings.",
    )
    val setupFailed = t("설정하지 못했어요. 다시 시도해 주세요.", "Setup did not finish. Try again.")
    val sealingKeyReason = t("비공개 전송에 쓸 이 폰의 키를 확인해요", "Confirm this phone's key for private sending")
    val pairingKeyReason = t("이 폰의 키를 컴퓨터에 등록해요", "Register this phone's key with the computer")

    // Vault choices and sources
    val savedChoicesTitle = t("저장된 항목으로 답하기", "Answer with a saved item")
    fun savedChoice(name: String, username: String?) = if (username == null) name else "$name · $username"
    val savedCardsTitle = t("카드 고르기", "Choose a card")
    val anotherCard = t("다른 카드 입력", "Enter another card")
    val savedCardCode = t(
        "보안 코드는 금고에 저장되지 않아요. 카드에 적힌 코드를 입력해 주세요.",
        "The vault does not keep security codes. Type the one on this card.",
    )
    val cardsLookAlike = t(
        "이름으로 구분할 수 없는 저장된 카드는 표시하지 않아요. 그 카드를 쓰려면 직접 입력해 주세요.",
        "Saved cards that look the same by name are not listed. To use one of them, type it here.",
    )
    val useSavedCard = t("저장된 카드 사용", "Use a saved card")
    val cardNotConfirmed = t(
        "지문, 얼굴 또는 화면 잠금으로 확인하지 못해 보내지 않았어요. 폰 설정에서 확인하거나 다른 카드를 입력해 주세요.",
        "This phone could not confirm it is you with a fingerprint, face or screen lock, so nothing was sent. Check its settings, or enter another card.",
    )
    val cardGone = t(
        "고른 카드가 바뀌었거나 이 요청에 더 쓸 수 없어요. 카드를 다시 골라 주세요.",
        "The card you chose changed or can no longer be used for this request. Choose a card again.",
    )
    val fromThisPhoneTitle = t("이 폰에 있는 값", "On this phone")
    fun useFromPhone(name: String) = t("이 폰의 $name 사용", "Use $name from this phone")
    val sourceLabel = t("입력 방법", "Source")
    val sourceValue = t("값", "Value")
    val source1Password = "1Password"
    val referencePlaceholder = "op://vault/item/field"
    val referenceInvalid = t("op://보관함/항목/필드 형식으로 입력해 주세요.", "Use the form op://vault/item/field.")
    val saveToVault = t("호스트 금고에도 저장", "Also save to the host vault")
    fun saveToVaultDetail(name: String) = t("$name 이름으로 저장해요", "Uses the name $name")
    fun vaultRefused(machine: String?) = t(
        "${machine(machine)}의 금고가 폰에서 저장하는 것을 허용하지 않아요. 값은 그대로 있으니 한 번만 보낼 수 있어요.",
        "The vault on ${machine(machine)} does not accept saves from a phone. Your entry is still here, so you can send it once.",
    )
    val vaultFailed = t(
        "금고에 저장됐는지 확인하지 못했어요. 아직 보내지 않았어요.",
        "Could not confirm that the vault saved it. Nothing has been sent yet.",
    )

    // Fields
    val secretValue = t("비밀 값", "Secret value")
    val username = t("사용자 이름", "Username")
    val password = t("비밀번호", "Password")
    val authenticatorKey = t("인증 앱 설정 키 (선택)", "Authenticator setup key (optional)")
    val cardNumber = t("카드 번호", "Card number")
    val expiryMonth = t("만료 월", "Expiry month")
    val expiryYear = t("만료 연도", "Expiry year")
    val cvc = "CVC"
    val cardName = t("카드에 적힌 이름", "Name on card")
    val reveal = t("값 보기", "Show value")
    val hide = t("값 숨기기", "Hide value")
    val paste = t("붙여넣기", "Paste")
    val clipboardEmpty = t("클립보드에 텍스트가 없어요", "There is no text on the clipboard")
    val hiddenState = t("숨김", "Hidden")
    val shownState = t("표시 중", "Visible")
    fun lockedField(label: String) = t("$label, 잠김", "$label, locked")

    // Route tiers
    fun routeTitle(route: SecretRouteTrust): String = when (route.tier) {
        SecretRouteTrustTier.NOT_CONNECTED -> t("이 앱 버전은 연결 보안 정보를 아직 보여 주지 못해요", "This app version cannot show connection details yet")
        SecretRouteTrustTier.NOT_REPORTED -> t("연결 보안 정보를 호스트가 보고하지 않았어요", "Connection details not reported by host")
        SecretRouteTrustTier.CHECKING -> t("연결을 확인하는 중이에요", "Checking the connection")
        SecretRouteTrustTier.CHECK_FAILED -> t("연결을 확인하지 못했어요", "The connection check did not finish")
        SecretRouteTrustTier.LOCAL -> t("${machine(route.targetMachine)} 안에서만 처리돼요", "Stays on ${machine(route.targetMachine)}")
        SecretRouteTrustTier.DIRECT_ENCRYPTED ->
            t("${josa(machine(route.targetMachine), "과", "와")} 암호화해 직접 연결됨", "Encrypted direct to ${machine(route.targetMachine)}")
        SecretRouteTrustTier.PEN_RELAY_SEALED ->
            t("${machine(route.targetMachine)}만 열 수 있어요 · 중계 경유", "Sealed for ${machine(route.targetMachine)} · via relay")
        SecretRouteTrustTier.HUB_FORWARDED_SEALED -> t(
            "${josa(hub(route.hubName), "은", "는")} 전달만 하고 ${machine(route.targetMachine)}만 열어요",
            "Forwarded via ${hub(route.hubName)} · sealed for ${machine(route.targetMachine)}",
        )
        SecretRouteTrustTier.HUB_WEB_RELAYED ->
            t("${josa(hub(route.hubName), "을", "를")} 신뢰할 때만 입력하세요", "Only enter if you trust ${hub(route.hubName)}")
        SecretRouteTrustTier.HUB_NOT_SEALED, SecretRouteTrustTier.HUB_TRUSTED ->
            t("대상 기기 전용 봉투를 확인하지 못했어요.", "Target-only sealing was not confirmed on this hop.")
        SecretRouteTrustTier.DIRECT_UNPINNED_SAS -> t("6자리 안전 번호 확인 필요", "Verify 6-digit safety code")
        SecretRouteTrustTier.UNVERIFIED -> t("안전한 연결을 확인하지 못했어요", "Could not verify a secure connection")
    }

    fun routeDetail(route: SecretRouteTrust): String? = when (route.tier) {
        SecretRouteTrustTier.NOT_CONNECTED, SecretRouteTrustTier.NOT_REPORTED, SecretRouteTrustTier.CHECKING -> null
        SecretRouteTrustTier.CHECK_FAILED ->
            t("확인이 끝날 때까지 입력칸을 잠갔어요.", "Input stays locked until the check finishes.")
        SecretRouteTrustTier.LOCAL -> t(
            "다른 컴퓨터로 전달되지 않아요.",
            "It is not passed on to another computer.",
        )
        SecretRouteTrustTier.DIRECT_ENCRYPTED -> t(
            "중계 서버 없이 ${josa(machine(route.targetMachine), "과", "와")} 직접 암호화 연결되어 있어요.",
            "Connected to ${machine(route.targetMachine)} directly and encrypted, with no relay server.",
        )
        SecretRouteTrustTier.PEN_RELAY_SEALED -> t(
            "GOAT 중계 서버를 지나지만 암호화돼 있어 ${machine(route.targetMachine)}만 열 수 있어요. 서버는 연결 시각, IP, 데이터 크기를 볼 수 있어요.",
            "It passes the GOAT relay encrypted, and only ${machine(route.targetMachine)} can open it. " +
                "The relay sees the time, the IP address and the size.",
        )
        SecretRouteTrustTier.HUB_FORWARDED_SEALED -> t(
            "${josa(hub(route.hubName), "은", "는")} 암호화된 봉투를 전달할 뿐 내용을 열 수 없어요.",
            "${hub(route.hubName)} passes on the encrypted envelope and cannot open it.",
        )
        SecretRouteTrustTier.HUB_WEB_RELAYED -> t(
            "이 웹 화면을 제공한 ${hub(route.hubName)}도 신뢰할 수 있는 경우에만 입력하세요.",
            "Enter it only if you also trust ${hub(route.hubName)}, which serves this page.",
        )
        SecretRouteTrustTier.DIRECT_UNPINNED_SAS -> t(
            "${machine(route.targetMachine)} 화면의 6자리 번호와 일치하는지 먼저 확인해 주세요.",
            "First check that the 6-digit number matches the one on ${machine(route.targetMachine)}.",
        )
        SecretRouteTrustTier.HUB_NOT_SEALED -> t(
            "중계 허브도 내용을 볼 수 있으므로 허브를 믿을 때만 입력하세요.",
            "The forwarding hub can read what you enter — unlock only if you trust it.",
        )
        SecretRouteTrustTier.HUB_TRUSTED -> t(
            "중계 허브도 내용을 볼 수 있어요. 이 요청에서만 허브를 믿기로 했어요.",
            "The forwarding hub can read what you enter. You trusted it for this request only.",
        )
        SecretRouteTrustTier.UNVERIFIED -> t(
            "호스트 신원 검증에 실패했거나 메시 잠금(pen lock)이 꺼져 있어 입력칸을 잠갔어요.",
            "The host identity check failed or the mesh lock (pen lock) is off, so input is locked.",
        )
    }

    // Why the vault did not fill the field
    fun skip(reason: SecretVaultSkipReason, machine: String?): String = when (reason) {
        SecretVaultSkipReason.IDP_BLOCKED -> t(
            "Google·Apple·GitHub 등 계정 로그인은 보안을 위해 직접 입력해 주세요.",
            "Sign in directly for Google, Apple, GitHub, and other identity providers.",
        )
        SecretVaultSkipReason.ORIGIN_MISMATCH -> t(
            "현재 페이지 주소가 저장된 사이트와 달라 자동 입력을 멈췄어요.",
            "Auto-fill paused because the page address does not match the saved site.",
        )
        SecretVaultSkipReason.INSECURE_ORIGIN -> t(
            "암호화되지 않은 HTTP 페이지에는 비밀번호를 자동 입력하지 않아요.",
            "GOAT will not auto-fill passwords on unencrypted HTTP pages.",
        )
        SecretVaultSkipReason.ACCOUNT_CHOICE -> t(
            "이 사이트에 저장된 계정이 여러 개예요. 사용할 계정을 선택해 주세요.",
            "Multiple accounts are saved for this site. Choose one to continue.",
        )
        SecretVaultSkipReason.VAULT_LOCKED -> t(
            "대상 기기의 금고가 잠겨 있어 먼저 잠금을 풀어야 해요.",
            "The vault on the target machine is locked. Unlock it to continue.",
        )
        SecretVaultSkipReason.OTHER_MACHINE -> t(
            "이 사이트 로그인은 다른 기기 금고에 있어요. 이번만 입력하거나 ${machine(machine)}에도 저장할 수 있어요.",
            "This login is saved on another machine. Enter once or save to ${machine(machine)}.",
        )
        SecretVaultSkipReason.SANDBOX_BYPASS -> t(
            "샌드박스 보호가 꺼져 있어 저장 항목을 사용할 수 없어요. 1회 입력만 가능해요.",
            "Saved Vault items are unavailable while sandbox protection is off. One-time entry only.",
        )
        SecretVaultSkipReason.NO_SECRET -> t(
            "이 사이트에 저장된 비밀번호가 없어요. 새로 입력하거나 직접 로그인해 주세요.",
            "No saved credential for this site. Enter it now or sign in directly.",
        )
        SecretVaultSkipReason.FIELD_KIND -> t(
            "이 입력칸은 자동 입력을 지원하지 않아 직접 확인이 필요해요.",
            "This field type cannot be auto-filled safely. Check it directly.",
        )
        SecretVaultSkipReason.AGENT_SCRIPT -> t(
            "페이지 스크립트 실행 중에는 자동 입력을 건너뛰었어요.",
            "Skipped auto-fill while an agent script is active on this page.",
        )
    }

    /** [subject] is the origin, or for [SecretReceiptKind.SECRET_FETCH] the host and for [SecretReceiptKind.DECLINED] the label. */
    fun receipt(
        kind: SecretReceiptKind,
        subject: String,
        machine: String? = null,
        itemName: String = "",
        fileTtlSeconds: Long? = null,
    ): String = when (kind) {
        SecretReceiptKind.DELIVERED ->
            t("${subject}에 쓸 수 있도록 ${machine(machine)}에 안전하게 전달했어요.", "Delivered securely to ${machine(machine)} for $subject.")
        SecretReceiptKind.FILLED_ONCE ->
            t("${subject}에 입력했어요. GOAT에 보관한 값은 지웠어요.", "Entered on $subject. The temporary value was erased.")
        SecretReceiptKind.FILLED_AND_SAVED ->
            t("${subject}에 입력하고 ${machine(machine)} 금고에 저장했어요.", "Entered on $subject and saved to ${machine(machine)} Vault.")
        SecretReceiptKind.FILLED_FROM_VAULT ->
            t("${machine(machine)} 금고의 '$itemName'으로 입력했어요.", "Filled using '$itemName' from ${machine(machine)} Vault.")
        SecretReceiptKind.UNCERTAIN -> t(
            "입력됐는지 확인하지 못했어요. 재사용되지 않도록 폐기했어요.",
            "Delivery could not be confirmed. Discarded so it cannot be replayed.",
        )
        SecretReceiptKind.SECRET_FETCH ->
            t("$subject 요청에만 안전하게 사용했어요. AI는 값을 못 봤어요.", "Used securely for $subject only. The AI never saw the value.")
        SecretReceiptKind.FILE_DELIVERY -> if (fileTtlSeconds != null && fileTtlSeconds <= 3600) {
            t(
                "이 작업의 명령이 값을 읽을 수 있어요. 작업 종료 또는 최대 1시간 후 삭제돼요.",
                "Commands in this task can read the value. Deleted when the turn ends (max 1 hour).",
            )
        } else {
            t(
                "이 작업의 명령이 값을 읽을 수 있어요. 최대 24시간 후 삭제돼요.",
                "Commands in this task can read the value. Deleted after at most 24 hours.",
            )
        }
        SecretReceiptKind.DECLINED -> t("$subject · 입력을 건너뛰었어요.", "$subject · Skipped.")
    }

    // Composer
    val addSecret = t("비밀 값 추가", "Add secret")
    val addSecretSubtitle = t("대화에는 이름만 보여요", "Only its name appears in the chat")
    val slashDescription = t("비밀 값을 이름으로만 추가", "Add a secret by name only")
    val nameLabel = t("이름", "Name")
    val namePlaceholder = "API_KEY"
    val nameInvalid = t(
        "영문자, 숫자, 밑줄로 64자까지 쓸 수 있어요. 키 자체는 이름이 될 수 없어요.",
        "Use up to 64 letters, digits and underscores. The key itself cannot be the name.",
    )
    val nameTaken = t("이 메시지에 같은 이름이 있어요.", "This message already uses that name.")
    val replaceExisting = t("기존 값 바꾸기", "Replace the existing value")
    val add = t("추가", "Add")
    val rename = t("이름 바꾸기", "Rename")
    val save = t("저장", "Save")
    val remove = t("제거", "Remove")
    val secureAll = t("모두 안전하게 보관", "Secure all")
    val pastedKeysFound = t("키를 찾아 메시지에서 뺐어요", "Keys were taken out of your message")
    val pasteAsText = t("텍스트로 붙여넣기", "Paste as text")
    val pasteAsTextWarning = t(
        "값이 대화에 그대로 남고 모델과 기록에 전달돼요.",
        "The value stays in the chat and reaches the model and the logs.",
    )
    val pasteAsTextConfirm = t("그래도 텍스트로", "Paste it anyway")
    val composerNote = t(
        "값은 이 폰의 메모리에만 있고, 이 대화를 떠나고 2분이 지나면 지워져요. 에이전트는 이름만 봐요.",
        "The value stays in this phone's memory and is cleared 2 minutes after you leave this chat. The agent sees only the name.",
    )
    val referenceNote = t(
        "1Password 참조예요. 메시지에는 참조 주소만 들어가고 비밀번호는 들어가지 않아요.",
        "This is a 1Password reference. The message carries the reference, not the password.",
    )
    fun keysGone(names: String) = t("$names 값은 이 폰에 더 이상 없어요. 다시 추가해 주세요.", "$names is no longer on this phone. Add it again.")
    val filledRequest = t("키를 열려 있는 요청에 넣었어요. 아직 보내지 않았어요.", "The key went into the open request. It has not been sent.")
    fun chipDescription(name: String, masked: String) = t("비밀 값 $name, $masked", "Secret $name, $masked")

    // 6-digit comparison
    val sasTitle = t("이 컴퓨터 확인", "Check this computer")
    fun sasBody(machine: String) = t(
        "$machine 화면에 같은 번호가 보이면 확인해 주세요. 다르면 다른 기기가 끼어든 것일 수 있어요.",
        "Confirm only if $machine shows the same number. A different number can mean another device is in between.",
    )
    val sasMatch = t("번호가 같아요", "The numbers match")
    val sasDiffer = t("번호가 달라요", "The numbers differ")
    fun sasStarting(machine: String) = t("${machine}에 연결하는 중…", "Connecting to $machine…")
    val sasTimeLimit = t("번호는 2분 동안만 쓸 수 있어요.", "The number works for 2 minutes.")
    val sasRetry = t("다시 시도", "Try again")
    val sasDone = t("완료", "Done")
    fun sasConfirmed(machine: String) = t(
        "${machine}의 신원을 이 폰에 저장했어요. 이제 허브를 거쳐도 이 컴퓨터만 답을 열 수 있게 봉인할 수 있어요.",
        "$machine is now confirmed on this phone. Answers that pass a hub can be sealed so that only this computer opens them.",
    )
    fun sasProblem(problem: MachineCheckProblem, machine: String) = when (problem) {
        MachineCheckProblem.WINDOW_CLOSED ->
            t("${machine}에서 GOAT 창을 연 뒤 다시 시도해 주세요. 번호는 그 창에 보여요.", "Open the GOAT window on $machine and try again. The number shows there.")
        MachineCheckProblem.BUSY ->
            t("${machine}에서 다른 폰을 확인하는 중이에요. 잠시 뒤 다시 시도해 주세요.", "$machine is checking another phone. Try again in a moment.")
        MachineCheckProblem.TOO_MANY ->
            t("확인을 너무 여러 번 시도했어요. 10분 뒤 다시 시도하거나 화면의 코드를 스캔하세요.", "Too many checks were started. Try again in ten minutes, or scan the computer's code.")
        MachineCheckProblem.NOT_AVAILABLE ->
            t("${machine}에서는 번호로 확인할 수 없어요. 화면의 코드를 스캔해 확인하세요.", "$machine cannot be checked with a number. Scan the code on its screen instead.")
        MachineCheckProblem.EXPIRED ->
            t("시간이 지나 번호를 지웠어요. 다시 시도하면 새 번호가 나와요.", "Time ran out, so the number is gone. Try again for a new one.")
        MachineCheckProblem.OTHER_MACHINE, MachineCheckProblem.DIFFERENT -> sasKeyChanged(machine)
        MachineCheckProblem.OFFLINE -> t(
            "${machine}에 직접 연결되어 있지 않아요. 연결된 뒤 다시 시도하거나 화면의 코드를 스캔하세요.",
            "This phone has no direct connection to $machine. Try again once connected, or scan its code.",
        )
        MachineCheckProblem.SAVE_FAILED -> sasSaveFailed
        MachineCheckProblem.FAILED -> t("확인하지 못했어요. 다시 시도해 주세요.", "The check did not work. Try again.")
    }

    fun sasKeyChanged(machine: String) = t(
        "${machine}의 신원이 이 폰에 저장된 것과 달라요. 확인하지 않은 상태로 둘게요. 그 컴퓨터 화면의 코드를 스캔해 주세요.",
        "$machine does not match what this phone saved, so it stays unconfirmed. Scan the code on that computer's screen.",
    )
    val sasSaveFailed = t("확인 결과를 저장하지 못했어요. 다시 시도해 주세요.", "Could not save the confirmation. Try again.")

    // Biometric prompt
    fun biometricReason(label: String) = t("$label 보내기", "Send $label")
}

object SecretVaultStrings {
    private val korean = SecretVaultText(ko = true)
    private val english = SecretVaultText(ko = false)

    fun of(locale: Locale = Locale.getDefault()): SecretVaultText = if (locale.language == "ko") korean else english
}

@Composable
internal fun rememberSecretVaultText(): SecretVaultText {
    val locales = LocalConfiguration.current.locales
    return remember(locales) { SecretVaultStrings.of(if (locales.isEmpty) Locale.getDefault() else locales[0]) }
}
