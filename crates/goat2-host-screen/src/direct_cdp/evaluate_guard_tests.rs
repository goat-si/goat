use super::check_blocked_evaluate_expression;
#[test]
fn typescript_cases() {
    let cases = [
        "document.cookie",
        "window.document.cookie",
        "globalThis.document?.cookie",
        "document?.cookie",
        "document/*split*/.cookie",
        "document.//split\ncookie",
        "document.\\u{0063}ookie",
        "document.\\u{63}ookie",
        "document['cookie']",
        "document[\"\\x63ookie\"]",
        "document['coo' + 'kie']",
        "document['c' + /* mid */ 'oo' + \"kie\"]",
        "document[`coo` + 'kie']",
        "Document.prototype.cookie",
        "HTMLDocument.prototype['cookie']",
        "Object.getOwnPropertyDescriptor(Document.prototype, 'cookie').get.call(document)",
        "Object.getOwnPropertyDescriptor(HTMLDocument.prototype, 'coo' + 'kie')",
        "Reflect.get(document, 'cookie')",
        "Reflect.get(document, 'coo' + 'kie')",
        "Reflect.set(document, 'cookie', 'x=1')",
        "Reflect.getOwnPropertyDescriptor(Document.prototype, 'cookie')",
        "document.__lookupGetter__('cookie').call(document)",
        "document.__lookupSetter__('cookie')",
        "const { cookie } = document; cookie",
        "window['document']['cookie']",
        "cookieStore.getAll()",
        "window.cookieStore.get('session')",
        "globalThis['cookie' + 'Store'].getAll()",
        "`${Object.getOwnPropertyDescriptor(Object.getPrototypeOf(document), 'cookie').get.call(document)}`",
        "Object.getOwnPropertyDescriptor(Object.getPrototypeOf(document), 'cookie').get.call(document)",
        "Reflect.get(Object.getPrototypeOf(document), 'cookie')",
        "Reflect.get(Reflect.getPrototypeOf(document), 'coo' + 'kie')",
        "Object.getOwnPropertyDescriptors(Object.getPrototypeOf(document))",
        "Object.getPrototypeOf(document).cookie",
        "Reflect.getPrototypeOf(document)['cookie']",
        "const { ['cookie']: c } = document; c",
        "const { ['coo' + 'kie']: c } = window.document; c",
        "const { 'cookie': c } = document; c",
        "const { ['cookie']: c } = Object.getPrototypeOf(document); c",
        "Object['getPrototypeOf'](document).cookie",
        "`prefix ${document.cookie} suffix`",
        "`outer ${`inner ${document['cookie']}`}`",
    ];
    for expr in cases {
        let v = check_blocked_evaluate_expression(expr);
        assert!(v.blocked, "{expr}");
        assert!(v.reason.is_some());
    }
    let cases = [
        "document.title",
        "document.querySelector('.cookie-banner')",
        "document.querySelector('[data-cookie=\"accept\"]')?.click()",
        "JSON.stringify({ cookieBanner: true })",
        "const cookieBanner = document.getElementById('cookie-consent'); Boolean(cookieBanner)",
        "(() => { const url = 'https://example.com/cookies'; return url; })()",
        "document.querySelectorAll('a[href*=\"//example.com/cookie\"]').length",
        "`Title: ${document.title}`",
        "`${Object.getOwnPropertyDescriptor(window, 'innerWidth')?.value}`",
        "Reflect.get({ cookieBanner: true }, 'cookieBanner')",
        "const { title } = document; title",
    ];
    for expr in cases {
        let v = check_blocked_evaluate_expression(expr);
        assert!(!v.blocked, "{expr}");
        assert!(v.reason.is_none());
    }
}
