import Foundation

/// Korean for the Channels page, looked up by its English words. Most entries are the React Native app's own
/// translations (ko.json). The model and the presentation rules keep speaking English and the page translates what it
/// draws, so words the computer sent that have no entry show as they came.
struct SettingsChannelsL10n {
    private let locale: Locale
    private var isKorean: Bool { GoatL10n.isKoreanLocale(locale) }

    init(_ locale: Locale) { self.locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    func callAsFunction(_ english: String) -> String {
        if isKorean { return Self.words[english] ?? Self.fill(english) ?? english }
        if Self.words[english] != nil {
            return GoatL10n.sourceText(GoatL10nSourceText(stringLiteral: english), locale: locale)
        }
        return translatedTemplate(english) ?? english
    }

    private func translatedTemplate(_ english: String) -> String? {
        for template in Self.patterns {
            guard let match = template.pattern.firstMatch(in: english, range: NSRange(english.startIndex..., in: english)) else { continue }
            var interpolation = GoatL10nSourceText.StringInterpolation(literalCapacity: english.count, interpolationCount: template.names.count)
            var start = english.startIndex
            for index in template.names.indices {
                guard let range = Range(match.range(at: index + 1), in: english) else { return nil }
                interpolation.appendLiteral(String(english[start..<range.lowerBound]))
                let value = String(english[range])
                interpolation.appendInterpolation(template.names[index] == "mode" ? callAsFunction(value) : value)
                start = range.upperBound
            }
            interpolation.appendLiteral(String(english[start...]))
            return GoatL10n.sourceText(GoatL10nSourceText(stringInterpolation: interpolation), locale: locale)
        }
        return nil
    }

    /// Words around a name or a count. What stands in the braces is carried over, translated when it is known.
    private static func fill(_ english: String) -> String? {
        for template in patterns {
            guard let match = template.pattern.firstMatch(in: english, range: NSRange(english.startIndex..., in: english)) else { continue }
            return template.names.enumerated().reduce(template.korean) { text, name in
                guard let range = Range(match.range(at: name.offset + 1), in: english) else { return text }
                let value = String(english[range])
                return text.replacingOccurrences(of: "{\(name.element)}", with: words[value] ?? value)
            }
        }
        return nil
    }

    private struct Template {
        let pattern: NSRegularExpression
        let names: [String]
        let korean: String

        init?(english: String, korean: String) {
            let parts = english.split(separator: "{", omittingEmptySubsequences: false)
            var names: [String] = []
            var expression = "^" + NSRegularExpression.escapedPattern(for: String(parts[0]))
            for part in parts.dropFirst() {
                guard let end = part.firstIndex(of: "}") else { return nil }
                names.append(String(part[..<end]))
                expression += "(.+)" + NSRegularExpression.escapedPattern(for: String(part[part.index(after: end)...]))
            }
            guard let pattern = try? NSRegularExpression(pattern: expression + "$") else { return nil }
            self.pattern = pattern
            self.names = names
            self.korean = korean
        }
    }

    /// The longest English first, so a short template never takes a sentence that has its own.
    private static let patterns: [Template] = templates
        .sorted { $0.key.count > $1.key.count }
        .compactMap { Template(english: $0.key, korean: $0.value) }

    private static let templates: [String: String] = [
        "Bot bindings ({count})":
            "봇 연결 ({count})",
        "Custom BYOB bots ({count})":
            "사용자 지정 BYOB 봇 ({count})",
        "GOAT account {account}":
            "GOAT 계정 {account}",
        "{count} linked accounts":
            "연결된 계정 {count}개",
        "Copy \"{command}\"":
            "\"{command}\" 복사",
        "Everyone in the workspace: {mode}":
            "워크스페이스의 모든 사람: {mode}",
        "Workspace {id}":
            "워크스페이스 {id}",
        "Bot {id}":
            "봇 {id}",
        "Slack tokens are entered in the GOAT desktop app on {computer}: Settings › Channels › Slack. Once Slack is connected, its status, Test ping, Reconnect and link codes work here on the phone.":
            "Slack 토큰은 {computer}의 GOAT 데스크톱 앱(설정 › 채널 › Slack)에서 입력해요. Slack이 연결되면 상태, 테스트 핑, 다시 연결, 연결 코드 기능을 휴대폰에서 바로 쓸 수 있어요.",
        "{count} connected channels":
            "연결된 채널 {count}개",
        "Disconnect and Remove stay in the GOAT desktop app on {computer}: Settings › Channels.":
            "연결 해제와 삭제는 {computer}의 GOAT 데스크톱 앱(설정 › 채널)에서 해요.",
        "{computer} is offline. Channel settings show here when it's back.":
            "{computer}이(가) 오프라인이에요. 다시 온라인이 되면 채널 설정이 여기에 표시돼요.",
        "Slack on {computer} is set up in the GOAT desktop app: Settings › Channels › Slack. There you paste the tokens, check the connection and make link codes. GOAT on this computer doesn't share Slack tokens or link codes with phones yet. You can still create the Slack app from here.":
            "{computer}의 Slack은 GOAT 데스크톱 앱의 설정 › 채널 › Slack에서 설정할 수 있어요. 거기서 토큰을 붙여 넣고 연결을 확인한 뒤 연결 코드를 만드세요. 이 컴퓨터의 GOAT는 아직 Slack 토큰이나 연결 코드를 휴대폰과 공유하지 않아요. 그래도 여기서 Slack 앱을 만들 수는 있어요.",
        "{computer} can't run Slack. Update GOAT on it to connect Slack.":
            "{computer}에서 Slack을 실행할 수 없어요. Slack을 연결하려면 해당 기기의 GOAT를 업데이트하세요.",
        "Opened @{bot} in Telegram. Tap Start there, then refresh to see your chat.":
            "Telegram에서 @{bot}을 열었어요. 거기서 시작을 누른 뒤 새로 고침하면 채팅이 나타나요.",
        "Connected {name}.":
            "{name}에 연결되었어요.",
        "{command} · expires {expiresAt}":
            "{command} · 만료 {expiresAt}",
        "Required permissions missing: {scopes}. The bot cannot answer.":
            "필수 권한이 없습니다: {scopes}. 봇이 답할 수 없습니다.",
        "To change the tokens or disconnect Slack, open the GOAT desktop app on {computer}: Settings › Channels › Slack.":
            "토큰을 바꾸거나 Slack 연결을 해제하려면 {computer}의 GOAT 데스크톱 앱에서 설정 › 채널 › Slack을 여세요.",
        "{computer}: Not set up":
            "{computer}: 설정되지 않음",
        "{computer}: Set up in the desktop app":
            "{computer}: 데스크톱 앱에서 설정",
        "{computer}: Not available on this computer":
            "{computer}: 이 컴퓨터에서 사용할 수 없음",
        "{computer}: Checking...":
            "{computer}: 확인 중...",
        "{computer}: Couldn't read Slack settings":
            "{computer}: Slack 설정을 읽지 못했어요",
        "Could not read channel capabilities from {computer}. Try again.":
            "{computer}에서 채널 기능을 읽지 못했어요. 다시 시도하세요.",
        "{platform} did not answer the ping.":
            "{platform}이(가) 핑에 응답하지 않았어요.",
    ]

    private static let words: [String: String] = [
        "No paired computer available.": "연결된 컴퓨터가 없어요.",
        "GOAT Bot home is still loading. Try again.": "GOAT Bot 홈을 불러오는 중이에요. 다시 시도하세요.",
        "GOAT Bot home changed while loading channels. Try again.": "채널을 불러오는 동안 GOAT Bot 홈이 바뀌었어요. 다시 시도하세요.",
        "Permission required to manage channel settings.": "채널 설정을 관리하려면 권한이 필요해요.",
        "Host did not return a valid OAuth onboarding URL.": "컴퓨터가 올바른 OAuth 온보딩 URL을 반환하지 않았어요.",
        "Couldn't open system browser.": "시스템 브라우저를 열지 못했어요.",
        "Couldn't reach the computer. Try again.": "컴퓨터에 연결하지 못했어요. 다시 시도하세요.",
        "Issued link code.": "연결 코드를 만들었어요.",
        "Authentication is already active": "이미 인증이 진행 중이에요",
        "Could not open authentication": "인증을 열지 못했어요",
        "Authentication cancelled": "인증이 취소되었어요",
        "System authentication unavailable": "시스템 인증을 사용할 수 없어요",
        "Sign-in was declined.": "로그인이 거부되었어요.",
        "OAuth callback did not match the allowlisted app redirect URI.": "OAuth 콜백이 허용된 앱 리디렉션 URI와 일치하지 않아요.",
        "OAuth callback did not include a handoff code.": "OAuth 콜백에 핸드오프 코드가 없어요.",
        "OAuth state reference missing. Please try connecting again.": "OAuth 상태 참조가 없어요. 다시 연결해 주세요.",
        "OAuth state mismatch. Please try connecting again.": "OAuth 상태가 일치하지 않아요. 다시 연결해 주세요.",
        "Hide": "숨기기",
        "Manage": "관리",
        "Route specific channels or chats to a dedicated GOAT bot.": "특정 채널이나 채팅을 전용 GOAT 봇으로 보내요.",
        "Remove": "제거",
        "Bot ID (e.g. main)": "봇 ID (예: main)",
        "Enter both a channel/chat ID and a bot ID.": "채널/채팅 ID와 봇 ID를 모두 입력하세요.",
        "That channel or chat already has a bot binding.": "그 채널이나 채팅에는 이미 봇 연결이 있어요.",
        "Saving...": "저장 중...",
        "Add binding": "연결 추가",
        "Discord bot token": "Discord 봇 토큰",
        "Add custom bot (BYOB)": "사용자 지정 봇 추가 (BYOB)",
        "Configure": "설정",
        "Supports @BotFather tokens and Telegram Bot API 9.6 Managed Bots (getManagedBotToken).":
            "@BotFather 토큰과 Telegram Bot API 9.6 Managed Bots(getManagedBotToken)를 지원해요.",
        "Adding another custom bot": "사용자 지정 봇을 하나 더 추가하는 중",
        "Updating existing BYOB bot": "기존 BYOB 봇을 수정하는 중",
        "Add another bot": "봇 하나 더 추가",
        "Signing secret (optional)": "서명 비밀키 (선택)",
        "Paste a bot token to continue.": "계속하려면 봇 토큰을 붙여넣으세요.",
        "Slack BYOB requires both an App token (xapp-) and Bot token (xoxb-).":
            "Slack BYOB에는 앱 토큰(xapp-)과 봇 토큰(xoxb-)이 모두 필요해요.",
        "Off": "꺼짐",
        "1-Click OAuth": "원클릭 OAuth",
        "Testing...": "테스트하는 중...",
        "Test ping": "핑 테스트",
        "Reconnecting...": "다시 연결하는 중...",
        "Reconnect": "다시 연결",
        "Generating...": "만드는 중...",
        "Make link code": "연결 코드 만들기",
        "Unlink": "연결 해제",
        "Connect one or more Slack workspaces with 1-Click OAuth.":
            "원클릭 OAuth로 하나 이상의 Slack 워크스페이스를 연결해요.",
        "Add GOAT to a Discord server with 1-Click OAuth2.": "원클릭 OAuth2로 Discord 서버에 GOAT를 추가해요.",
        "Open @trygoat_ai_bot in Telegram to pair a DM or group chat.":
            "Telegram에서 @trygoat_ai_bot을 열어 DM이나 그룹 채팅을 연결해요.",
        "1 linked account": "연결된 계정 1개",
        "Open in Telegram": "Telegram에서 열기",
        "Update bot token": "봇 토큰 업데이트",
        "Add custom bot": "사용자 지정 봇 추가",
        "Add Slack Workspace": "Slack 워크스페이스 추가",
        "Connect Slack Workspace": "Slack 워크스페이스 연결",
        "Add Discord Server": "Discord 서버 추가",
        "Connect Discord": "Discord 연결",
        "Link Another Telegram Chat": "다른 Telegram 채팅 연결",
        "Connect Telegram": "Telegram 연결",
        "Linked accounts only": "연결된 계정만",
        "Full Access": "전체 접근",
        "Auto": "자동",
        "Auto-accept edits": "편집 자동 수락",
        "Approval required": "승인 필요",
        "Custom": "사용자 지정",
        "Slack revoked the token. Paste a new one.": "Slack에서 토큰을 해지했습니다. 새 토큰을 붙여넣으세요.",
        "The Slack app was uninstalled from the workspace.": "워크스페이스에서 Slack 앱이 제거되었습니다.",
        "Slack rejected the token.": "Slack에서 토큰을 거부했습니다.",
        "A token is missing.": "토큰이 누락되었습니다.",
        "The computer has no owner account for Slack.": "이 컴퓨터에 Slack용 소유자 계정이 없습니다.",
        "The tokens belong to different workspaces.": "토큰이 서로 다른 워크스페이스에 속합니다.",
        "Another computer holds the Slack connection.": "다른 컴퓨터가 Slack 연결을 사용 중입니다.",
        "Credentials were revoked. Reconnect or update tokens on desktop.":
            "자격 증명이 취소되었어요. 데스크톱에서 다시 연결하거나 토큰을 업데이트하세요.",
        "The bot app was removed from the workspace or server.": "워크스페이스나 서버에서 봇 앱이 제거되었어요.",
        "The platform rejected the credentials.": "플랫폼에서 자격 증명을 거부했어요.",
        "Credentials are missing for this connection.": "이 연결의 자격 증명이 누락되었어요.",
        "This computer has no owner account linked for channel OAuth.":
            "이 컴퓨터에 채널 OAuth용 소유자 계정이 연결되어 있지 않아요.",
        "Tokens belong to different workspaces.": "토큰이 서로 다른 워크스페이스에 속해 있어요.",
        "Another computer currently holds this channel connection.": "현재 다른 컴퓨터가 이 채널 연결을 보유하고 있어요.",
        "Direct inbound and outbound file transfers enabled (0 B bridge egress).":
            "직접 인바운드 및 아웃바운드 파일 전송이 활성화되어 있어요 (브리지 송신 0 B).",
        "Partial direct file transfers enabled; check desktop settings for details.":
            "일부 직접 파일 전송만 활성화되어 있어요. 자세한 내용은 데스크톱 설정을 확인하세요.",
        "1-Click OAuth keeps 0 B bridge egress: direct file transfers require desktop BYOB mode.":
            "원클릭 OAuth는 브리지 송신 0 B를 유지하므로, 직접 파일 전송은 데스크톱 BYOB 모드가 필요해요.",
        "Direct file transfers are off for this connection.": "이 연결에서는 직접 파일 전송이 꺼져 있어요.",
        "Generate link code": "연결 코드 만들기",
        "Try again": "다시 시도",
        "Linked accounts": "연결된 계정",
        "Agent tools": "에이전트 도구",
        "These switches apply to people writing to the bot in Slack. Your GOAT conversations can use these tools; search still needs its opt-in and your user token.":
            "아래 설정은 Slack에서 봇에게 말하는 사람에게 적용됩니다. 내 GOAT 대화에서는 이 도구를 사용할 수 있으며, 검색에는 켜기 설정과 사용자 토큰이 필요합니다.",
        "Member lookup": "멤버 조회",
        "Let people in Slack look up members.": "Slack에서 말하는 사람이 멤버를 찾을 수 있습니다.",
        "Channel history": "채널 기록",
        "Let people in Slack read the channels you allow.": "Slack에서 말하는 사람이 허용한 채널을 읽을 수 있습니다.",
        "Add at least one channel. History stays off until a channel is allowed.":
            "채널을 하나 이상 추가하세요. 허용한 채널이 있어야 기록이 켜집니다.",
        "Use a Slack channel ID that starts with C or G.": "C 또는 G로 시작하는 Slack 채널 ID를 사용하세요.",
        "Add": "추가",
        "Search": "검색",
        "Allow Slack search. This switch and your user token are required in your GOAT conversations too.":
            "Slack 검색을 허용합니다. 내 GOAT 대화에서도 이 설정과 사용자 토큰이 필요합니다.",
        "A user token is saved on the computer.": "컴퓨터에 사용자 토큰이 저장되어 있습니다.",
        "Search needs a user token. Add it in the GOAT desktop app: Settings › Channels › Slack.":
            "검색에는 사용자 토큰이 필요합니다. GOAT 데스크톱 앱의 설정 › 채널 › Slack에서 추가하세요.",
        "New permissions work after you add them to your Slack app and reinstall it. The manifest includes the tools turned on above.":
            "새 권한은 Slack 앱에 추가하고 앱을 다시 설치하면 적용됩니다. 매니페스트에는 위에서 켠 도구가 들어 있습니다.",
        "Save tools": "도구 저장",
        "Hide the Slack app manifest": "Slack 앱 매니페스트 숨기기",
        "Show the Slack app manifest with these permissions": "이 권한이 들어간 Slack 앱 매니페스트 보기",
        "Channels": "채널",
        "1 connected channel": "연결된 채널 1개",
        "Refresh": "새로고침",
        "From your GOAT conversations, the bot can list channels, look up members, read channels and threads, and send messages. Member lists need Server Members Intent; message text needs Message Content Intent (Developer Portal > Bot > Privileged Gateway Intents). People writing in Discord cannot use these tools.":
            "내 GOAT 대화에서 봇이 채널 목록과 멤버를 찾고 채널과 스레드를 읽고 메시지를 보낼 수 있습니다. 멤버 목록에는 Server Members Intent, 메시지 내용에는 Message Content Intent가 필요합니다 (Developer Portal > Bot > Privileged Gateway Intents). Discord에서 말하는 사람은 이 도구를 사용할 수 없습니다.",
        "Connecting...": "연결 중...",
        "Pair a computer to connect Slack, Discord, or Telegram. Channels run on the computer GOAT Bot works from.":
            "Slack, Discord 또는 Telegram을 연결하려면 컴퓨터를 연결하세요. 채널은 GOAT Bot이 실행되는 컴퓨터에서 동작해요.",
        "Checking...": "확인 중...",
        "The computer did not return an onboarding URL.": "컴퓨터가 온보딩 URL을 반환하지 않았어요.",
        "Telegram deep-link URL was rejected.": "Telegram 딥링크 URL이 거부되었어요.",
        "Couldn't open Telegram on this device.": "이 기기에서 Telegram을 열지 못했어요.",
        "Malformed OAuth callback URL.": "OAuth 콜백 URL 형식이 올바르지 않습니다.",
        "The computer finished OAuth without returning the connection.":
            "컴퓨터가 OAuth를 완료했지만 연결 정보를 반환하지 않았어요.",
        "Connection was cancelled.": "연결이 취소되었어요.",
        "Saved custom bot connection.": "사용자 지정 봇 연결을 저장했어요.",
        "Saved bot binding.": "봇 연결을 저장했어요.",
        "Reconnect requested.": "다시 연결을 요청했어요.",
        "The action could not be completed. Try again.": "작업을 완료하지 못했어요. 다시 시도해 주세요.",
        "Copied. Paste it in a message to the bot.": "복사했어요. 봇에게 보내는 메시지에 붙여넣으세요.",
        "Copy the link command": "연결 명령 복사",
        "Create the Slack app": "Slack 앱 만들기",
        "Recommended": "추천",
        "Minimal": "최소",
        "Full agent: DMs, mentions, channel messages, files and reactions.":
            "전체 에이전트: DM, 멘션, 채널 메시지, 파일, 반응.",
        "DMs and mentions only.": "DM과 멘션만.",
        "Couldn't open Slack. Copy the YAML and paste it in Slack › Create New App › From a manifest.":
            "Slack을 열지 못했어요. YAML을 복사한 뒤 Slack › Create New App › From a manifest에 붙여넣으세요.",
        "Create Slack App ↗": "Slack 앱 만들기 ↗",
        "Copied the manifest YAML.": "매니페스트 YAML을 복사했어요.",
        "Copy Manifest YAML": "매니페스트 YAML 복사",
        "1. Create Slack App opens Slack with this manifest. Pick a workspace and choose Create.":
            "1. Slack 앱 만들기를 누르면 이 매니페스트로 Slack이 열려요. 워크스페이스를 선택하고 Create를 누르세요.",
        "2. Choose Install to Workspace, then copy the Bot User OAuth Token (xoxb-) from OAuth & Permissions.":
            "2. Install to Workspace를 선택한 뒤 OAuth & Permissions에서 Bot User OAuth Token(xoxb-)을 복사하세요.",
        "3. In Basic Information › App-Level Tokens, make a token with connections:write and copy it (xapp-).":
            "3. Basic Information › App-Level Tokens에서 connections:write 권한으로 토큰을 만들어 복사하세요(xapp-).",
        "4. Paste both tokens into the GOAT desktop app (Settings › Channels › Slack) and connect.":
            "4. 두 토큰을 GOAT 데스크톱 앱(Settings › Channels › Slack)에 붙여넣고 연결하세요.",
        "This link is long and may open without the manifest. Use Copy Manifest YAML instead.":
            "이 링크가 길어서 매니페스트 없이 열릴 수 있어요. 대신 매니페스트 YAML 복사를 사용하세요.",
        "People lookup": "사람 찾기",
        "Direct messages": "다이렉트 메시지",
        "Read channels the bot is not in": "봇이 참여하지 않은 채널 읽기",
        "Post without joining": "참여하지 않고 메시지 보내기",
        "Group direct messages": "그룹 다이렉트 메시지",
        "Workspace name": "워크스페이스 이름",
        "All permissions present.": "모든 권한이 있습니다.",
        "Missing permissions for agent tools:": "에이전트 도구에 필요한 권한이 없습니다:",
        "How to fix": "해결 방법",
        "Add the scopes under OAuth & Permissions > Bot Token Scopes, or update the app from the manifest shown here. Then reinstall the app to the workspace; Slack asks for approval again.":
            "OAuth & Permissions > Bot Token Scopes에서 권한을 추가하거나 여기에 표시된 매니페스트로 앱을 업데이트하세요. 그런 다음 워크스페이스에 앱을 다시 설치하면 Slack에서 다시 승인을 요청합니다.",
        "Permissions not checked yet; they show after the connection runs.":
            "권한을 아직 확인하지 않았습니다. 연결이 실행되면 표시됩니다.",
        "All": "전체",
        "Channel ID": "채널 ID",
        "Could not open Telegram": "Telegram을 열지 못했어요.",
        "Sign-in is not available for this app build. Use the production app or configure a custom bot.":
            "이 앱 빌드에서는 로그인할 수 없어요. 정식 앱을 쓰거나 사용자 지정 봇을 설정하세요.",
        "Channel settings saved.": "채널 설정을 저장했어요.",
        "Channel routing saved.": "봇 연결을 저장했어요.",
        "Agent tools saved.": "에이전트 도구를 저장했어요.",
        "Unlinked account.": "계정 연결을 해제했어요.",
        "Unlinked Slack user.": "Slack 사용자 연결을 해제했어요.",
        "Reconnecting channel.": "채널을 다시 연결하는 중이에요.",
        "Reconnecting Slack.": "Slack을 다시 연결하는 중이에요.",
        "Connection check completed.": "연결 확인을 마쳤어요.",
        "5. Make a link code and DM the bot “link CODE”.": "5. 연결 코드를 만들고 봇에게 DM으로 “link CODE”를 보내세요.",
        "Connected": "연결됨",
        "Connecting": "연결 중",
        "Reconnecting": "다시 연결 중",
        "Error": "오류",
        "Failed": "실패",
        "Disconnected": "연결 끊김",
        "Online": "온라인",
        "Ready": "준비됨",
        "Where this bot listens": "봇이 듣는 채널",
        "All channels": "모든 채널",
        "Chosen channels only": "선택한 채널만",
        "No channel is chosen yet, so the bot hears nothing here.": "아직 선택한 채널이 없어서 봇이 아무 메시지도 받지 않아요.",
        "Choose at least one channel.": "채널을 하나 이상 선택하세요.",
        "That channel is already chosen.": "이미 선택한 채널이에요.",
        "Save channels": "채널 저장",
        "Channel or chat ID": "채널 또는 채팅 ID",
    ]
}
