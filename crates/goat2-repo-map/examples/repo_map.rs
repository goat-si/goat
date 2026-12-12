//! Prints the repository map of a folder, cold and then warm:
//! `cargo run -p goat2-repo-map --example repo_map -- <folder> [budget] [focus-ident...]`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use goat2_repo_map::{RepoMapConfig, RepoMapRequest, RepoMapper};

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().unwrap_or_else(|| ".".into()));
    let budget = args.next().and_then(|b| b.parse().ok());
    let focus_idents: Vec<String> = args.collect();
    let mapper = RepoMapper::new(RepoMapConfig::default());
    let deny: goat2_repo_map::DenyFn = Arc::new(|_: &Path, _| false);
    let request = RepoMapRequest {
        root,
        budget_tokens: budget,
        focus_idents,
        ..RepoMapRequest::default()
    };
    for pass in ["cold", "warm"] {
        let started = Instant::now();
        match mapper.map(&request, &deny) {
            Ok(map) => {
                if pass == "warm" {
                    println!("{}", map.map);
                }
                eprintln!(
                    "{pass}: {:?}, {} files scanned, {} shown, {} symbols, {}/{} tokens, cache {:?}",
                    started.elapsed(),
                    map.files_scanned,
                    map.files_shown,
                    map.symbols_shown,
                    map.tokens,
                    map.budget_tokens,
                    map.cache
                );
            }
            Err(e) => {
                eprintln!("{pass}: {e}");
                std::process::exit(1);
            }
        }
    }
}
