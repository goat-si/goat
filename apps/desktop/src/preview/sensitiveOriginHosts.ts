// Observation, screenshots and hibernation posters must agree on which frames are sensitive.
export const SENSITIVE_ORIGIN_HOST_SUFFIXES: ReadonlyArray<string> = [
  "accounts.google.com", "login.microsoftonline.com", "login.live.com", "appleid.apple.com", "idmsa.apple.com",
  "auth0.com", "okta.com", "oktapreview.com", "onelogin.com", "duo.com", "duosecurity.com",
  "nid.naver.com", "accounts.kakao.com", "kauth.kakao.com",
  "stripe.com", "stripe.network", "paypal.com", "braintreegateway.com", "adyen.com", "checkout.com", "square.com",
  "squareup.com", "cardinalcommerce.com", "pay.google.com",
  "tosspayments.com", "inicis.com", "kginicis.com", "nicepay.co.kr", "kcp.co.kr", "danal.co.kr", "kakaopay.com",
  "pay.kakao.com", "pay.naver.com", "payco.com", "iamport.kr", "portone.io",
  "1password.com", "bitwarden.com", "lastpass.com", "dashlane.com", "keepersecurity.com", "nordpass.com",
  "roboform.com", "enpass.io",
  "recaptcha.net", "hcaptcha.com", "challenges.cloudflare.com", "arkoselabs.com", "funcaptcha.com",
  "niceid.co.kr", "kmcert.com", "sci.co.kr", "passauth.co.kr",
];

/** host: a lower-case hostname. True for a listed host and every subdomain of one. */
export const isSensitiveOriginHost = (host: string): boolean =>
  SENSITIVE_ORIGIN_HOST_SUFFIXES.some((suffix) => host === suffix || host.endsWith(`.${suffix}`));
