import networkRanges from "../network-ranges.json" with { type: "json" };
import surfaces from "../sensitive-surfaces.json" with { type: "json" };

const exactHosts: ReadonlySet<string> = new Set(surfaces.credentialOnlyHosts);

/** The lists of sensitive-surfaces.json. blockedHosts are the payment and identity hosts closed to every agent action. */
export const sensitiveSurfaces = {
  ...surfaces,
  blockedHosts: [...surfaces.paymentHosts, ...surfaces.identityHosts.filter((host) => !exactHosts.has(host))],
};

export { networkRanges };
