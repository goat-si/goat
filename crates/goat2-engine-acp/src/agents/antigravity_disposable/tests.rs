use std::os::unix::fs::symlink;

use super::*;

const ID: &str = "5d2c7b1a-3e4f-4a6b-9c8d-1e2f3a4b5c6d";
const OTHER: &str = "11111111-1111-4111-8111-111111111111";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

struct Fixture {
    root: tempfile::TempDir,
    data: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let data = fs::canonicalize(root.path())
            .unwrap()
            .join("antigravity-acp");
        for folder in ["conversations", "annotations", "brain"] {
            fs::create_dir_all(data.join(folder)).unwrap();
        }
        Self { root, data }
    }

    fn profile(&self) -> &Path {
        self.root.path()
    }

    fn write(&self, session: &str) {
        for (path, folder) in session_paths(&self.data, session) {
            if folder {
                fs::create_dir(&path).unwrap();
                fs::write(path.join("transcript.jsonl"), "x").unwrap();
            } else {
                fs::write(path, "x").unwrap();
            }
        }
    }

    fn session(&self, session: &str) -> DisposableOwner {
        let owner = DisposableOwner::new();
        self.write(session);
        opened(self.profile(), session, &owner);
        owner
    }

    fn left(&self, session: &str) -> usize {
        session_paths(&self.data, session)
            .into_iter()
            .map(|(path, _)| path)
            .chain([self.data.join(ONE_OFF_SESSIONS_DIR).join(session)])
            .filter(|path| fs::symlink_metadata(path).is_ok())
            .count()
    }

    fn temp(&self) -> PathBuf {
        let temp = self.data.join("tmp");
        fs::create_dir(&temp).unwrap();
        temp
    }
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// All of a session's files, and its mark.
const ALL: usize = CONVERSATION_FILES.len() + 3;

#[test]
fn an_owned_session_goes_completely_and_alone() {
    let fixture = Fixture::new();
    let owner = fixture.session(ID);
    fixture.write(OTHER);
    assert_eq!(fixture.left(ID), ALL);
    assert!(ended(fixture.profile(), ID, &owner));
    assert_eq!(fixture.left(ID), 0);
    assert_eq!(fixture.left(OTHER), ALL - 1);
    assert_eq!(
        names(&fixture.data.join("conversations")).len(),
        CONVERSATION_FILES.len()
    );
}

#[test]
fn a_session_that_is_not_proven_to_be_owned_stays_whole() {
    let fixture = Fixture::new();
    let owner = fixture.session(ID);
    assert!(
        !ended(fixture.profile(), ID, &DisposableOwner::new()),
        "another owner"
    );
    assert!(!ended(fixture.profile(), OTHER, &owner), "no mark");
    assert!(
        !ended(fixture.profile(), "../conversations", &owner),
        "not an id"
    );
    // The first owner's mark is not replaced.
    opened(fixture.profile(), ID, &DisposableOwner::new());
    assert_eq!(fixture.left(ID), ALL);

    let later = DisposableOwner::from_mark(&format!(
        "{}\n{}\n",
        owner.token(),
        owner.opened_at_ms() + 60_000
    ))
    .unwrap();
    let mark = fixture.data.join(ONE_OFF_SESSIONS_DIR).join(ID);
    fs::write(&mark, later.to_mark()).unwrap();
    assert!(
        !ended(fixture.profile(), ID, &later),
        "files older than the owner"
    );
    fs::write(&mark, owner.to_mark()).unwrap();

    let brain = fixture.data.join("brain").join(ID);
    fs::remove_dir_all(&brain).unwrap();
    symlink(fixture.data.join("annotations"), &brain).unwrap();
    assert!(!ended(fixture.profile(), ID, &owner), "a link");
    assert_eq!(fixture.left(ID), ALL);
    fs::remove_file(&brain).unwrap();
    assert!(ended(fixture.profile(), ID, &owner));
}

#[test]
fn a_session_the_cli_holds_stays() {
    use std::os::fd::AsRawFd;
    let fixture = Fixture::new();
    let owner = fixture.session(ID);
    fs::create_dir(fixture.data.join("presence")).unwrap();
    let lock = fs::File::create(fixture.data.join(format!("presence/{ID}.lock"))).unwrap();
    // SAFETY: the descriptor is open.
    assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);
    assert!(!ended(fixture.profile(), ID, &owner));
    assert_eq!(fixture.left(ID), ALL);
    drop(lock);
    assert!(ended(fixture.profile(), ID, &owner));
}

#[test]
fn a_linked_data_folder_is_left_alone() {
    let fixture = Fixture::new();
    let owner = fixture.session(ID);
    let linked = tempfile::tempdir().unwrap();
    symlink(&fixture.data, linked.path().join("antigravity-acp")).unwrap();
    assert!(!ended(linked.path(), ID, &owner));
    assert_eq!(fixture.left(ID), ALL);
}

#[test]
fn a_session_a_stopped_host_left_goes_after_two_weeks() {
    let fixture = Fixture::new();
    fixture.session(ID);
    fixture.write(OTHER);
    // The mark of an older version names no owner.
    fs::write(fixture.data.join(ONE_OFF_SESSIONS_DIR).join(OTHER), "").unwrap();
    let now = SystemTime::now();
    sweep_sessions(&fixture.data, now + DAY * 13);
    assert_eq!(fixture.left(ID), ALL);
    sweep_sessions(&fixture.data, now + DAY * 15);
    assert_eq!(fixture.left(ID), 0);
    assert_eq!(fixture.left(OTHER), ALL);
}

fn nothing_open() -> Option<OpenPaths> {
    Some(OpenPaths::new())
}

#[test]
fn old_temp_entries_go_and_the_folder_stays() {
    let fixture = Fixture::new();
    let temp = fixture.temp();
    let elsewhere = fixture.profile().join("precious");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("file"), "x").unwrap();
    fs::create_dir_all(temp.join("build/deep")).unwrap();
    fs::write(temp.join("build/deep/file"), "x").unwrap();
    symlink(&elsewhere, temp.join("build/link")).unwrap();
    symlink(&elsewhere, temp.join("link")).unwrap();
    fs::create_dir_all(temp.join("checkout/.git")).unwrap();
    fs::create_dir(temp.join(".goat-reclaim-1")).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(temp.join("socket")).unwrap();

    let now = SystemTime::now();
    sweep_temp(&temp, now + DAY * 13, nothing_open);
    assert_eq!(names(&temp).len(), 5);
    sweep_temp(&temp, now + DAY * 15, || None);
    assert_eq!(names(&temp).len(), 5, "not known what is open");
    sweep_temp(&temp, now + DAY * 15, nothing_open);
    assert_eq!(names(&temp), [".goat-reclaim-1", "checkout", "socket"]);
    assert_eq!(names(&elsewhere), ["file"], "links are not followed");

    let linked = fixture.data.join("linked");
    symlink(&elsewhere, &linked).unwrap();
    sweep_temp(&linked, now + DAY * 15, nothing_open);
    assert_eq!(names(&elsewhere), ["file"]);
}

/// Reading or running an old file, or working in an old folder, changes none of its times.
#[cfg(target_os = "linux")]
#[test]
fn a_temp_entry_a_process_has_open_stays() {
    let fixture = Fixture::new();
    let temp = fixture.temp();
    fs::write(temp.join("open"), "x").unwrap();
    fs::write(temp.join("closed"), "x").unwrap();
    let _open = fs::File::open(temp.join("open")).unwrap();
    sweep_temp(&temp, SystemTime::now() + DAY * 15, open_paths);
    assert_eq!(names(&temp), ["open"]);
}

#[test]
fn lsof_output_names_the_open_paths() {
    use goat2_engine_api::open_paths::each_listed;
    let collect = |out: &str, pid: u32| -> Option<OpenPaths> {
        let mut open = OpenPaths::new();
        each_listed(out, pid, &mut |_, path| {
            open.insert(path);
        })?;
        Some(open)
    };
    let out = "p7\nfcwd\nn/tmp/a\np42\nf3\nn/tmp/b/c\nnTCP *:80\n";
    let open = collect(out, 42).unwrap();
    assert!(holds(&open, Path::new("/tmp/a")));
    assert!(holds(&open, Path::new("/tmp/b")));
    assert!(!holds(&open, Path::new("/tmp/bb")));
    assert_eq!(collect(out, 43), None);
}
