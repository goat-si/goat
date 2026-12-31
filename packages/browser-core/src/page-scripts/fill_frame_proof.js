(function (args) {
  // Runs in the same call as fill_fields.js, right before it types. The browser itself lists the origins of the
  // documents around this one, so a page around a real sign-in frame cannot hide. Every one of them has the secret's own
  // origin, or the host approved exactly this list (args.ancestors).
  var around = Array.from(window.location.ancestorOrigins);
  var approved = args.ancestors || [];
  if (around.every(function (origin) { return origin === args.origin; })) return null;
  if (around.length === approved.length && around.every(function (origin, i) { return origin === approved[i]; })) return null;
  return { error: "top_origin_mismatch", ancestors: around };
})
