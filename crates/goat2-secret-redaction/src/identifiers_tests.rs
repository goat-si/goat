use serde_json::json;

use super::*;

const UDID_NEW: &str = "00008140-001A2B3C4D5E001E";
const UDID_OLD: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
const SIMULATOR: &str = "7F48C86F-2ED9-4006-9172-0D77F2046F44";

fn scrub(text: &str) -> String {
    let mut names = Pseudonyms::new();
    let once = names.scrub(text);
    assert_eq!(names.scrub(&once), once, "a second pass changed {text:?}");
    assert_eq!(scrub_fresh(&once), once, "a later export changed {text:?}");
    once
}

fn scrub_fresh(text: &str) -> String {
    Pseudonyms::new().scrub(text)
}

#[test]
fn addresses_are_replaced_in_every_form_errors_use() {
    for (text, want) in [
        (
            "connect 192.168.1.24:8443 refused",
            "connect [IP_1]:8443 refused",
        ),
        (
            "from 10.0.0.7, 10.0.0.7 and 10.0.0.8",
            "from [IP_1], [IP_1] and [IP_2]",
        ),
        (
            "dial tcp [fe80::1c3e:aff:fe12:9b%en0]:443: refused",
            "dial tcp [IP_1]:443: refused",
        ),
        ("dial tcp [2001:db8::17]:443", "dial tcp [IP_1]:443"),
        (
            "lookup [2001:db8::17: missing bracket",
            "lookup [IP_1]: missing bracket",
        ),
        (
            "no route to 2001:db8::17: timed out",
            "no route to [IP_1]: timed out",
        ),
        ("peer=fd7a:115c:a1e0::ab12.", "peer=[IP_1]."),
        (
            "2001:0db8:85a3:0000:0000:8a2e:0370:7334 left",
            "[IP_1] left",
        ),
        ("addr:2001:db8::17", "addr:[IP_1]"),
        ("mapped ::ffff:192.168.1.24 closed", "mapped [IP_1] closed"),
        (r"failed\n192.168.1.24\nfe80::1", r"failed\n[IP_2]\n[IP_1]"),
        ("http://192.168.1.24:80/x", "http://[IP_1]:80/x"),
        ("ws://[fd00::12]:9/x", "ws://[IP_1]:9/x"),
        ("no route to dead:beef::cafe", "no route to [IP_1]"),
        ("dial [dead::beef]:443", "dial [IP_1]:443"),
        ("peer=dead::beef", "peer=[IP_1]"),
    ] {
        assert_eq!(scrub(text), want);
    }
}

#[test]
fn text_that_only_resembles_an_address_stays() {
    for text in [
        "listening on 127.0.0.1:4310 and [::1]:4310 and 0.0.0.0",
        "goat2_host::ws::phone failed at 12:34:56.789",
        "std::f32::consts and a::b and de::Error and dead::beef",
        "version v1.2.3.4, build 10.0.19045.4291, 1.2.3.4.5",
        "2026-12-27T10:11:12.123456789+00:00",
        "SHA256 AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89",
        "[REDACTED] [REDACTED_PATH] ?[REDACTED_QUERY]",
        "+20 files, 3/4 done, -1 left",
    ] {
        assert_eq!(scrub(text), text);
    }
}

#[test]
fn mac_addresses_are_replaced_with_and_without_colons() {
    let mut names = Pseudonyms::new();
    let text =
        "bssid a4:83:e7:12:9b:0c, A4-83-E7-12-9B-0C, a483.e712.9b0c, a483e7129b0c (8:0:27:1:2:3)";
    let out = names.scrub(text);
    assert_eq!(out, "bssid [MAC_1], [MAC_1], [MAC_1], [MAC_1] ([MAC_2])");
    assert_eq!(names.scrub(&out), out);
    for text in [
        "commit a483e7129b0c",
        "0.1.0-nightly+a483e7129b0c",
        "ref 550e8400-e29b-41d4-a716-446655440000",
        "00:00:00:00:00:00",
        "123456789012 bytes",
    ] {
        assert_eq!(scrub(text), text);
    }
    assert_eq!(scrub("mac=001122334455"), "mac=[MAC_1]");
}

#[test]
fn device_ids_are_replaced_in_full_and_short_and_keep_one_name() {
    let text = format!(
        "00008140 lost, {UDID_NEW} gone, …001E and 4D5E001E, {} again, {UDID_OLD}, {SIMULATOR}, 7F48C86F",
        UDID_NEW.to_lowercase()
    );
    let mut names = Pseudonyms::new();
    names.learn(&text);
    assert_eq!(names.replaced(), 0, "reading ahead counts nothing");
    let out = names.scrub(&text);
    assert_eq!(names.replaced(), 8);
    // Each device keeps one number, whichever form comes first.
    let one = "[DEVICE_1]";
    assert_eq!(
        out,
        format!(
            "{one} lost, {one} gone, …{one} and {one}, {one} again, [DEVICE_2], [DEVICE_3], [DEVICE_3]"
        )
    );
    assert_eq!(names.scrub(&out), out);

    assert_eq!(
        scrub("udid: 001E, serial=R5CT10ABCDE"),
        "udid: [DEVICE_1], serial=[DEVICE_2]"
    );
    assert_eq!(scrub("device=bridge-0123456789abcdef"), "device=[DEVICE_1]");
    for word in ["simulator", "Device", "udid:"] {
        let text = format!("{word} 7f48c86f-2ed9-4006-9172-0d77f2046f44 is gone");
        assert_eq!(scrub(&text), format!("{word} [DEVICE_1] is gone"));
    }
    let path = "/CoreSimulator/Devices/7f48c86f-2ed9-4006-9172-0d77f2046f44/data";
    assert_eq!(scrub(path), "/CoreSimulator/Devices/[DEVICE_1]/data");
    // Ids of this app, models and words stay.
    for text in [
        "run 550e8400-e29b-41d4-a716-446655440000",
        "device=iPhone15,2 device: ready serial: none",
        "device=emulator-5554",
    ] {
        assert_eq!(scrub(text), text);
    }
}

#[test]
fn chat_and_person_ids_are_replaced_by_name_and_by_shape() {
    for (text, want) in [
        ("chat_id=-1001234567890 failed", "chat_id=[CHAT_1] failed"),
        ("supergroup -1001234567890", "supergroup [CHAT_1]"),
        ("chat 123456789 muted", "chat [CHAT_1] muted"),
        (
            "team_id=T01ABCDEF23 channel_id=C01ABCDEF23 slack_user_id=U01ABCDEF23",
            "team_id=[CHAT_1] channel_id=[CHAT_2] slack_user_id=[PERSON_1]",
        ),
        ("slack:C01ABCDEF23", "slack:[CHAT_1]"),
        ("<@U01ABCDEF23> asked", "<@[CHAT_1]> asked"),
        ("discord 123456789012345678 gone", "discord [CHAT_1] gone"),
        ("to 821012345678@s.whatsapp.net", "to [CHAT_1]"),
        ("group 1203630212345@g.us", "group [CHAT_1]"),
        ("sender +821012345678", "sender [PERSON_1]"),
        (r#"{\"chatId\":\"98765\"}"#, r#"{\"chatId\":\"[CHAT_1]\"}"#),
        (
            "personId: Some(\"p-77120\")",
            "personId: Some(\"[PERSON_1]\")",
        ),
        ("userId=dave", "userId=[PERSON_1]"),
        ("userId: alice", "userId: [PERSON_1]"),
        (
            "chatId: general, senderId: \"mina\"",
            "chatId: [CHAT_1], senderId: \"[PERSON_1]\"",
        ),
    ] {
        assert_eq!(scrub(text), want);
    }
    for text in [
        "chat: the reply failed, user: none, channel closed",
        "user_id=null chat_id=None user_id: missing, chat_id is required, chat_id: required",
        "CONTINUED UNAVAILABLE DEADLINE",
        "slack: 3 messages",
    ] {
        assert_eq!(scrub(text), text);
    }
}

#[test]
fn json_fields_are_judged_by_their_name_also_as_numbers() {
    let value = json!({
        "chatId": -1001234567890_i64,
        "fields": { "channel_id": "C01ABCDEF23", "udid": UDID_NEW, "count": 1234567, "user_id": null },
        "message": "phone 00008140 left the chat 98765 (R5CT10ABCDE)",
        "serial": "R5CT10ABCDE",
        "10.1.2.3": true,
    });
    let mut names = Pseudonyms::new();
    names.learn_json(&value);
    let out = names.scrub_json(value);
    let text = out.to_string();
    for gone in [
        "1234567890",
        "C01ABCDEF23",
        "00008140",
        "98765",
        "R5CT10ABCDE",
        "10.1.2.3",
    ] {
        assert!(!text.contains(gone), "{gone} is left in {text}");
    }
    assert_eq!(out["fields"]["count"], 1_234_567);
    assert!(out["fields"]["user_id"].is_null());
    assert!(
        out["message"]
            .as_str()
            .unwrap()
            .contains(out["serial"].as_str().unwrap())
    );
    assert_eq!(names.scrub_json(out.clone()), out);
    assert!(!has_identifiers(&text));
}

#[test]
fn a_hostile_text_costs_no_more_than_its_length() {
    for unit in [
        "1:",
        "::",
        "a:",
        "1.",
        "[[IP_",
        "…",
        "chat_id=",
        "C0",
        "-100",
        "0000:",
        "deviceIds=[",
        r#"deviceIds=["a"#,
        r#"deviceIds=["0Z1", "#,
        "deviceIds=0Z1,",
        "deviceIds=",
        "deviceIds:",
        "deviceIds=x|",
        "|deviceIds=|",
        "a|",
        "&chat=",
        r#"[""#,
        r"deviceIds=[\\",
        "commit ",
        "commit a483e7129b0c ",
        "t.me/c/12345/",
        "version 1.2.3.4 ",
        "a-",
    ] {
        let text = unit.repeat(200_000 / unit.len());
        let _ = scrub_fresh(&text);
    }
}

#[test]
fn the_client_and_the_host_clean_a_text_the_same_way() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("../tests/fixtures/identifiers.json")).unwrap();
    for case in vectors["cases"].as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        let mut ids = Pseudonyms::new();
        ids.learn(text);
        let scrubbed = ids.scrub(text);
        assert_eq!(scrubbed, case["scrubbed"].as_str().unwrap());
        assert!(!has_identifiers(&scrubbed), "{scrubbed}");
    }
}

#[test]
fn a_name_that_a_field_called_an_id_is_replaced_everywhere() {
    let mut ids = Pseudonyms::new();
    ids.learn_json(&json!({ "userId": "alice", "channelId": "general" }));
    assert_eq!(
        ids.scrub("Alice failed, malice did not"),
        "[PERSON_1] failed, malice did not"
    );
    assert_eq!(ids.scrub("a general failure"), "a general failure");
}

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn commit_ids_and_versions_stay() {
    for text in [
        format!("commit {COMMIT} broke"),
        format!("GIT_SHA={COMMIT}, commit_hash: \"{COMMIT}\""),
        format!("git checkout {COMMIT}"),
        format!("https://github.com/o/r/commit/{COMMIT}"),
        "git show a483e7129b0c, headSha=a483e7129b0c".to_owned(),
        "version 1.2.3.4, osVersion: \"12.0.0.1\", app_version=1.2.3.4".to_owned(),
        "goat 0.1.1-nightly.20261228.2+a483e7129b0c".to_owned(),
    ] {
        assert_eq!(scrub(&text), text);
    }
    // One commit is one thing, also where a line of a log does not say that it is one.
    let log =
        format!("{COMMIT} fix(phone), a483e7129b0c fix(web), commit {COMMIT}, commit a483e7129b0c");
    let mut names = Pseudonyms::new();
    names.learn(&log);
    assert_eq!(names.scrub(&log), log);
    // The words next to it do not protect an id of a phone or an address.
    assert_eq!(
        scrub(&format!("commit failed on device {UDID_OLD}")),
        "commit failed on device [DEVICE_1]"
    );
    assert_eq!(
        scrub("version check at 10.0.0.5"),
        "version check at [IP_1]"
    );
    // Four numbers that more likely are an address stay one behind the word version.
    for text in [
        "server 10.0.0.5",
        "version 10.0.0.5",
        "version 73.162.42.17",
    ] {
        let word = text.split(' ').next().unwrap();
        assert_eq!(scrub(text), format!("{word} [IP_1]"));
    }
    assert_eq!(scrub("version 1.2.3.4:8080"), "version [IP_1]:8080");
    // A value that something names as a phone or a network card is not a commit anywhere else.
    let mut names = Pseudonyms::new();
    let text =
        format!("commit {UDID_OLD}, git show 001122334455, udid={UDID_OLD}, ether 001122334455");
    names.learn(&text);
    assert_eq!(
        names.scrub(&text),
        "commit [DEVICE_1], git show [MAC_1], udid=[DEVICE_1], ether [MAC_1]"
    );
}

#[test]
fn compact_mac_addresses_are_replaced_after_the_name_of_an_interface() {
    for (text, want) in [
        ("ether 001122334455 up", "ether [MAC_1] up"),
        ("mac address 001122334455", "mac address [MAC_1]"),
        ("MAC: 001122334455", "MAC: [MAC_1]"),
        ("wifiAddress=001122334455", "wifiAddress=[MAC_1]"),
        ("bssid A483E7129B0C", "bssid [MAC_1]"),
    ] {
        assert_eq!(scrub(text), want);
    }
    for text in [
        "hmac 001122334455",
        "size 001122334455",
        "ether 000000000000",
    ] {
        assert_eq!(scrub(text), text);
    }
}

#[test]
fn chat_ids_in_links_are_replaced() {
    for (text, want) in [
        (
            "https://discord.com/channels/123456789012345678/987654321098765432 failed",
            "https://discord.com/channels/[CHAT_1]/[CHAT_2] failed",
        ),
        (
            "GET /api/v10/channels/123456789012345678/messages",
            "GET /api/v10/channels/[CHAT_1]/messages",
        ),
        ("/guilds/123456789012345678", "/guilds/[CHAT_1]"),
        ("https://t.me/c/1234567890/55", "https://t.me/c/[CHAT_1]/55"),
        ("discord/123456789012345678", "discord/[CHAT_1]"),
    ] {
        assert_eq!(scrub(text), want);
    }
    for text in ["/runs/123456789012345678", "/channels/nightly/5"] {
        assert_eq!(scrub(text), text);
    }
}

#[test]
fn lists_and_longer_field_names_hold_ids_too() {
    let value = json!({
        "deviceIds": ["001E", "R5CT10ABCDE"],
        "channelIds": ["98765", "eng-private"],
        "targetDeviceId": "00AF",
        "wifiMac": "001122334455",
        "telegramChat": 123_456_789,
        "commit": COMMIT,
        "shortCommit": "a483e7129b0c",
        "version": "1.2.3.4",
        "osVersion": "1.2.3.4-beta.1",
        "releaseChannel": "nightly",
        "counts": [123_456_789, 5],
    });
    let mut names = Pseudonyms::new();
    names.learn_json(&value);
    let out = names.scrub_json(value.clone());
    let text = out.to_string();
    for gone in [
        "001E",
        "R5CT10ABCDE",
        "98765\"",
        "eng-private",
        "00AF",
        "001122334455",
    ] {
        assert!(!text.contains(gone), "{gone} is left in {text}");
    }
    assert_eq!(out["telegramChat"], "[CHAT_3]");
    for kept in [
        "commit",
        "shortCommit",
        "version",
        "osVersion",
        "releaseChannel",
        "counts",
    ] {
        assert_eq!(out[kept], value[kept], "{kept}");
    }
}

#[test]
fn a_build_field_is_kept_only_when_all_of_it_is_a_commit_or_version() {
    for (name, text) in [
        ("commit", COMMIT),
        ("gitSha", "a483e7129"),
        ("serverVersion", "0.1.1-nightly.20261228.2+a483e7129b0c"),
        ("version", "v1.2.3.4"),
    ] {
        assert!(is_build_field(name, text), "{name}={text}");
    }
    for (name, text) in [
        ("host", "1.2.3.4"),
        ("udid", COMMIT),
        ("commit", "0123456789abcdef0123456789abcdef"),
        ("version", "1.2.3.4 at 10.0.0.5"),
        ("version", "1.2.3-00008140-001A2B3C4D5E001E"),
        ("version", "1.2.3-0123456789abcdef0123456789abcdef"),
        ("version", "1.2.3.4:8080"),
        ("api_key_version", COMMIT),
    ] {
        assert!(!is_build_field(name, text), "{name}={text}");
    }
}

#[test]
fn the_secret_pass_of_an_export_keeps_commits_and_leaves_phones_to_the_markers() {
    let mut names = Pseudonyms::new();
    for (text, want) in [
        (
            format!("commit {COMMIT} broke"),
            format!("commit {COMMIT} broke"),
        ),
        (
            format!("udid {UDID_OLD} lost"),
            "udid [DEVICE_1] lost".to_owned(),
        ),
    ] {
        let clean = names.redact_diagnostic(&text);
        assert_eq!(names.scrub(&clean), want);
    }
    // Everything else with this shape can be a key.
    for text in [
        format!("bare {COMMIT}"),
        format!("token={COMMIT}"),
        format!("key: {COMMIT}"),
        format!("git token {COMMIT}"),
        format!("token sha={COMMIT}"),
        format!("password sha {COMMIT}"),
        format!("sha1 {COMMIT}"),
        format!("Bearer {COMMIT}"),
        format!("commit {COMMIT}{COMMIT}"),
        format!("commit {COMMIT}, api_key=abcdefgh{COMMIT}"),
    ] {
        let clean = Pseudonyms::new().redact_diagnostic(&text);
        let last = clean.rfind(crate::replacement());
        assert!(last.is_some(), "{text:?} gave {clean:?}");
        let left = clean.matches(COMMIT).count();
        assert_eq!(
            left,
            usize::from(text.starts_with(&format!("commit {COMMIT},"))),
            "{clean}"
        );
    }
    assert_eq!(
        Pseudonyms::new().redact_diagnostic("key: abcdefgh12345, all fine"),
        crate::redact_diagnostic("key: abcdefgh12345, all fine")
    );
}

#[test]
fn numbers_of_an_earlier_pass_are_not_given_out_again() {
    let mut names = Pseudonyms::new();
    names.reserve("[IP_1] and [IP_7], [DEVICE_2], [REDACTED]");
    assert_eq!(
        names.scrub("10.1.2.3, [IP_1], udid=001E, chat_id=98765"),
        "[IP_8], [IP_1], udid=[DEVICE_3], chat_id=[CHAT_1]"
    );
}

#[test]
fn a_word_after_a_sign_of_several_bytes_is_read_whole() {
    for (text, want) in [
        ("…wlan a483e7129b0c", "…wlan [MAC_1]"),
        ("기기mac a483e7129b0c", "기기mac [MAC_1]"),
        ("…commit a483e7129b0c", "…commit a483e7129b0c"),
        ("“version 1.2.3.4”", "“version 1.2.3.4”"),
        (
            "…phone 7f48c86f-2ed9-4006-9172-0d77f2046f44",
            "…phone [DEVICE_1]",
        ),
    ] {
        assert_eq!(scrub(text), want);
    }
}

#[test]
fn words_that_only_end_like_a_name_say_nothing() {
    assert_eq!(scrub("conversion 8.8.8.8"), "conversion [IP_1]");
    assert_eq!(scrub("inversion=9.9.9.9"), "inversion=[IP_1]");
    assert_eq!(
        scrub("logs/telegram/20261228/a"),
        "logs/telegram/20261228/a"
    );
    assert_eq!(scrub("telegram/123456789"), "telegram/[CHAT_1]");
}

#[test]
fn a_phone_named_in_a_sentence_is_never_a_commit() {
    for text in [
        format!("udid {UDID_OLD}, commit {UDID_OLD}"),
        format!("commit {UDID_OLD}, then iPhone {UDID_OLD}"),
    ] {
        let mut names = Pseudonyms::new();
        names.learn(&text);
        let clean = names.redact_diagnostic(&text);
        let out = names.scrub(&clean);
        assert_eq!(out.matches("[DEVICE_1]").count(), 2, "{out}");
    }
}

#[test]
fn a_mac_address_with_dots_and_only_digits_is_replaced_after_its_name() {
    assert_eq!(scrub("mac 0011.2233.4455 left"), "mac [MAC_1] left");
    assert_eq!(
        scrub("mac 0011.2233.4455, ether 001122334455"),
        "mac [MAC_1], ether [MAC_1]"
    );
    assert_eq!(scrub("mac 0011.2233.4455.6677"), "mac 0011.2233.4455.6677");
}

#[test]
fn a_word_of_another_sentence_or_line_does_not_make_a_key_a_commit() {
    for text in [
        format!("the last commit.\n{COMMIT}"),
        format!("no commit, {COMMIT}"),
        format!("commit\n{COMMIT}"),
        format!("git show\n{COMMIT}"),
        format!("commit: ; {COMMIT}"),
    ] {
        let clean = Pseudonyms::new().redact_diagnostic(&text);
        assert!(!clean.contains(COMMIT), "{clean}");
    }
    for text in [
        format!("commit: **{COMMIT}**"),
        format!("commit ({COMMIT})"),
        format!("\\\"commit\\\":\\\"{COMMIT}\\\""),
    ] {
        assert_eq!(Pseudonyms::new().redact_diagnostic(&text), text);
        assert_eq!(scrub(&text), text);
    }
    assert_eq!(scrub("new version, 1.2.3.4"), "new version, [IP_1]");
}

#[test]
fn a_known_phone_is_never_a_commit_in_capitals_or_in_part() {
    let full = |text: &str| {
        let mut names = Pseudonyms::new();
        names.learn(text);
        let clean = names.redact_diagnostic(text);
        names.scrub(&clean)
    };
    assert_eq!(
        full(&format!(
            "udid {}, commit {UDID_OLD}",
            UDID_OLD.to_uppercase()
        )),
        "udid [DEVICE_1], commit [DEVICE_1]"
    );
    assert_eq!(
        full("udid=00008140-001A2B3C4D5E001E, commit 00008140001a"),
        "udid=[DEVICE_1], commit [DEVICE_1]"
    );
    let mut names = Pseudonyms::new();
    let value = json!({ "commit": "00008140001a", "udid": UDID_NEW });
    names.learn_json(&value);
    assert_eq!(names.scrub_json(value)["commit"], "[DEVICE_1]");
    // The short form of a commit is no short form of a phone.
    let log = format!("{COMMIT} fix(phone), commit {}", &COMMIT[..12]);
    let mut names = Pseudonyms::new();
    names.learn(&log);
    assert!(
        names
            .scrub(&log)
            .ends_with(&format!("commit {}", &COMMIT[..12]))
    );
}

#[test]
fn a_mac_address_with_dots_is_replaced_after_a_network_card() {
    assert_eq!(scrub("eth0: 0011.2233.4455"), "eth0: [MAC_1]");
    assert_eq!(scrub("wlan0 0011.2233.4455 up"), "wlan0 [MAC_1] up");
    // Without a name these are numbers, and a counter of a card is no address.
    for text in ["sizes 1234.5678.9012", "eth0: 123456789012 bytes"] {
        assert_eq!(scrub(text), text);
    }
}

#[test]
fn ids_in_a_list_inside_a_text_are_replaced() {
    for (text, want) in [
        (
            r#"deviceIds=["001E", "00AF"] left"#,
            r#"deviceIds=["[DEVICE_1]", "[DEVICE_2]"] left"#,
        ),
        (
            r#"Hub { device_ids: ["001E", "00AF"], n: 2 }"#,
            r#"Hub { device_ids: ["[DEVICE_1]", "[DEVICE_2]"], n: 2 }"#,
        ),
        (
            r#"channelIds=[98765, "eng-private"]"#,
            r#"channelIds=[[CHAT_1], "[CHAT_2]"]"#,
        ),
        (
            r#"{"channelIds":["98765","eng-private"]}"#,
            r#"{"channelIds":["[CHAT_1]","[CHAT_2]"]}"#,
        ),
        (
            r#"{\"channelIds\":[\"98765\",\"eng-private\"]}"#,
            r#"{\"channelIds\":[\"[CHAT_1]\",\"[CHAT_2]\"]}"#,
        ),
        (
            r#"\\\"deviceIds\\\":[\\\"001E\\\"]"#,
            r#"\\\"deviceIds\\\":[\\\"[DEVICE_1]\\\"]"#,
        ),
        (
            "device_ids: [\n    \"001E\",\n    \"00AF\",\n]",
            "device_ids: [\n    \"[DEVICE_1]\",\n    \"[DEVICE_2]\",\n]",
        ),
        (
            r#"device_ids: [\n    \"001E\",\n]"#,
            r#"device_ids: [\n    \"[DEVICE_1]\",\n]"#,
        ),
        (
            r#"device_ids: Some([DeviceId("001E"), DeviceId("00AF")])"#,
            r#"device_ids: Some([DeviceId("[DEVICE_1]"), DeviceId("[DEVICE_2]")])"#,
        ),
        (
            r#"user_ids: {"alice", "bob"}"#,
            r#"user_ids: {"[PERSON_1]", "[PERSON_2]"}"#,
        ),
        ("deviceIds=[001E 00AF]", "deviceIds=[[DEVICE_1] [DEVICE_2]]"),
        (
            "deviceIds=['001E', None, '00AF']",
            "deviceIds=['[DEVICE_1]', None, '[DEVICE_2]']",
        ),
        (
            "macAddresses=[001122334455, 001122334466]",
            "macAddresses=[[MAC_1], [MAC_2]]",
        ),
        // Other signs between the name and the list, or none.
        (
            r#"found deviceIds ["001E", "00AF"]"#,
            r#"found deviceIds ["[DEVICE_1]", "[DEVICE_2]"]"#,
        ),
        ("deviceIds => [001E]", "deviceIds => [[DEVICE_1]]"),
        (
            r#"channel_ids -> ["eng-private"]"#,
            r#"channel_ids -> ["[CHAT_1]"]"#,
        ),
        // A list that a log line cut off.
        (
            r#"deviceIds=["001E", "00A"#,
            r#"deviceIds=["[DEVICE_1]", "[DEVICE_2]"#,
        ),
        // No brackets.
        (
            "deviceIds=001E,00AF left",
            "deviceIds=[DEVICE_1],[DEVICE_2] left",
        ),
        ("userIds=alice,bob", "userIds=[PERSON_1],[PERSON_2]"),
        ("deviceIds: 001E, 00AF", "deviceIds: [DEVICE_1], [DEVICE_2]"),
        (
            r#"deviceIds: "001E, 00AF""#,
            r#"deviceIds: "[DEVICE_1], [DEVICE_2]""#,
        ),
    ] {
        assert_eq!(scrub(text), want);
        assert!(has_identifiers(text), "{text}");
    }
    // The last of many items is as private as the first.
    let long = format!("deviceIds=[{}\"00AF\"]", "\"none\", ".repeat(5_000));
    assert!(!scrub(&long).contains("00AF"));
}

#[test]
fn a_list_of_something_else_stays() {
    for text in [
        "counts=[123456789, 5] sizes: [1234, 5678]",
        "devices: [ready, busy] channels: [\"nightly\", \"stable\"]",
        "deviceIds=[] channelIds: [null, None] userIds: []",
        "deviceIds: [none of them was found]",
        "deviceId: [timeout] no answer",
        "devices: {\"count\": 2, \"state\": \"ready\"}",
        "commits=[\"a483e7129b0c\", \"b483e7129b0c\"]",
        "deviceIds: missing, 3 retries",
        "--device-ids [ids] channelIds (optional) userIds [required]",
    ] {
        assert_eq!(scrub(text), text);
    }
}

#[test]
fn a_json_field_with_ids_in_one_text_is_a_list_too() {
    let mut names = Pseudonyms::new();
    let out = names.scrub_json(json!({
        "deviceIds": "001E, 00AF",
        "channelIds": "eng-private",
        "userIds": "none of them",
    }));
    assert_eq!(out["deviceIds"], "[DEVICE_1], [DEVICE_2]");
    assert_eq!(out["channelIds"], "[CHAT_1]");
    assert_eq!(out["userIds"], "none of them");
    assert_eq!(names.scrub_json(out.clone()), out);
}

#[test]
fn a_list_ends_where_the_next_field_begins() {
    for (text, want) in [
        // The next field is a list of ids with a name of its own.
        (
            r#"devices=2, deviceIds=["001E", "00AF"]"#,
            r#"devices=2, deviceIds=["[DEVICE_1]", "[DEVICE_2]"]"#,
        ),
        (
            r#"{devices:2,deviceIds:["001E","00AF"]}"#,
            r#"{devices:2,deviceIds:["[DEVICE_1]","[DEVICE_2]"]}"#,
        ),
        (
            r#"users=3, channelIds=["eng-private"]"#,
            r#"users=3, channelIds=["[CHAT_1]"]"#,
        ),
        (
            r#"commits=3, deviceIds=["Q01E"]"#,
            r#"commits=3, deviceIds=["[DEVICE_1]"]"#,
        ),
        ("users=2, deviceIds=001E", "users=2, deviceIds=[DEVICE_1]"),
        (
            r#"{devices:{count:2,deviceIds:["001E"]}}"#,
            r#"{devices:{count:2,deviceIds:["[DEVICE_1]"]}}"#,
        ),
        (
            r#"users=2&deviceIds=["001E"]"#,
            r#"users=2&deviceIds=["[DEVICE_1]"]"#,
        ),
        ("users=2|deviceIds=001E", "users=2|deviceIds=[DEVICE_1]"),
        (
            r#"users=2,deviceIds => ["001E"]"#,
            r#"users=2,deviceIds => ["[DEVICE_1]"]"#,
        ),
        (
            r#"users=2,deviceIds ["001E"]"#,
            r#"users=2,deviceIds ["[DEVICE_1]"]"#,
        ),
        (
            r#"users=2,hub.deviceIds=["001E"]"#,
            r#"users=2,hub.deviceIds=["[DEVICE_1]"]"#,
        ),
        (
            r#""users" => 2, "deviceIds" => ["001E"]"#,
            r#""users" => 2, "deviceIds" => ["[DEVICE_1]"]"#,
        ),
        (
            r#"userIds=alice,"deviceIds" => ["001E"]"#,
            r#"userIds=[PERSON_1],"deviceIds" => ["[DEVICE_1]"]"#,
        ),
        (
            r#"\"users\":2,\"deviceIds\":[\"001E\"]"#,
            r#"\"users\":2,\"deviceIds\":[\"[DEVICE_1]\"]"#,
        ),
        (
            r#"users=2|deviceIds:["001E"]"#,
            r#"users=2|deviceIds:["[DEVICE_1]"]"#,
        ),
        ("state=5&deviceId=001E", "state=5&deviceId=[DEVICE_1]"),
        ("state=5|deviceId=001E", "state=5|deviceId=[DEVICE_1]"),
        ("deviceId=001E&state=5", "deviceId=[DEVICE_1]&state=5"),
        ("userId=auth0|q7zt", "userId=[PERSON_1]"),
        ("channelIds=Q01E,slack:eng", "channelIds=[CHAT_1],[CHAT_2]"),
        (
            "deviceIds:Q01E,model:iPhone",
            "deviceIds:[DEVICE_1],model:iPhone",
        ),
        ("state:5|deviceId:001E", "state:5|deviceId:[DEVICE_1]"),
        ("users:2|deviceIds:Q01E", "users:2|deviceIds:[DEVICE_1]"),
        (
            r#"userId=q7zt|"deviceId"=001E"#,
            r#"userId=[PERSON_1]|"deviceId"=[DEVICE_1]"#,
        ),
        (
            "deviceId = 001E&state = 5",
            "deviceId = [DEVICE_1]&state = 5",
        ),
        ("userId=auth0|abc:def", "userId=[PERSON_1]"),
        (
            r#"deviceIds:"Q01E",bytes:2"#,
            r#"deviceIds:"[DEVICE_1]",bytes:2"#,
        ),
        (
            r#"userIds:"Q01E", udid:2"#,
            r#"userIds:"[PERSON_1]", udid:[DEVICE_1]"#,
        ),
        ("chats:15234561&state:2", "chats:[CHAT_1]&state:2"),
        // The next field says something else, and stays.
        (
            "devices=2, commit=a483e7129b0c",
            "devices=2, commit=a483e7129b0c",
        ),
        (
            "deviceIds=Q01E, version=1.2.3",
            "deviceIds=[DEVICE_1], version=1.2.3",
        ),
        ("users=3, elapsed_ms=15234", "users=3, elapsed_ms=15234"),
        ("channels=4, bytes=1048576", "channels=4, bytes=1048576"),
        (
            r#"deviceIds="Q01E", model="iPhone""#,
            r#"deviceIds="[DEVICE_1]", model="iPhone""#,
        ),
        (
            r#"deviceIds="Q01E", model="""#,
            r#"deviceIds="[DEVICE_1]", model="""#,
        ),
        (
            "deviceIds=Q01E,model=iPhone",
            "deviceIds=[DEVICE_1],model=iPhone",
        ),
        (
            "deviceIds: Q01E, model: iPhone",
            "deviceIds: [DEVICE_1], model: iPhone",
        ),
        (
            "deviceIds=Q01E, model = iPhone",
            "deviceIds=[DEVICE_1], model = iPhone",
        ),
        (
            "deviceIds=Q01E, [1234567, 5]",
            "deviceIds=[DEVICE_1], [1234567, 5]",
        ),
        ("devices: count=12345", "devices: count=12345"),
        // Signs of a field that belong to the ids.
        (
            "macAddresses=a4:83:e7:12:9b:0c,b4:83:e7:12:9b:0c",
            "macAddresses=[MAC_1],[MAC_2]",
        ),
        (
            "channelIds=slack:eng,slack:ops",
            "channelIds=[CHAT_1],[CHAT_2]",
        ),
        ("userIds=YWxpY2U=,Ym9i=", "userIds=[PERSON_1],[PERSON_2]"),
        (r#"{"userIds":"YWxpY2U="}"#, r#"{"userIds":"[PERSON_1]"}"#),
        (
            r#"device_ids: vec![DeviceId("001E")]"#,
            r#"device_ids: vec![DeviceId("[DEVICE_1]")]"#,
        ),
    ] {
        let once = scrub_fresh(text);
        assert_eq!(once, want, "{text}");
        assert_eq!(scrub_fresh(&once), once, "a second pass changed {text}");
    }
}

#[test]
fn a_second_pass_leaves_the_field_behind_a_marker_alone() {
    for text in [
        "deviceId=ABC123, counts=[123456789, 5]",
        "deviceIds=ABC123, counts=[123456789, 5]",
        "deviceId=ABC123, [123456789, 5]",
        "chat_id=98765, sizes: [1234567]",
        "deviceId=ABC123, elapsed_ms=15234",
    ] {
        let once = scrub_fresh(text);
        assert_eq!(scrub_fresh(&once), once, "{text}");
        let kept = text.split_once(", ").unwrap().1;
        assert!(once.ends_with(kept), "{once}");
    }
}

#[test]
fn an_id_with_a_state_behind_it_is_no_field() {
    for (text, want) in [
        (
            "deviceIds=R5CT10ABCDE [offline]",
            "deviceIds=[DEVICE_1] [offline]",
        ),
        (
            "deviceIds=R5CT10ABCDE -> offline",
            "deviceIds=[DEVICE_1] -> offline",
        ),
        ("userIds=alice => failed", "userIds=[PERSON_1] => failed"),
        (
            "deviceIds=Q01E,Q0AF [usb]",
            "deviceIds=[DEVICE_1],[DEVICE_2] [usb]",
        ),
        (
            "deviceIds=[R5CT10ABCDE -> offline, Q0AF -> online]",
            "deviceIds=[[DEVICE_1] -> offline, [DEVICE_2] -> online]",
        ),
        (
            "deviceIds=Q01E=online,Q0AF=offline",
            "deviceIds=[DEVICE_1]=online,[DEVICE_2]=offline",
        ),
        (
            "userIds=alice=online,bob=offline",
            "userIds=[PERSON_1]=online,[PERSON_2]=offline",
        ),
        // The same without brackets, in quotes and as a map.
        (
            "deviceIds=Q01E -> offline, Q0AF -> online",
            "deviceIds=[DEVICE_1] -> offline, [DEVICE_2] -> online",
        ),
        (
            "userIds=alice [away], bob [here] left",
            "userIds=[PERSON_1] [away], [PERSON_2] [here] left",
        ),
        (
            "userIds: alice: timed out, retry",
            "userIds: [PERSON_1]: timed out, retry",
        ),
        (
            "deviceIds: Q01E: offline, Q0AF: online",
            "deviceIds: [DEVICE_1]: offline, [DEVICE_2]: online",
        ),
        (
            r#"deviceIds=["Q01E" -> "offline", "Q0AF" -> "online"]"#,
            r#"deviceIds=["[DEVICE_1]" -> "offline", "[DEVICE_2]" -> "online"]"#,
        ),
        (
            r#"device_ids: {"Q01E": Online, "Q0AF": Offline}"#,
            r#"device_ids: {"[DEVICE_1]": Online, "[DEVICE_2]": Offline}"#,
        ),
        (
            r#"\"userIds\":{\"alice\":\"away\",\"bob\":3}"#,
            r#"\"userIds\":{\"[PERSON_1]\":\"away\",\"[PERSON_2]\":3}"#,
        ),
        (
            r#"deviceIds=[0 => "qzed", 1 => "Q0AF"]"#,
            r#"deviceIds=[0 => "[DEVICE_1]", 1 => "[DEVICE_2]"]"#,
        ),
        (
            "userIds=[alice [away], bob (here), carol]",
            "userIds=[[PERSON_1] [away], [PERSON_2] (here), [PERSON_3]]",
        ),
        (
            "userIds=[alice (Q0AF7), bob]",
            "userIds=[[PERSON_1] ([PERSON_2]), [PERSON_3]]",
        ),
        // A name that speaks of ids, or that no id of the list can be, still begins a field.
        (
            r#"users=2,deviceIds => ["001E"]"#,
            r#"users=2,deviceIds => ["[DEVICE_1]"]"#,
        ),
        (
            r#"deviceIds=Q01E,channelIds ["eng"]"#,
            r#"deviceIds=[DEVICE_1],channelIds ["[CHAT_1]"]"#,
        ),
        (
            r#"deviceIds: {userIds: ["alice"]}"#,
            r#"deviceIds: {userIds: ["[PERSON_1]"]}"#,
        ),
        (
            "devices: count=12345, state -> ready",
            "devices: count=12345, state -> ready",
        ),
        (
            "deviceIds=Q01E, status => ok",
            "deviceIds=[DEVICE_1], status => ok",
        ),
    ] {
        let once = scrub_fresh(text);
        assert_eq!(once, want, "{text}");
        assert_eq!(scrub_fresh(&once), once, "a second pass changed {text}");
    }
}

#[test]
fn an_id_with_a_line_in_it_stays_whole() {
    for (text, want) in [
        (
            "userId=auth0|q7zt: timed out",
            "userId=[PERSON_1]: timed out",
        ),
        (
            "userId=waad|kQ7xAbC: not found",
            "userId=[PERSON_1]: not found",
        ),
        ("userId=auth0|abc=def", "userId=[PERSON_1]"),
        (
            "userIds=waad|kQ7xAbC: not found",
            "userIds=[PERSON_1]: not found",
        ),
        (
            "userIds=auth0|abc=def,auth0|q7zt",
            "userIds=[PERSON_1],[PERSON_2]",
        ),
        (
            r#"userIds=["auth0|abc=def", "auth0|q7zt"]"#,
            r#"userIds=["[PERSON_1]", "[PERSON_2]"]"#,
        ),
        (
            "userIds=[auth0|abc=def, auth0|q7zt: lost]",
            "userIds=[[PERSON_1], [PERSON_2]: lost]",
        ),
        ("state=5|deviceId=001E", "state=5|deviceId=[DEVICE_1]"),
        (
            "userId=auth0|q7zt|deviceId=001E",
            "userId=[PERSON_1]|deviceId=[DEVICE_1]",
        ),
    ] {
        let once = scrub_fresh(text);
        assert_eq!(once, want, "{text}");
        assert_eq!(scrub_fresh(&once), once, "a second pass changed {text}");
    }
}

#[test]
fn ids_behind_numbers_as_keys_are_replaced() {
    for (text, want) in [
        (
            r#"userIds={0: "alice", 1: "bob"}"#,
            r#"userIds={0: "[PERSON_1]", 1: "[PERSON_2]"}"#,
        ),
        (
            r#"channelIds={0: "ops-hidden", 1: "eng-private"}"#,
            r#"channelIds={0: "[CHAT_1]", 1: "[CHAT_2]"}"#,
        ),
        (
            r#"deviceIds=[0: "qzed", 1: "abcd"]"#,
            r#"deviceIds=[0: "[DEVICE_1]", 1: "[DEVICE_2]"]"#,
        ),
        (
            "userIds={123456789: 'alice'}",
            "userIds={[PERSON_1]: '[PERSON_2]'}",
        ),
        (
            r#"userIds=[1001 = "alice"]"#,
            r#"userIds=[[PERSON_1] = "[PERSON_2]"]"#,
        ),
        (
            r#"userIds={"0": "alice", "1": "bob"}"#,
            r#"userIds={"0": "[PERSON_1]", "1": "[PERSON_2]"}"#,
        ),
    ] {
        let once = scrub_fresh(text);
        assert_eq!(once, want, "{text}");
        assert_eq!(scrub_fresh(&once), once, "a second pass changed {text}");
    }
}

#[test]
fn an_ordinary_field_beside_ids_stays_and_does_not_spread() {
    let prose = "the type, name, version, status, retry and reason of alice";
    for (text, want) in [
        (
            r#"{"channelId":{"type":"slack","name":"x"}}"#,
            r#"{"channelId":{"type":"slack","name":"x"}}"#,
        ),
        (
            "userIds=alice [away], version: 1.2.3",
            "userIds=[PERSON_1] [away], version: 1.2.3",
        ),
        (
            "userIds: alice: timed out, retry: 3",
            "userIds: [PERSON_1]: timed out, retry: 3",
        ),
        (
            "userIds=alice,status -> ok",
            "userIds=[PERSON_1],status -> ok",
        ),
        (
            "userIds: alice: timed out, reason: network",
            "userIds: [PERSON_1]: timed out, reason: network",
        ),
        (
            "userIds: alice: timed out, attempts: 3",
            "userIds: [PERSON_1]: timed out, attempts: 3",
        ),
        (
            "userIds=alice => failed,sizes => 2",
            "userIds=[PERSON_1] => failed,sizes => 2",
        ),
        (
            "deviceIds => Q01E,sizes => 2",
            "deviceIds => [DEVICE_1],sizes => 2",
        ),
        (
            "deviceIds=Q01E, sha256: a, retry_count: 4",
            "deviceIds=[DEVICE_1], sha256: a, retry_count: 4",
        ),
        (
            r#"userIds={"type":"slack","name":"x"}"#,
            r#"userIds={"type":"slack","name":"x"}"#,
        ),
        (
            r#"{"userId":{"kind":"bot","label":"y"}}"#,
            r#"{"userId":{"kind":"bot","label":"y"}}"#,
        ),
    ] {
        let text = format!("{text}\n{prose}");
        let mut names = Pseudonyms::new();
        names.learn(&text);
        let once = names.scrub(&text);
        let (line, rest) = once.split_once('\n').unwrap();
        assert_eq!(line, want);
        let rest = rest.replace("[PERSON_1]", "alice");
        assert_eq!(rest, prose, "{text}");
        assert_eq!(names.scrub(&once), once, "a second pass changed {text}");
    }
}

#[test]
fn a_guess_is_hidden_where_it_stands_only() {
    for (text, want) in [
        (
            "userIds: alice: away, bob: here\nbob and alice",
            "userIds: [PERSON_1]: away, [PERSON_2]: here\nbob and [PERSON_1]",
        ),
        (
            "userIds=alice=2,bob=3\nbob",
            "userIds=[PERSON_1]=2,[PERSON_2]=3\nbob",
        ),
        (
            "userIds: alice: away, bobby: blue\nbobby",
            "userIds: [PERSON_1]: away, [PERSON_2]: blue\nbobby",
        ),
        // Nothing makes these a guess.
        (
            "userIds=alice,bob\nbob",
            "userIds=[PERSON_1],[PERSON_2]\n[PERSON_2]",
        ),
        (
            "deviceIds: Q01E7: away, Q0AF7: here\nQ0AF7",
            "deviceIds: [DEVICE_1]: away, [DEVICE_2]: here\n[DEVICE_2]",
        ),
    ] {
        let mut names = Pseudonyms::new();
        names.learn(text);
        assert_eq!(names.scrub(text), want);
    }
}

#[test]
fn an_id_with_a_note_or_state_is_replaced_everywhere() {
    for (text, want) in [
        (
            "users not found for userIds=alice,bobby (2 missing)\nretrying bobby in 5s",
            "users not found for userIds=[PERSON_1],[PERSON_2] (2 missing)\nretrying [PERSON_2] in 5s",
        ),
        (
            "channelIds={\"ops-hidden\": 3, \"eng-private\": 1}\nposted to ops-hidden",
            "channelIds={\"[CHAT_1]\": 3, \"[CHAT_2]\": 1}\nposted to [CHAT_1]",
        ),
        (
            "userIds=alice,bobby => failed\nbobby",
            "userIds=[PERSON_1],[PERSON_2] => failed\n[PERSON_2]",
        ),
        (
            "userIds: alice: timed out, bobby: error 500\nbobby",
            "userIds: [PERSON_1]: timed out, [PERSON_2]: error 500\n[PERSON_2]",
        ),
        (
            "userIds=alice -> ok, bobby -> 404\nbobby",
            "userIds=[PERSON_1] -> ok, [PERSON_2] -> 404\n[PERSON_2]",
        ),
        (
            "userIds=auth0|qx7=online,bobby=away\nbobby",
            "userIds=[PERSON_1]=online,[PERSON_2]=away\n[PERSON_2]",
        ),
        (
            "userIds=alice=online,bobby=offline\nbobby",
            "userIds=[PERSON_1]=online,[PERSON_2]=offline\n[PERSON_2]",
        ),
    ] {
        let mut names = Pseudonyms::new();
        names.learn(text);
        assert_eq!(names.scrub(text), want);
    }
}

#[test]
fn a_state_with_or_without_a_number_makes_no_difference() {
    for (text, want) in [
        (
            "userIds: alice: timed out, bobby: error 500",
            "userIds: [PERSON_1]: timed out, [PERSON_2]: error 500",
        ),
        (
            "userIds=alice -> ok, bob -> 404",
            "userIds=[PERSON_1] -> ok, [PERSON_2] -> 404",
        ),
        (
            "userIds=alice,bob -> 404",
            "userIds=[PERSON_1],[PERSON_2] -> 404",
        ),
        (
            "userIds=alice=3,bob=ok",
            "userIds=[PERSON_1]=3,[PERSON_2]=ok",
        ),
        // The second pass has to see the state of the first one too.
        ("userIds=alice=3, bob", "userIds=[PERSON_1]=3, [PERSON_2]"),
        (
            "userIds: 1001=alice, bob",
            "userIds: [PERSON_1]=[PERSON_2], [PERSON_3]",
        ),
        (
            "userIds=alice=ok [usb], bob",
            "userIds=[PERSON_1]=ok [usb], [PERSON_2]",
        ),
        (
            "userIds=alice=ok,bob [usb]",
            "userIds=[PERSON_1]=ok,[PERSON_2] [usb]",
        ),
        (
            "deviceIds=[Q01E=R5CT10Q]",
            "deviceIds=[[DEVICE_1]=[DEVICE_2]]",
        ),
        ("deviceIds=Q01E=R5CT10Q", "deviceIds=[DEVICE_1]=[DEVICE_2]"),
    ] {
        let once = scrub_fresh(text);
        assert_eq!(once, want, "{text}");
        assert_eq!(scrub_fresh(&once), once, "a second pass changed {text}");
    }
}

#[test]
fn an_id_that_ends_like_a_field_is_an_id() {
    for (text, want) in [
        (
            r#"deviceIds={"Q01E-host": 3, "Q0AF-host": 4}"#,
            r#"deviceIds={"[DEVICE_1]": 3, "[DEVICE_2]": 4}"#,
        ),
        (
            "channelIds={build-status: sent, eng-private: failed}",
            "channelIds={[CHAT_1]: sent, [CHAT_2]: failed}",
        ),
        (
            r#"userIds={"alice.code": 1, "bob@corp.host": 2}"#,
            r#"userIds={"[PERSON_1]": 1, "[PERSON_2]": 2}"#,
        ),
        (
            "channelIds: eng: ok, build-status: sent",
            "channelIds: [CHAT_1]: ok, [CHAT_2]: sent",
        ),
        // A field between ids does not hide the ids behind it.
        (
            "userIds={total: 2, alice: online}",
            "userIds={total: 2, [PERSON_1]: online}",
        ),
        (
            "userIds={version: 1.2.3, retry_count: 40000, alice: online}",
            "userIds={version: 1.2.3, retry_count: 40000, [PERSON_1]: online}",
        ),
        (
            r#"userIds={"version":"1.2.3","alice":"online"}"#,
            r#"userIds={"version":"1.2.3","[PERSON_1]":"online"}"#,
        ),
        (
            "userIds=[count=3, alice=2]",
            "userIds=[count=3, [PERSON_1]=2]",
        ),
        (
            "userIds=[status -> ok, alice -> ok]",
            "userIds=[status -> ok, [PERSON_1] -> ok]",
        ),
        // Keys under the name of one id.
        (
            r#"{"deviceId":{"R5CT10Q":"online"}}"#,
            r#"{"deviceId":{"[DEVICE_1]":"online"}}"#,
        ),
        (r#"deviceId=["Q01E7": 3]"#, r#"deviceId=["[DEVICE_1]": 3]"#),
        // Numbers as keys, and what stands behind them.
        (
            "userIds={0: alice, 1: bob}",
            "userIds={0: [PERSON_1], 1: [PERSON_2]}",
        ),
        (
            r#"chatIds={123456789: "active"}"#,
            r#"chatIds={[CHAT_1]: "active"}"#,
        ),
        ("chatIds={123456789: 3}", "chatIds={[CHAT_1]: 3}"),
        // Fields that no id is named like.
        (
            "userIds: alice: timed out, region: eu, elapsedMs: 12",
            "userIds: [PERSON_1]: timed out, region: eu, elapsedMs: 12",
        ),
    ] {
        let once = scrub_fresh(text);
        assert_eq!(once, want, "{text}");
        assert_eq!(scrub_fresh(&once), once, "a second pass changed {text}");
    }
}

#[test]
fn an_id_behind_an_equals_sign_is_no_state() {
    for (text, want) in [
        (
            "userIds=[0=alice, 1=bobby]",
            "userIds=[[PERSON_1]=[PERSON_2], [PERSON_3]=[PERSON_4]]",
        ),
        (
            "userIds=0=alice,1=bobby",
            "userIds=[PERSON_1]=[PERSON_2],[PERSON_3]=[PERSON_4]",
        ),
        (
            "channelIds=[slack=eng-private, discord=ops-hidden]",
            "channelIds=[[CHAT_1]=[CHAT_2], [CHAT_3]=[CHAT_4]]",
        ),
        (
            "userIds=[name=alice, name=bobby]",
            "userIds=[name=[PERSON_1], name=[PERSON_2]]",
        ),
        ("deviceIds=[name=98765432]", "deviceIds=[name=[DEVICE_1]]"),
        ("deviceId=[usb=R5CT10Q]", "deviceId=[usb=[DEVICE_1]]"),
        ("chatId=[Q01E7=3]", "chatId=[[CHAT_1]=3]"),
        ("userId=(1001=alice)", "userId=([PERSON_1]=[PERSON_2])"),
        ("chatIds=[total=98765432]", "chatIds=[total=[CHAT_1]]"),
        ("userId=[alice=3]", "userId=[[PERSON_1]]"),
        ("deviceId=(name=R5CT10Q)", "deviceId=(name=[DEVICE_1])"),
        (
            "deviceIds=[Pixel 9 serial=R5CT10Q]",
            "deviceIds=[Pixel 9 [DEVICE_1]=[DEVICE_2]]",
        ),
        // A state, a count and what a field of numbers holds stay.
        (
            "userIds=[alice=timed out, bobby=3, count=40000, version=1.2.3, status=ok]",
            "userIds=[[PERSON_1]=timed out, [PERSON_2]=3, count=40000, version=1.2.3, status=ok]",
        ),
    ] {
        let once = scrub_fresh(text);
        assert_eq!(once, want, "{text}");
        assert_eq!(scrub_fresh(&once), once, "a second pass changed {text}");
    }
}

#[test]
fn a_number_behind_a_field_stays_only_if_the_field_holds_numbers() {
    for (text, want) in [
        (
            r#"{"userIds":{"error":[987654321,987654322],"ok":[123456789]}}"#,
            r#"{"userIds":{"error":[[PERSON_1],[PERSON_2]],"[PERSON_3]":[[PERSON_4]]}}"#,
        ),
        (
            r#"{"deviceIds":{"name":"98765432"}}"#,
            r#"{"deviceIds":{"name":"[DEVICE_1]"}}"#,
        ),
        (
            r#"{"chatIds":{"status":"ok","source":987654321}}"#,
            r#"{"chatIds":{"status":"ok","source":[CHAT_1]}}"#,
        ),
        (
            r#"{"chatIds":{"total":[987654321]}}"#,
            r#"{"chatIds":{"total":[[CHAT_1]]}}"#,
        ),
        (
            "userIds={total: 40000, version: 1.2.3, name: 98765432}",
            "userIds={total: 40000, version: 1.2.3, name: [PERSON_1]}",
        ),
    ] {
        let once = scrub_fresh(text);
        assert_eq!(once, want, "{text}");
        assert_eq!(scrub_fresh(&once), once, "a second pass changed {text}");
    }
}

#[test]
fn an_id_behind_a_field_or_an_index_is_replaced_in_later_lines() {
    for (text, want) in [
        ("chatId=[Q01E7=3]", "Q01E7 is gone"),
        (
            "deviceId=(name=R5CT10Q)
R5CT10Q is gone",
            "R5CT10Q is gone",
        ),
        (
            "userIds=[0=alice, 1=bobby]
bobby",
            "bobby",
        ),
        (
            r#"{"userIds":{"error":[987654321,987654322]}}"#,
            "retry 987654321",
        ),
    ] {
        let text = format!(
            "{text}
{want}"
        );
        let mut names = Pseudonyms::new();
        names.learn(&text);
        let clean = names.scrub(&text);
        for id in ["R5CT10Q", "Q01E7", "alice", "bobby", "987654321"] {
            assert!(!clean.contains(id), "{clean}");
        }
    }
}
