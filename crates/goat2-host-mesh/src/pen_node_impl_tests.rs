//! The `GOAT_PEN_IMPL=rust` guards of pen_node: no service refresh (D6), and the Windows logon task lookup of row 6 of
//! the supervisor precedence (pen/internal/cli/service_task.go:41-64, service.go:107).

use std::ffi::OsString;
use std::sync::Mutex;

use goat2_mesh::pen::{ImplSelection, PenChannel};

use super::*;

/// Go's taskName for these accounts; the hashes are the first 4 bytes of SHA-256 of the lowercased account.
#[test]
fn task_names_follow_go() {
    for (account, release) in [
        (r"DESKTOP-AB12\Jun Kim", "goat2-pen-jun-kim-f4a7d597"),
        (r"CORP\j.doe_2", "goat2-pen-j.doe_2-23aede06"),
        ("solo", "goat2-pen-solo-5364f2f2"),
        (r"MACHINE\User--Name!!", "goat2-pen-user--name--f0189cca"),
        ("PC\\\u{dc}n\u{ef}code", "goat2-pen--n-code-f974c99d"),
    ] {
        assert_eq!(
            task_name(PenChannel::Release, account),
            release,
            "{account}"
        );
        assert_eq!(
            task_name(PenChannel::Dev, account),
            release.replacen("goat2-pen-", "goat2-dev-pen-", 1),
            "{account}"
        );
    }
}

struct Schtasks {
    exists: bool,
    calls: Mutex<Vec<(String, Vec<OsString>)>>,
}

impl ServiceCommands for Schtasks {
    fn run<'a>(
        &'a self,
        program: &'a str,
        args: Vec<OsString>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send + 'a>>
    {
        self.calls.lock().unwrap().push((program.to_owned(), args));
        let exists = self.exists;
        Box::pin(async move {
            if exists {
                Ok(String::new())
            } else {
                Err("ERROR: The system cannot find the file specified.".into())
            }
        })
    }
}

#[tokio::test]
async fn the_task_lookup_queries_this_accounts_task_and_nothing_else() {
    for exists in [true, false] {
        let commands = Schtasks {
            exists,
            calls: Mutex::new(Vec::new()),
        };
        assert_eq!(
            windows_task_installed(PenChannel::Release, r"CORP\j.doe_2", &commands).await,
            exists
        );
        let calls = commands.calls.into_inner().unwrap();
        assert_eq!(
            calls,
            vec![(
                "schtasks".to_owned(),
                ["/Query", "/TN", "goat2-pen-j.doe_2-23aede06"]
                    .map(OsString::from)
                    .to_vec()
            )]
        );
    }
}

#[test]
fn only_rust_refuses_the_service_refresh() {
    assert_eq!(refresh_refused(&ImplSelection::GO), None);
    assert_eq!(
        refresh_refused(&ImplSelection::from_value(Some("other".as_ref()))),
        None
    );
    assert!(refresh_refused(&ImplSelection::RUST).is_some());
}
