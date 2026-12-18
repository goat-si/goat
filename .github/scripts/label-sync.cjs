"use strict";

const { LABEL_BY_NAME } = require("./triage-labels.cjs");

/** Create taxonomy labels that do not exist yet. Existing labels are never edited. */
async function ensureLabels(github, { owner, repo }, names) {
  for (const name of names) {
    const spec = LABEL_BY_NAME.get(name);
    if (!spec) throw new Error("label outside the taxonomy: " + name);
    try {
      await github.rest.issues.getLabel({ owner, repo, name });
    } catch (err) {
      if (err.status !== 404) throw err;
      try {
        await github.rest.issues.createLabel({ owner, repo, name, color: spec.color, description: spec.description });
      } catch (createErr) {
        if (createErr.status !== 422) throw createErr;
        // 422 is also a validation failure: accept it only when another run created the label meanwhile.
        try {
          await github.rest.issues.getLabel({ owner, repo, name });
        } catch {
          throw createErr;
        }
      }
    }
  }
}

module.exports = { ensureLabels };
