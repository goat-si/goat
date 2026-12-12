import { describe, expect, it } from "vite-plus/test";

import { fallbackTranslate } from "../i18n/safeGT";
import {
  newFolderErrorMessage,
  newFolderNameProblem,
  newFolderNameReady,
  newFolderParents,
  newFolderStartPath,
} from "./newFolder";

const gt = fallbackTranslate;

describe("newFolderErrorMessage", () => {
  it.each([
    ["already_exists", "A file or folder with this name already exists."],
    ["invalid_name", "Use a plain folder name: no “..”, control characters or reserved names."],
    ["workspace_path_outside_root", "The folder has to stay inside this workspace."],
    ["resolved_path_outside_root", "The folder has to stay inside this workspace."],
    ["permission_denied", "Permission denied creating the folder."],
    ["parent_missing", "The parent folder no longer exists."],
    ["protected_location", "Folders cannot be created in this location."],
    ["not_connected", "The environment is not connected."],
    ["unsupported", "This connection cannot make folders."],
    ["bad_frame", "This connection cannot make folders."],
    ["unknown_frame", "This connection cannot make folders."],
    ["not_authorized", "This connection cannot make folders."],
    ["create_directory_failed", "The folder could not be created."],
  ])("turns the host's %s refusal into a sentence", (reason, sentence) => {
    expect(newFolderErrorMessage({ code: "invalid_argument", reason, message: "raw host text" }, gt)).toBe(
      sentence,
    );
  });

  it("keeps the host's own message for any other refusal, and a plain sentence when there is none", () => {
    expect(
      newFolderErrorMessage({ reason: "parent_not_directory", message: " A file named a is in the way. " }, gt),
    ).toBe("A file named a is in the way.");
    expect(newFolderErrorMessage({ reason: "", message: "" }, gt)).toBe("The folder could not be created.");
    expect(newFolderErrorMessage(undefined, gt)).toBe("The folder could not be created.");
  });

  it("keeps client-side errors (no reason) out of the sentence", () => {
    expect(newFolderErrorMessage(new Error("Host did not return workspaceDirectoryCreated"), gt)).toBe(
      "The folder could not be created.",
    );
    expect(newFolderErrorMessage({ _tag: "Goat2WireError", message: "Socket error" }, gt)).toBe(
      "The folder could not be created.",
    );
  });
});

describe("newFolderNameProblem", () => {
  it("leaves names the host decides on alone", () => {
    expect(newFolderNameProblem("", true, gt)).toBeNull();
    expect(newFolderNameProblem("docs", true, gt)).toBeNull();
    expect(newFolderNameProblem("a/b", true, gt)).toBeNull();
    expect(newFolderNameProblem("./a/b/", true, gt)).toBeNull();
    expect(newFolderNameProblem("new-app", false, gt)).toBeNull();
  });

  it("refuses a path that leaves the workspace before asking the host", () => {
    for (const name of ["/etc/x", "~/x", "C:\\x", "\\\\server\\share"]) {
      expect(newFolderNameProblem(name, true, gt)).toBe("The folder has to stay inside this workspace.");
    }
  });

  it("refuses .. anywhere, and any separator in a single name", () => {
    const invalid = "Use a plain folder name: no “..”, control characters or reserved names.";
    expect(newFolderNameProblem("a/../b", true, gt)).toBe(invalid);
    expect(newFolderNameProblem("..", false, gt)).toBe(invalid);
    expect(newFolderNameProblem("a/b", false, gt)).toBe(invalid);
    expect(newFolderNameProblem("~/x", false, gt)).toBe(invalid);
    expect(newFolderNameProblem("/x", false, gt)).toBe(invalid);
  });

  // #5648: the host drops empty and "." segments (create_dir.rs folder_segments), so a name made only of them names no
  // folder and the host refuses it; "a//b" and "./a/b/" still name a/b and stay the host's call.
  it("refuses a nested name that names no folder at all, as the host and the web do", () => {
    const invalid = "Use a plain folder name: no “..”, control characters or reserved names.";
    for (const name of [".", "./", ".//.", ".\\."]) {
      expect(newFolderNameProblem(name, true, gt)).toBe(invalid);
    }
    expect(newFolderNameProblem("a//b", true, gt)).toBeNull();
    expect(newFolderNameProblem("a\\b", true, gt)).toBeNull();
  });
});

describe("newFolderNameReady", () => {
  // #5648: Files starts the field at the selected folder ("src/"); Create stays off until a folder name follows it,
  // because that name alone is the folder that already exists.
  it("waits for a folder name after the folder the field started in", () => {
    for (const name of ["src/", "src", " src/ ", "./src//", "src\\"]) {
      expect(newFolderNameReady(name, true, "src/")).toBe(false);
    }
    expect(newFolderNameReady("src/new", true, "src/")).toBe(true);
    expect(newFolderNameReady("src\\new", true, "src/")).toBe(true);
    expect(newFolderNameReady("lib/", true, "src/")).toBe(true);
  });

  it("needs any text at all when the field starts empty or takes one plain name", () => {
    expect(newFolderNameReady("   ", true, "")).toBe(false);
    expect(newFolderNameReady("docs", true, "")).toBe(true);
    expect(newFolderNameReady("", false, "")).toBe(false);
    expect(newFolderNameReady("new-app", false, "new-app")).toBe(true);
  });
});

describe("newFolderParents", () => {
  it("lists the folders above a new folder, outermost first", () => {
    expect(newFolderParents("a")).toEqual([]);
    expect(newFolderParents("a/b")).toEqual(["a"]);
    expect(newFolderParents("src/a/b")).toEqual(["src", "src/a"]);
  });
});

describe("newFolderStartPath", () => {
  const entries = [
    { path: "src", kind: "directory" as const },
    { path: "src/app.ts", kind: "file" as const },
    { path: "README.md", kind: "file" as const },
  ];

  it("starts in the selected folder, the selected file's folder, or the top", () => {
    expect(newFolderStartPath(null, entries)).toBe("");
    expect(newFolderStartPath("src", entries)).toBe("src/");
    expect(newFolderStartPath("src/app.ts", entries)).toBe("src/");
    expect(newFolderStartPath("README.md", entries)).toBe("");
    expect(newFolderStartPath("lib/unknown.ts", entries)).toBe("lib/");
  });

  it("starts at the top for a file opened from outside the workspace", () => {
    expect(newFolderStartPath("/Users/me/notes/todo.md", entries)).toBe("");
    expect(newFolderStartPath("~/notes/todo.md", entries)).toBe("");
    expect(newFolderStartPath("C:\\notes\\todo.md", entries)).toBe("");
  });
});
