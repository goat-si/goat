//! goat2 schema: the JSON Schema and TypeScript of GOAT's contracts, from the generated files of the source this
//! program was built from (packed by build.rs). Needs no host, data folder or source checkout.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

// Only the folder names: calling the generator here would link it for every contract type (docs/RELEASE.md "Host
// binary size").
use goat2_contracts::codegen::{SCHEMA_DIR, TS_DIR};
use serde_json::{Value, json};

use crate::cli::args::{SchemaArgs, SchemaFormat};
use crate::cli::{CliOutcome, CliOutput, EXIT_OK, output};

/// The output is static text of the program, so it is printed without the general redaction,
/// which would mask words of the schemas themselves.
pub fn execute_output(args: &SchemaArgs, json: bool) -> CliOutput {
    match render(args, json) {
        Ok(stdout) => CliOutput {
            stdout,
            stderr: String::new(),
            exit_code: EXIT_OK,
        },
        Err((code, message)) => {
            output::format_outcome(&CliOutcome::error(code, message), None, json)
        }
    }
}

type Failure = (&'static str, String);

static SCHEMAS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/schemas.deflate"));
static TYPES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/types.deflate"));

fn render(args: &SchemaArgs, json: bool) -> Result<String, Failure> {
    let known = match args.format {
        SchemaFormat::Json => schemas()?,
        SchemaFormat::TypeScript => types()?,
    };
    if args.list {
        let names: Vec<&String> = known.keys().collect();
        return Ok(if json {
            json!({"status": "ok", "names": names}).to_string()
        } else {
            known.into_keys().collect::<Vec<_>>().join("\n")
        });
    }
    if let Some(name) = args.names.iter().find(|name| !known.contains_key(*name)) {
        // An argument has letters and digits only (args::offline).
        let message = match args.format {
            SchemaFormat::Json => format!(
                "{name} has no JSON Schema of its own. goat2 schema --list names the types that do. A type used only inside others is printed with --format typescript."
            ),
            SchemaFormat::TypeScript => format!(
                "There is no contract type {name}. goat2 schema --list --format typescript names them all."
            ),
        };
        return Err(("unknown_type", message));
    }
    match args.format {
        SchemaFormat::Json => json_text(known, &args.names, json),
        SchemaFormat::TypeScript => {
            let text = typescript_text(&known, &args.names);
            Ok(if json {
                json!({"status": "ok", "typescript": text}).to_string()
            } else {
                text
            })
        }
    }
}

/// Text by repository path, from a pack (build.rs has the format).
fn unpack(pack: &[u8]) -> Result<BTreeMap<String, String>, Failure> {
    let read = || -> Option<BTreeMap<String, String>> {
        let mut text = String::new();
        let mut packed = flate2::read::DeflateDecoder::new(pack);
        packed.read_to_string(&mut text).ok()?;
        let (index, parts) = text.split_once('\0')?;
        let parts: Vec<&str> = parts.split_terminator('\0').collect();
        (index.lines())
            .map(|line| {
                let mut words = line.split(' ');
                let path = words.next()?.to_owned();
                let text = words.map(|number| parts.get(number.parse::<usize>().ok()?).copied());
                Some((path, text.collect::<Option<String>>()?))
            })
            .collect()
    };
    read().ok_or_else(|| {
        (
            "schema_failed",
            "The contract types inside this program could not be read.".to_owned(),
        )
    })
}

/// Schema text by type name.
fn schemas() -> Result<BTreeMap<String, String>, Failure> {
    let prefix = format!("{SCHEMA_DIR}/");
    Ok((unpack(SCHEMAS)?.into_iter())
        .filter_map(|(path, text)| {
            let name = path.strip_prefix(&prefix)?.strip_suffix(".schema.json")?;
            Some((name.to_owned(), text))
        })
        .collect())
}

/// TypeScript text by type name.
fn types() -> Result<BTreeMap<String, String>, Failure> {
    let prefix = format!("{TS_DIR}/");
    Ok((unpack(TYPES)?.into_iter())
        .filter_map(|(path, text)| {
            let name = path.strip_prefix(&prefix)?.strip_suffix(".ts")?;
            let name = name.rsplit('/').next()?;
            (!matches!(name, "index" | "limits")).then(|| (name.to_owned(), text))
        })
        .collect())
}

fn json_text(
    mut known: BTreeMap<String, String>,
    names: &[String],
    json: bool,
) -> Result<String, Failure> {
    if !names.is_empty() {
        known.retain(|name, _| names.contains(name));
    }
    if let ([name], false) = (names, json)
        && let Some(text) = known.get(name)
    {
        return Ok(text.trim_end().to_owned());
    }
    let schemas = (known.into_iter())
        .map(|(name, text)| Ok((name, serde_json::from_str::<Value>(&text)?)))
        .collect::<Result<BTreeMap<_, _>, serde_json::Error>>()
        .map_err(|_| {
            (
                "schema_failed",
                "A schema could not be rendered.".to_owned(),
            )
        })?;
    let all = if json {
        json!({"status": "ok", "schemas": schemas}).to_string()
    } else {
        serde_json::to_string_pretty(&json!({"schemas": schemas})).unwrap_or_default()
    };
    Ok(all)
}

/// The named types and every type they use, as one module. All types without names.
fn typescript_text(known: &BTreeMap<String, String>, names: &[String]) -> String {
    let import = |line: &str| -> Option<String> {
        let path = line.strip_prefix("import ")?.rsplit_once(" from ")?.1;
        let file = path.trim_matches(['"', ';', ' ']).rsplit('/').next()?;
        Some(file.trim_end_matches(".ts").to_owned())
    };
    let mut wanted: Vec<String> = match names {
        [] => known.keys().cloned().collect(),
        names => names.to_vec(),
    };
    let mut included = BTreeSet::new();
    while let Some(name) = wanted.pop() {
        if let Some(text) = known.get(&name)
            && included.insert(name)
        {
            wanted.extend(text.lines().filter_map(import));
        }
    }
    let mut out = String::from("// GOAT contract types, printed by goat2 schema.\n");
    for text in included.iter().filter_map(|name| known.get(name)) {
        let body: Vec<&str> = (text.lines())
            .filter(|line| {
                !line.starts_with("import ") && !line.starts_with("// This file was generated")
            })
            .collect();
        out.push('\n');
        out.push_str(body.join("\n").trim());
        out.push('\n');
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
#[path = "schema_cmd_tests.rs"]
mod tests;
