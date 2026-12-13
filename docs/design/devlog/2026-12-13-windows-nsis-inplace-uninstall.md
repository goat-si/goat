# Windows NSIS in-place uninstall must not exit 9

## Bug
`#5740` (`651b930005e`) made `Delete "$INSTDIR\Uninstall.exe"` and `RMDir "$INSTDIR"` fail closed with
`SetErrorLevel 9`. The release workflow runs `Uninstall.exe /S _?=$INSTDIR`
(`.github/workflows/goat2-windows-release.yml`). `_?=` tells NSIS not to copy the uninstaller to `%TEMP%`, so
`$EXEDIR` is `$INSTDIR` and Windows keeps the image locked. Both instructions then fail on every silent in-place
uninstall. Exit code 9 is unchanged for a real locked app file, a non-empty owned subdirectory, and a normal
`%TEMP%` uninstall whose own `Uninstall.exe` cannot be deleted.

## Fix
At the start of `Section "Uninstall"`, drop one trailing backslash on `$INSTDIR` unless that would leave a drive
root (`$EXEDIR` keeps the slash on `C:\`). `$3` is `locked` when `StrCmp "$EXEDIR" "$INSTDIR"` (case-insensitive).
Inventory files, the marker, and owned subdirectories still jump to `goat2_un_delete_failed`. The self delete and
the root `RMDir` are tolerated only while `Uninstall.exe` is still there. Owner shortcut, uninstall entry, and
protocol cleanup still run, so the exit code is 0. The workflow already removes `$INSTDIR` after that.

## Proof
RED before the script change: `#5740: _?=$INSTDIR runs in place` expected 0, got 9. The `%TEMP%` lock and the
in-place app-file / stray-subdirectory cases already exited 9. GREEN: `node --test scripts/release/windows-nsis-update.test.ts`
40 pass, 0 fail. No `crates/goat2-host-core/src/` change.
NOT RUN: Windows makensis and a live `_?=` uninstall. `pnpm -r typecheck` was not run (this worktree has no
`node_modules`). Scoped `tsc --noEmit --strict --skipLibCheck` on `windows-nsis-script.ts` and
`windows-nsis-update.test.ts` exited 0, using the merge checkout's TypeScript and `@types/node`.
