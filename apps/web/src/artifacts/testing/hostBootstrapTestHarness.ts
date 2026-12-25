import bootstrapSource from "../../../../../crates/goat2-host-assets/src/artifact_render/bootstrap.rs?raw";

// The exact bootstrap goat2-host injects (crates/goat2-host-assets artifact_render bridge_bootstrap), read from its
// source so the shell side and the frame side cannot drift apart.

export function hostBootstrap(shellOrigin: string, bridges: readonly ("storage" | "ai")[] = ["storage"]): string {
  const source = bootstrapSource.slice(bootstrapSource.indexOf("pub fn bridge_bootstrap"));
  const unescape = (rust: string) => rust.replace(/\\\n/g, "").replace(/\\"/g, "\"");
  const literal = (after: string, open: string, close: string) => {
    const start = source.indexOf(open, source.indexOf(after)) + open.length;
    return unescape(source.slice(start, source.indexOf(close, start)));
  };
  const objects = bridges.map((bridge) => literal("if granted." + bridge, "objects.push_str(\n            \"", "\",\n        );")).join("");
  return literal("format!(\n", "format!(\n        \"", "\"\n    )").replace(/\{\{/g, "\u0001").replace(/\}\}/g, "\u0002")
    .replace("{origin}", () => JSON.stringify(shellOrigin)).replace("{bridges}", () => JSON.stringify(bridges).slice(1, -1)).replace("{objects}", () => objects)
    .replaceAll("\u0001", "{").replaceAll("\u0002", "}");
}

