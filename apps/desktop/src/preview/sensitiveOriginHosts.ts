// Hosts whose frames are fenced everywhere: observation never reads them (automation/Observation.ts isSensitiveOopifOrigin)
// and a page that shows one counts as sensitive for screenshots and hibernation posters (CaptureRedaction.ts
// isSensitiveSubframeUrl). One list, so a host added for one path is never missing from the other.
export const SENSITIVE_ORIGIN_HOST_SUFFIXES: ReadonlyArray<string> = [
  // Sign-in and identity providers
  "accounts.google.com", "login.microsoftonline.com", "login.live.com", "appleid.apple.com", "idmsa.apple.com",
  "auth0.com", "okta.com", "oktapreview.com", "onelogin.com", "duo.com", "duosecurity.com",
  "nid.naver.com", "accounts.kakao.com", "kauth.kakao.com",
  // Payments
  "stripe.com", "stripe.network", "paypal.com", "braintreegateway.com", "adyen.com", "checkout.com", "square.com",
  "squareup.com", "cardinalcommerce.com", "pay.google.com",
  // Korean payment gateways
  "tosspayments.com", "inicis.com", "kginicis.com", "nicepay.co.kr", "kcp.co.kr", "danal.co.kr", "kakaopay.com",
  "pay.kakao.com", "pay.naver.com", "payco.com", "iamport.kr", "portone.io",
  // Password managers
  "1password.com", "bitwarden.com", "lastpass.com", "dashlane.com", "keepersecurity.com", "nordpass.com",
  "roboform.com", "enpass.io",
  // CAPTCHA
  "recaptcha.net", "hcaptcha.com", "challenges.cloudflare.com", "arkoselabs.com", "funcaptcha.com",
  // Korean identity verification
  "niceid.co.kr", "kmcert.com", "sci.co.kr", "passauth.co.kr",
];

/** host: a lower-case hostname. True for a listed host and every subdomain of one. */
export const isSensitiveOriginHost = (host: string): boolean =>
  SENSITIVE_ORIGIN_HOST_SUFFIXES.some((suffix) => host === suffix || host.endsWith(`.${suffix}`));
