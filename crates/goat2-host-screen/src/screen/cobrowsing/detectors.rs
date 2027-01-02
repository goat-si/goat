//! Sign-in/2FA field detection, checkout/payment/order-review page exclusion, and input
//! classification helpers for turn-less co-browsing.

use goat2_contracts::{
    LiveViewInputEvent, LiveViewKeyAction, LiveViewMouseAction, LiveViewMouseButton,
};
use serde_json::Value;

use super::HumanInputEvent;

/// Modifier-only key names that must never take or extend co-browsing control.
const MODIFIER_KEYS: &[&str] = &[
    "shift",
    "shiftleft",
    "shiftright",
    "control",
    "controlleft",
    "controlright",
    "ctrl",
    "alt",
    "altleft",
    "altright",
    "altgraph",
    "meta",
    "metaleft",
    "metaright",
    "os",
    "super",
    "hyper",
    "capslock",
    "numlock",
    "scrolllock",
    "fn",
    "fnlock",
];

/// Returns `true` when `key` is a standalone modifier or lock key.
/// Space (`" "`) is a printable character and MUST NOT be treated as a modifier.
pub fn is_modifier_only_key(key: &str) -> bool {
    if key.is_empty() {
        return true;
    }
    if key.chars().all(char::is_whitespace) {
        return false;
    }
    let trimmed = key.trim();
    MODIFIER_KEYS
        .iter()
        .any(|m| trimmed.eq_ignore_ascii_case(m))
}

/// Returns `true` when a key chord is a clipboard copy shortcut (`Ctrl+C` or `Cmd+C`, without
/// `Alt` or `Shift`). Modifier bitmask: `Alt=1, Ctrl=2, Meta=4, Shift=8`.
pub fn is_copy_shortcut(key: &str, modifiers: u8) -> bool {
    let primary = modifiers & 0b0111;
    let shift = (modifiers & 0b1000) != 0;
    !shift && (primary == 2 || primary == 4) && key.eq_ignore_ascii_case("c")
}

/// Classifies a wire [LiveViewInputEvent] into a turn-less co-browsing [HumanInputEvent].
///
/// Mouse hover (`Move` with `buttons == 0`), `Probe`, bare modifier keys, and `Key::Up` never
/// take or extend control.
pub fn classify_live_view_input(event: &LiveViewInputEvent) -> HumanInputEvent {
    match event {
        LiveViewInputEvent::Mouse {
            action: LiveViewMouseAction::Move,
            buttons,
            ..
        } => {
            if *buttons == 0 {
                HumanInputEvent::Hover
            } else {
                HumanInputEvent::PointerMove { buttons: *buttons }
            }
        }
        LiveViewInputEvent::Mouse {
            action: LiveViewMouseAction::Down,
            button,
            buttons,
            ..
        } => {
            let effective_buttons = if *buttons != 0 {
                *buttons
            } else if *button != LiveViewMouseButton::None {
                1
            } else {
                0
            };
            HumanInputEvent::PointerDown {
                buttons: effective_buttons,
            }
        }
        LiveViewInputEvent::Mouse {
            action: LiveViewMouseAction::Up,
            buttons,
            ..
        } => HumanInputEvent::PointerUp { buttons: *buttons },
        LiveViewInputEvent::Wheel { .. } => HumanInputEvent::Wheel,
        LiveViewInputEvent::Key {
            action: LiveViewKeyAction::Up,
            ..
        }
        | LiveViewInputEvent::Probe { .. } => HumanInputEvent::Hover,
        LiveViewInputEvent::Key {
            action: LiveViewKeyAction::Down,
            key,
            modifiers,
            ..
        } => {
            if is_modifier_only_key(key) {
                HumanInputEvent::ModifierKeyDown
            } else if is_copy_shortcut(key, *modifiers) {
                HumanInputEvent::Copy
            } else {
                HumanInputEvent::KeyDown {
                    key: key.clone(),
                    modifiers: *modifiers,
                }
            }
        }
        LiveViewInputEvent::Text { .. } => HumanInputEvent::TextOrComposition,
        LiveViewInputEvent::History { .. } | LiveViewInputEvent::Reload { .. } => {
            HumanInputEvent::Navigation
        }
    }
}

/// Multi-word English and localized (KO/JA/ZH) verification-code / OTP / 2FA input markers.
const SIGNIN_OTP_SUBSTRINGS: &[&str] = &[
    "one-time-code",
    "one-time code",
    "one time code",
    "current-password",
    "new-password",
    "verification code",
    "verification-code",
    "verification_code",
    "verify code",
    "security code",
    "confirmation code",
    "passcode",
    "auth code",
    "login code",
    "sign-in code",
    "signin code",
    "sms code",
    "email code",
    "two-factor",
    "two factor",
    "authenticator",
    "6-digit",
    "6 digit",
    "pin code",
    "password",
    // Korean
    "인증번호",
    "인증 번호",
    "인증코드",
    "인증 코드",
    "보안코드",
    "보안 코드",
    "확인코드",
    "확인 코드",
    "일회용",
    "2단계",
    "간편비밀번호",
    "비밀번호",
    "패스워드",
    // Japanese
    "認証コード",
    "確認コード",
    "セキュリティコード",
    "ワンタイム",
    "パスコード",
    "二段階",
    "2段階",
    "パスワード",
    "暗証番号",
    // Chinese (Simplified & Traditional)
    "验证码",
    "驗證碼",
    "安全码",
    "安全碼",
    "动态码",
    "動態碼",
    "一次性",
    "校验码",
    "校驗碼",
    "双重验证",
    "雙重驗證",
    "两步验证",
    "兩步驗證",
    "动态口令",
    "動態口令",
    "密码",
    "密碼",
];

/// Short ASCII tokens matched on alphanumeric token boundaries (so `"photo"` never matches `"otp"`).
const SIGNIN_OTP_TOKENS: &[&str] = &["otp", "totp", "2fa", "mfa", "pin", "mfacode", "otpcode"];

fn contains_ascii_token(haystack_lower: &str, token: &str) -> bool {
    haystack_lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| part == token)
}

fn matches_signin_or_otp_label(raw: &str) -> bool {
    if raw.trim().is_empty() {
        return false;
    }
    let lower = raw.to_ascii_lowercase();
    if SIGNIN_OTP_SUBSTRINGS.iter().any(|pat| lower.contains(pat)) {
        return true;
    }
    SIGNIN_OTP_TOKENS
        .iter()
        .any(|tok| contains_ascii_token(&lower, tok))
}

fn element_attr<'a>(el: &'a Value, key: &str) -> Option<&'a str> {
    el.get(key)
        .and_then(Value::as_str)
        .or_else(|| {
            el.pointer(&format!("/attributes/{key}"))
                .and_then(Value::as_str)
        })
        .or_else(|| el.pointer(&format!("/field/{key}")).and_then(Value::as_str))
}

fn is_hidden_element(el: &Value) -> bool {
    if el.get("hidden") == Some(&Value::Bool(true))
        || el.get("visible") == Some(&Value::Bool(false))
        || element_attr(el, "type").is_some_and(|t| t.eq_ignore_ascii_case("hidden"))
    {
        return true;
    }
    if let Some(states) = el.get("states").and_then(Value::as_array)
        && states.iter().any(|s| {
            s.as_str()
                .is_some_and(|st| st.eq_ignore_ascii_case("hidden"))
        })
    {
        return true;
    }
    false
}

fn is_editable_input_element(el: &Value) -> bool {
    let tag = el
        .get("tag")
        .or_else(|| el.get("tagName"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let role = el.get("role").and_then(Value::as_str).unwrap_or("");
    let input_type = element_attr(el, "type")
        .or_else(|| element_attr(el, "inputType"))
        .unwrap_or("");
    if matches!(
        input_type.to_ascii_lowercase().as_str(),
        "button" | "submit" | "reset" | "checkbox" | "radio" | "file" | "image" | "color" | "range"
    ) {
        return false;
    }
    tag.eq_ignore_ascii_case("input")
        || matches!(
            role.to_ascii_lowercase().as_str(),
            "textbox" | "spinbutton" | "searchbox" | "combobox" | "input"
        )
        || el.get("field").is_some_and(Value::is_object)
}

/// Returns `true` when `page` still shows a visible password, `autocomplete*=one-time-code`, or
/// localized EN/KO/JA/ZH verification-code / 2FA input.
pub fn has_signin_or_otp_fields(page: &Value) -> bool {
    let lists = [
        page.get("elements").and_then(Value::as_array),
        page.get("inputs").and_then(Value::as_array),
    ];
    for el in lists.into_iter().flatten().flatten() {
        if is_hidden_element(el) {
            continue;
        }
        let field_kind = el
            .pointer("/field/kind")
            .and_then(Value::as_str)
            .unwrap_or("");
        let input_type = element_attr(el, "type")
            .or_else(|| element_attr(el, "inputType"))
            .unwrap_or("");
        if field_kind.eq_ignore_ascii_case("password")
            || input_type.eq_ignore_ascii_case("password")
        {
            return true;
        }
        if let Some(ac) = element_attr(el, "autocomplete") {
            let ac_lower = ac.to_ascii_lowercase();
            if ac_lower.contains("one-time-code")
                || ac_lower.contains("current-password")
                || ac_lower.contains("new-password")
            {
                return true;
            }
        }
        if !is_editable_input_element(el) {
            continue;
        }
        for key in [
            "name",
            "label",
            "placeholder",
            "ariaLabel",
            "aria-label",
            "id",
            "inputName",
            "title",
            "description",
            "text",
        ] {
            if element_attr(el, key).is_some_and(matches_signin_or_otp_label) {
                return true;
            }
        }
    }
    false
}

const CHECKOUT_URL_PATTERNS: &[&str] = &[
    "/checkout",
    "/check-out",
    "/payment",
    "/payments",
    "/pay/",
    "/pay?",
    "/billing",
    "/order-review",
    "/order_review",
    "/review-order",
    "/order/review",
    "/order/confirm",
    "/confirm-order",
    "/place-order",
    "/purchase",
    "/express-checkout",
    "/buy-now",
    "checkout=",
    "step=payment",
    "step=review",
    "결제",
    "주문확인",
    "お支払い",
    "注文確認",
    "结账",
    "支付",
    "订单确认",
];

const CHECKOUT_TEXT_SIGNALS: &[&str] = &[
    "checkout",
    "check out",
    "order review",
    "review your order",
    "review order",
    "order summary",
    "place order",
    "place your order",
    "complete purchase",
    "complete order",
    "confirm and pay",
    "confirm payment",
    "pay now",
    "submit order",
    "payment method",
    "payment details",
    "billing address",
    "credit card",
    "card number",
    "card security code",
    "expiration date",
    // Korean
    "결제하기",
    "주문 확인",
    "주문/결제",
    "주문 완료",
    "주문 확정",
    "카드 번호",
    "카드번호",
    "결제 수단",
    // Japanese
    "お支払い",
    "注文確認",
    "ご注文内容の確認",
    "注文を確定",
    "今すぐ支払う",
    "購入を確定",
    "購入手続き",
    "カード番号",
    // Chinese
    "结账",
    "結帳",
    "确认订单",
    "確認訂單",
    "提交订单",
    "提交訂單",
    "确认支付",
    "確認支付",
    "立即支付",
    "去结算",
    "去結算",
    "收银台",
    "收銀台",
    "银行卡号",
    "信用卡",
];

const PAYMENT_AUTOCOMPLETE_TOKENS: &[&str] = &[
    "cc-number",
    "cc-csc",
    "cc-exp",
    "cc-exp-month",
    "cc-exp-year",
    "cc-name",
    "transaction-amount",
    "transaction-currency",
];

fn url_is_checkout_or_payment(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    if crate::screen::tabs::is_payment_page_url(trimmed) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Ok(parsed) = url::Url::parse(trimmed) {
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        if host.starts_with("checkout.")
            || host.starts_with("pay.")
            || host.starts_with("billing.")
            || host.contains(".checkout.")
            || host.contains(".payments.")
        {
            return true;
        }
        let path_and_query = match parsed.query() {
            Some(q) => format!(
                "{}?{}",
                parsed.path().to_ascii_lowercase(),
                q.to_ascii_lowercase()
            ),
            None => parsed.path().to_ascii_lowercase(),
        };
        if path_and_query == "/pay"
            || CHECKOUT_URL_PATTERNS
                .iter()
                .any(|pat| path_and_query.contains(pat))
        {
            return true;
        }
    }
    CHECKOUT_URL_PATTERNS.iter().any(|pat| lower.contains(pat))
}

fn has_pay_amount_phrase(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if &bytes[i..i + 3] == b"pay" {
            let before_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            let after_start = i + 3;
            if before_ok && bytes[after_start].is_ascii_whitespace() {
                let rest = lower[after_start..].trim_start();
                if let Some(first) = rest.chars().next()
                    && (matches!(first, '$' | '€' | '£' | '¥' | '₩' | '₹')
                        || first.is_ascii_digit()
                        || rest.starts_with("usd")
                        || rest.starts_with("eur")
                        || rest.starts_with("gbp")
                        || rest.starts_with("krw")
                        || rest.starts_with("jpy")
                        || rest.starts_with("cny")
                        || rest.starts_with("cad")
                        || rest.starts_with("aud"))
                {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

fn text_indicates_checkout_or_payment(raw: &str) -> bool {
    if raw.trim().is_empty() {
        return false;
    }
    let lower = raw.to_ascii_lowercase();
    if CHECKOUT_TEXT_SIGNALS.iter().any(|sig| lower.contains(sig)) {
        return true;
    }
    contains_ascii_token(&lower, "cvv")
        || contains_ascii_token(&lower, "cvc")
        || contains_ascii_token(&lower, "payment")
        || contains_ascii_token(&lower, "payments")
        || contains_ascii_token(&lower, "billing")
        || has_pay_amount_phrase(&lower)
}

/// Fail-closed check: returns `true` if `url` or `page` indicates a checkout, payment, or
/// order-review page where auto-return is strictly prohibited.
pub fn is_checkout_or_payment_page(url: Option<&str>, page: &Value) -> bool {
    if url.is_some_and(url_is_checkout_or_payment) {
        return true;
    }
    if page
        .get("url")
        .and_then(Value::as_str)
        .is_some_and(url_is_checkout_or_payment)
    {
        return true;
    }
    if page
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(text_indicates_checkout_or_payment)
    {
        return true;
    }
    let lists = [
        page.get("elements").and_then(Value::as_array),
        page.get("inputs").and_then(Value::as_array),
    ];
    for el in lists.into_iter().flatten().flatten() {
        if is_hidden_element(el) {
            continue;
        }
        if el
            .pointer("/field/kind")
            .and_then(Value::as_str)
            .is_some_and(|k| k.eq_ignore_ascii_case("card"))
        {
            return true;
        }
        if let Some(ac) = element_attr(el, "autocomplete") {
            let ac_lower = ac.to_ascii_lowercase();
            if PAYMENT_AUTOCOMPLETE_TOKENS
                .iter()
                .any(|tok| ac_lower.contains(tok))
            {
                return true;
            }
        }
        for key in [
            "name",
            "label",
            "placeholder",
            "ariaLabel",
            "aria-label",
            "text",
            "title",
        ] {
            if element_attr(el, key).is_some_and(text_indicates_checkout_or_payment) {
                return true;
            }
        }
    }
    false
}
