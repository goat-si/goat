import surfaces from "@goat2/secret-redaction/sensitive-surfaces.json" with { type: "json" };

/** Sign-in providers and payment pages, where no saved secret is suggested. */
export const PROTECTED_HOSTS: ReadonlyArray<string> = [...surfaces.identityHosts, ...surfaces.paymentHosts];
