// Lifted from GOAT v1 packages/shared/src/cliPath.test.ts (origin/dev 916b5ccc1b2): the pure cases,
// vite-plus expect rewritten as node:assert, values unchanged. Left out: resolveCommandPath and the
// login-shell note (not lifted).
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { appendWellKnownCliDirs, wellKnownCliDirs } from "./cliPath.ts";

const DARWIN_USER_DIRS = (home: string) => [
  `${home}/.local/bin`,
  `${home}/.bun/bin`,
  `${home}/.npm-global/bin`,
  `${home}/.volta/bin`,
  `${home}/.cargo/bin`,
  `${home}/.nodenv/shims`,
  `${home}/.asdf/shims`,
  `${home}/.local/share/mise/shims`,
  `${home}/.nvm/current/bin`,
  `${home}/Library/pnpm`,
  `${home}/Library/Application Support/fnm/aliases/default/bin`,
  "/opt/homebrew/bin",
  "/usr/local/bin",
];

const LINUX_USER_DIRS = (home: string) => [
  `${home}/.local/bin`,
  `${home}/.bun/bin`,
  `${home}/.npm-global/bin`,
  `${home}/.volta/bin`,
  `${home}/.cargo/bin`,
  `${home}/.nodenv/shims`,
  `${home}/.asdf/shims`,
  `${home}/.local/share/mise/shims`,
  `${home}/.nvm/current/bin`,
  `${home}/.local/share/pnpm`,
  `${home}/.local/share/fnm/aliases/default/bin`,
  "/home/linuxbrew/.linuxbrew/bin",
  "/usr/local/bin",
];

describe("well-known CLI folders", () => {
  // An empty PATH component means the working directory; dropping one would change what runs.
  for (const [label, original] of [
    ["a trailing delimiter", "/usr/bin:"],
    ["a leading delimiter", ":/usr/bin"],
    ["an empty component in the middle", "/usr/bin::/bin"],
    ["only empty components", ":"],
    ["spaces around an entry", " /usr/bin :/bin"],
  ] as const) {
    it(`appends to the PATH exactly as it is, with ${label}`, () => {
      const appended = appendWellKnownCliDirs(original, "darwin", "/Users/me");
      assert.equal(appended, `${original}:${DARWIN_USER_DIRS("/Users/me").join(":")}`);
      assert.equal(appended.startsWith(original + ":"), true);
    });
  }

  it("keeps the PATH byte for byte when a folder is already on it, empty components included", () => {
    const original = ":/opt/homebrew/bin::/Users/me/.local/bin:";
    const rest = DARWIN_USER_DIRS("/Users/me").filter((d) => d !== "/opt/homebrew/bin" && d !== "/Users/me/.local/bin");
    assert.equal(appendWellKnownCliDirs(original, "darwin", "/Users/me"), `${original}:${rest.join(":")}`);
    const complete = `${DARWIN_USER_DIRS("/Users/me").join(":")}:`;
    assert.equal(appendWellKnownCliDirs(complete, "darwin", "/Users/me"), complete);
  });

  it("adds the folders last without reordering or repeating what PATH already has", () => {
    const rest = DARWIN_USER_DIRS("/Users/me").filter((d) => d !== "/Users/me/.local/bin");
    assert.equal(
      appendWellKnownCliDirs("/shell/bin:/Users/me/.local/bin/:/usr/bin", "darwin", "/Users/me/"),
      `/shell/bin:/Users/me/.local/bin/:/usr/bin:${rest.join(":")}`,
    );
    assert.equal(
      appendWellKnownCliDirs("/usr/bin", "linux", "/home/me"),
      `/usr/bin:${LINUX_USER_DIRS("/home/me").join(":")}`,
    );
  });

  it("names absolute folders only and supports Windows npm/user CLI dirs without duplicating case-insensitively", () => {
    assert.equal(appendWellKnownCliDirs(undefined, "darwin", "/Users/me"), undefined);
    // A home holding the PATH delimiter would split into a relative entry such as ./.local/bin.
    for (const home of [undefined, "", "relative/home", "~", "/", "//", "/Users/alice:."]) {
      assert.deepEqual(wellKnownCliDirs("linux", home), ["/home/linuxbrew/.linuxbrew/bin", "/usr/local/bin"]);
    }
    assert.equal(appendWellKnownCliDirs("/usr/bin", "darwin", "/Users/alice:."), "/usr/bin:/opt/homebrew/bin:/usr/local/bin");
    assert.deepEqual(wellKnownCliDirs("win32", "C:\\Users\\me", "C:\\Users\\me\\AppData\\Roaming"), [
      "C:\\Users\\me\\AppData\\Roaming\\npm",
      "C:\\Users\\me\\.local\\bin",
      "C:\\Users\\me\\.volta\\bin",
      "C:\\Users\\me\\.bun\\bin",
      "C:\\Users\\me\\.cargo\\bin",
    ]);
    assert.equal(
      appendWellKnownCliDirs("C:\\Windows;c:\\users\\me\\appdata\\roaming\\npm\\", "win32", "C:\\Users\\me", "C:\\Users\\me\\AppData\\Roaming"),
      "C:\\Windows;c:\\users\\me\\appdata\\roaming\\npm\\;C:\\Users\\me\\.local\\bin;C:\\Users\\me\\.volta\\bin;C:\\Users\\me\\.bun\\bin;C:\\Users\\me\\.cargo\\bin",
    );
    assert.equal(appendWellKnownCliDirs(null, "darwin", "/Users/me"), null);
    assert.equal(appendWellKnownCliDirs("", "darwin", "/Users/me"), "");
  });

  it("keeps a home folder whose name ends in a space, and only strips trailing slashes", () => {
    assert.deepEqual(wellKnownCliDirs("darwin", "/Users/al //"), DARWIN_USER_DIRS("/Users/al "));
    assert.equal(
      appendWellKnownCliDirs("/usr/bin:/Users/al/.local/bin", "darwin", "/Users/al "),
      `/usr/bin:/Users/al/.local/bin:${DARWIN_USER_DIRS("/Users/al ").join(":")}`,
    );
  });
});
