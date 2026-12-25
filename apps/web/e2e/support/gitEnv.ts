// Every Playwright config imports this first, so the config process, its workers, the dev server and every
// real host an e2e starts run git with a fixed test config instead of the user's global and system config.
// The user's config made e2e machine-dependent (signing, hooks, templates); a config that signs every commit
// with an SSH key literal left .git_signing_key_tmp* files in TMPDIR whenever git was killed. The file is
// the one goat2-host-testkit writes for Rust tests (same path, same content): an identity, no signing.
import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import path from "node:path";

import { removeInheritedGitEnv } from "@goat2/shared/testing/gitEnv";

import { requireTestBrowserOnStartupDisk } from "../../src/test/testBrowserDisk.ts";

requireTestBrowserOnStartupDisk();

const TEST_GIT_CONFIG = "[user]\n\tname = GOAT Test\n\temail = test@goat.invalid\n[commit]\n\tgpgsign = false\n[tag]\n\tgpgsign = false\n";

const testGitConfig = (): string => {
  const home = homedir();
  const dir = path.join(home ? path.join(home, ".cache/goat2/scratch") : tmpdir(), "testkit");
  const file = path.join(dir, "gitconfig");
  try {
    if (readFileSync(file, "utf8") === TEST_GIT_CONFIG) return file;
  } catch {
    // Missing: written below.
  }
  mkdirSync(dir, { recursive: true });
  // Configs and workers start in parallel: each writes its own file and renames it into place.
  const tmp = path.join(dir, `gitconfig.${process.pid}.tmp`);
  writeFileSync(tmp, TEST_GIT_CONFIG);
  renameSync(tmp, file);
  return file;
};

// A run started from a git hook inherits GIT_DIR and friends; drop every inherited GIT_* first (v1 #1114).
removeInheritedGitEnv(process.env);
process.env.GIT_CONFIG_GLOBAL = testGitConfig();
process.env.GIT_CONFIG_NOSYSTEM = "1";
