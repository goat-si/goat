//! Login-shell single-script extractor and GNU/POSIX `env` wrapper normalizer.
//!
//! Used by [`crate::exec_approval`] to pin exact raw script bytes on login-shell allow-once
//! approvals while rejecting `env` wrappers or shell flag sequences that could spoof `argv[0]`,
//! mutate CWD, split arguments, or smuggle trailing positional arguments (`$0`, `$1`, ...).

use std::path::Path;

use crate::permission_ceiling::ExecApprovalError;

/// Skip one or more leading `env` wrappers (`/usr/bin/env`, `env`, `-i`, `-u VAR`, `--`, `-`,
/// `NAME=VALUE`) using GNU/POSIX `env`'s 3-phase grammar to locate the real invoked shell binary.
///
/// Fails closed on GNU `env -S`/`--split-string`, `env -a`/`--argv0` (login-shell `argv[0]`
/// spoofing), `env -C`/`--chdir` (which would bypass canonical CWD binding), and any unknown flag.
fn unwrap_env_prefix<'a>(mut argv: &'a [&'a str]) -> Result<&'a [&'a str], ExecApprovalError> {
    loop {
        let Some(first) = argv.first().copied() else {
            return Ok(argv);
        };
        let basename = Path::new(first)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(first);
        if basename != "env" {
            return Ok(argv);
        }
        let mut idx = 1usize;
        // Phase 1: parse allowed `env` options until `--`, bare `-`, or a non-option operand.
        while idx < argv.len() {
            let tok = argv[idx];
            if tok == "--" {
                idx += 1;
                break;
            }
            if tok == "-" || !tok.starts_with('-') {
                break;
            }
            if tok == "-S"
                || tok == "--split-string"
                || tok.starts_with("-S")
                || tok.starts_with("--split-string=")
                || tok == "-a"
                || tok == "--argv0"
                || tok.starts_with("-a")
                || tok.starts_with("--argv0=")
                || tok == "-C"
                || tok == "--chdir"
                || tok.starts_with("-C")
                || tok.starts_with("--chdir=")
            {
                return Err(ExecApprovalError::InvalidInput(format!(
                    "env option {tok:?} is forbidden for single-script approval"
                )));
            }
            if matches!(
                tok,
                "-i" | "-0"
                    | "-v"
                    | "--ignore-environment"
                    | "--null"
                    | "--debug"
                    | "--block-signal"
                    | "--default-signal"
                    | "--ignore-signal"
            ) || tok.starts_with("--block-signal=")
                || tok.starts_with("--default-signal=")
                || tok.starts_with("--ignore-signal=")
            {
                idx += 1;
                continue;
            }
            if matches!(tok, "-u" | "--unset") {
                if idx + 1 >= argv.len() {
                    return Err(ExecApprovalError::InvalidInput(format!(
                        "env option {tok:?} requires an argument"
                    )));
                }
                idx += 2;
                continue;
            }
            if tok.starts_with("-u") || tok.starts_with("--unset=") {
                idx += 1;
                continue;
            }
            if !tok.starts_with("--") && tok.len() > 2 {
                let flags = &tok[1..];
                let mut valid = true;
                let mut needs_arg = false;
                for (pos, ch) in flags.char_indices() {
                    match ch {
                        'i' | '0' | 'v' => {}
                        'u' => {
                            if pos + 1 == flags.len() {
                                needs_arg = true;
                            }
                            break;
                        }
                        _ => {
                            valid = false;
                            break;
                        }
                    }
                }
                if valid {
                    if needs_arg {
                        if idx + 1 >= argv.len() {
                            return Err(ExecApprovalError::InvalidInput(format!(
                                "env option {tok:?} requires an argument"
                            )));
                        }
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                    continue;
                }
            }
            return Err(ExecApprovalError::InvalidInput(format!(
                "unsupported env option {tok:?} is forbidden for single-script approval"
            )));
        }
        // Phase 2: optional single post-option `-` (implies `-i` in GNU/POSIX `env`).
        if argv.get(idx) == Some(&"-") {
            idx += 1;
        }
        // Phase 3: GNU/POSIX `env` treats every post-option operand containing `=` as an env
        // assignment (`strchr(arg, '=')`), including `-- -foo=bar`, `1=2`, `/foo=bar`, `=1`.
        while argv.get(idx).is_some_and(|t| t.contains('=')) {
            idx += 1;
        }
        argv = &argv[idx..];
    }
}

/// Extract the exact raw script bytes when `argv` invokes a POSIX login shell with a single `-c`
/// script (`sh -lc`, `bash -l -c`, `bash -e -l -c`, `bash --noprofile -l -c`, `bash -lce`,
/// `bash +lc`, `bash + -lc`, `bash -c -l`, `bash -o login -c`, `bash -oe errexit -l -c`, nested
/// `env`, etc.).
///
/// Security invariants:
/// - Models real POSIX/bash boolean `-c` option parsing across both `-` and `+` short flag
///   clusters (every `o`/`O` in a cluster consumes one following option argument; `l` and `c`
///   activate login/command mode under both `-` and `+` matching live bash behavior; bare `+` is a
///   no-op option token), long options (`--login`, `--norc`, `--noprofile`, `--rcfile`,
///   `--init-file`), and `--`/`-`.
/// - Fails closed on `env -S`/`--split-string`, `env -a`/`--argv0`, `env -C`/`--chdir`, unknown
///   `env` options, malformed/ambiguous flag clusters containing `c` or `l`, missing `-c` script
///   payload, or any trailing positional arguments (`$0`, `$1`, ...) after a login-shell `-c`.
/// - Returns `Ok(None)` for non-shell or non-login shell commands.
pub fn extract_login_shell_single_script(
    argv: &[&str],
) -> Result<Option<Vec<u8>>, ExecApprovalError> {
    let effective = unwrap_env_prefix(argv)?;
    let Some(program) = effective.first().copied() else {
        return Ok(None);
    };
    let basename = Path::new(program)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(program);
    let is_shell = matches!(
        basename,
        "sh" | "bash" | "zsh" | "dash" | "fish" | "ash" | "ksh" | "-sh" | "-bash" | "-zsh"
    );
    if !is_shell {
        return Ok(None);
    }

    let mut is_login = basename.starts_with('-');
    let mut saw_c = false;
    let mut i = 1usize;
    while i < effective.len() {
        let arg = effective[i];
        if arg == "--" || arg == "-" {
            i += 1;
            break;
        }
        if arg == "--login" {
            is_login = true;
            i += 1;
            continue;
        }
        if matches!(arg, "--rcfile" | "--init-file") {
            if i + 1 >= effective.len() {
                return Err(ExecApprovalError::InvalidInput(format!(
                    "shell {arg} option requires a path argument"
                )));
            }
            i += 2;
            continue;
        }
        if arg.starts_with("--") {
            i += 1;
            continue;
        }
        if arg == "+" {
            // Bare `+` is a no-op option token in bash and dash; option parsing continues.
            i += 1;
            continue;
        }
        if arg == "-ologin" {
            is_login = true;
            i += 1;
            continue;
        }
        if (arg.starts_with('-') || arg.starts_with('+')) && arg.len() >= 2 {
            let flags = &arg[1..];
            if !flags.bytes().all(|b| b.is_ascii_alphabetic()) {
                if flags.contains('c') || flags.contains('l') {
                    return Err(ExecApprovalError::InvalidInput(format!(
                        "ambiguous shell option cluster {arg:?} is forbidden for single-script approval"
                    )));
                }
                break;
            }
            let mut option_arg_kinds = Vec::new();
            for ch in flags.chars() {
                match ch {
                    'l' => is_login = true,
                    'c' => saw_c = true,
                    'o' | 'O' => option_arg_kinds.push(ch),
                    _ => {}
                }
            }
            i += 1;
            for kind in option_arg_kinds {
                let Some(&opt) = effective.get(i) else {
                    return Err(ExecApprovalError::InvalidInput(format!(
                        "shell {arg} flag requires an option name"
                    )));
                };
                if kind == 'o' && opt == "login" {
                    is_login = true;
                }
                i += 1;
            }
            continue;
        }
        // First non-option operand stops shell option parsing.
        break;
    }

    if !saw_c {
        return Ok(None);
    }
    let Some(&body) = effective.get(i) else {
        return Err(ExecApprovalError::InvalidInput(
            "shell -c flag requires a script payload".into(),
        ));
    };
    if !is_login {
        return Ok(None);
    }
    if i + 1 < effective.len() {
        return Err(ExecApprovalError::InvalidInput(
            "trailing positional arguments after login-shell -c script are forbidden on single-script approval"
                .into(),
        ));
    }
    Ok(Some(body.as_bytes().to_vec()))
}
