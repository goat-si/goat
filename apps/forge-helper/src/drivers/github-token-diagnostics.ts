/** Only known token formats can establish token kind. Never expose the credential. */
export function diagnoseToken(token: string, header: string | null): {
  kind: "classic" | "fine-grained" | "github-app" | "unknown";
  missingScopes?: Array<"repo" | "read:org" | "workflow">;
} {
  const kind = token.startsWith("github_pat_") ? "fine-grained" :
    token.startsWith("ghs_") || token.startsWith("ghu_") ? "github-app" :
    token.startsWith("ghp_") || token.startsWith("gho_") ? "classic" : "unknown";
  if (kind !== "classic" || header === null || header.length > 4096) return { kind };
  const scopes = header === "" ? [] : header.split(",").map((scope) => scope.trim());
  if (scopes.some((scope) => !/^[a-z][a-z0-9:_-]*$/.test(scope))) return { kind };
  const required = ["repo", "read:org", "workflow"] as const;
  return { kind, missingScopes: required.filter((scope) => !scopes.includes(scope) && !(scope === "read:org" && (scopes.includes("write:org") || scopes.includes("admin:org")))) };
}
