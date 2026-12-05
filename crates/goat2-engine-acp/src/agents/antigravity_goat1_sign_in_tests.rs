use super::*;
use std::sync::{Arc, Barrier};
use std::time::Duration;

const KEY: &str = "ac0a3dfd6dddb20962cecff6ee5fe65e19d3923be20e52c5ab52ff877f7e4c32";

struct Fixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    homes: Vec<PathBuf>,
    target: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let target = dir
        .path()
        .join("goat2/providers/antigravity")
        .join(KEY)
        .join("antigravity-acp");
    std::fs::create_dir_all(&target).unwrap();
    Fixture {
        homes: goat1_homes(&home, None),
        _dir: dir,
        home,
        target,
    }
}

/// A GOAT 1 sign-in file under the GOAT 1 home `goat1_home` (relative to the person's home),
/// changed `age` ago.
fn goat1_file(home: &Path, goat1_home: &str, name: &str, body: &str, age: Duration) -> PathBuf {
    let dir = home
        .join(goat1_home)
        .join("userdata/providers/antigravity")
        .join(KEY)
        .join("antigravity-acp");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(SystemTime::now() - age).unwrap();
    path
}

fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn sign_in_files(target: &Path) -> Vec<&'static str> {
    SIGN_IN_FILES
        .into_iter()
        .filter(|name| std::fs::symlink_metadata(target.join(name)).is_ok())
        .collect()
}

#[test]
fn the_goat1_homes_follow_v1() {
    let u = Path::new("/u");
    let defaults: Vec<PathBuf> = [".goat", ".goat/desktop", ".goat/desktop-nightly", ".t3"]
        .iter()
        .map(|home| u.join(home))
        .collect();
    assert_eq!(goat1_homes(u, None), defaults);
    assert_eq!(goat1_homes(u, Some("  ")), defaults);
    // A relative GOAT_HOME is not a place GOAT 1 could be found.
    assert_eq!(goat1_homes(u, Some("rel/goat")), defaults);
    // GOAT_HOME must be absolute on this OS (`/srv/goat` has no drive, so not on Windows).
    let srv = if cfg!(windows) {
        r"C:\srv\goat"
    } else {
        "/srv/goat"
    };
    let mut explicit = vec![PathBuf::from(srv)];
    explicit.extend(defaults.iter().cloned());
    assert_eq!(goat1_homes(u, Some(&format!(" {srv} "))), explicit);
    assert_eq!(goat1_homes(u, Some("/u/.goat")), defaults);
    assert_eq!(
        goat1_acp_directories(&goat1_homes(u, None)[..1], KEY),
        [u.join(".goat/userdata/providers/antigravity")
            .join(KEY)
            .join("antigravity-acp")]
    );
}

/// The owner's case: GOAT 1 is signed in, GOAT 2's profile is not. Exactly one file arrives, the
/// GOAT 1 sign-in file that changed last, private, and the check is recorded.
#[test]
fn a_profile_without_a_sign_in_adopts_the_newest_goat1_sign_in_file() {
    let f = fixture();
    goat1_file(
        &f.home,
        ".goat",
        "antigravity-oauth-token",
        "older",
        Duration::from_secs(600),
    );
    goat1_file(
        &f.home,
        ".goat/desktop-nightly",
        "antigravity-oauth-token",
        "newer",
        Duration::from_secs(60),
    );
    goat1_file(
        &f.home,
        ".goat/desktop-nightly",
        "acp_token.json",
        "harness",
        Duration::from_secs(120),
    );

    assert_eq!(adopt(&f.target, &f.homes, KEY).unwrap(), Adoption::Adopted);
    assert_eq!(sign_in_files(&f.target), ["antigravity-oauth-token"]);
    assert_eq!(
        read(&f.target.join("antigravity-oauth-token")).as_deref(),
        Some("newer")
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(f.target.join("antigravity-oauth-token"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert!(f.target.join(MARKER).exists());
    let leftovers: Vec<_> = std::fs::read_dir(&f.target)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

/// The harness file is adopted when it is the newest, under its own name, alone.
#[test]
fn the_newest_file_may_be_the_harness_token() {
    let f = fixture();
    goat1_file(
        &f.home,
        ".goat",
        "antigravity-oauth-token",
        "cli",
        Duration::from_secs(600),
    );
    goat1_file(
        &f.home,
        ".t3",
        "acp_token.json",
        "harness",
        Duration::from_secs(5),
    );
    assert_eq!(adopt(&f.target, &f.homes, KEY).unwrap(), Adoption::Adopted);
    assert_eq!(sign_in_files(&f.target), ["acp_token.json"]);
}

/// An explicit GOAT 1 `GOAT_HOME` is searched too (v1 otherGoatHomes.ts:25).
#[test]
fn an_explicit_goat_home_is_searched() {
    let f = fixture();
    goat1_file(
        &f.home,
        "custom-goat",
        "antigravity-oauth-token",
        "custom",
        Duration::from_secs(1),
    );
    let homes = goat1_homes(&f.home, f.home.join("custom-goat").to_str());
    assert_eq!(adopt(&f.target, &homes, KEY).unwrap(), Adoption::Adopted);
    assert_eq!(
        read(&f.target.join("antigravity-oauth-token")).as_deref(),
        Some("custom")
    );
}

/// GOAT 2's own sign-in wins: nothing is copied over or beside it. This is also the retry after a
/// start that copied the file but stopped before the marker.
#[test]
fn a_profile_with_its_own_sign_in_is_left_alone() {
    let f = fixture();
    goat1_file(
        &f.home,
        ".goat",
        "antigravity-oauth-token",
        "goat1",
        Duration::from_secs(1),
    );
    std::fs::write(f.target.join("acp_token.json"), "goat2").unwrap();

    assert_eq!(
        adopt(&f.target, &f.homes, KEY).unwrap(),
        Adoption::AlreadySignedIn
    );
    assert_eq!(
        read(&f.target.join("acp_token.json")).as_deref(),
        Some("goat2")
    );
    assert_eq!(sign_in_files(&f.target), ["acp_token.json"]);
    assert!(f.target.join(MARKER).exists());
}

/// The check runs once: signing out of GOAT 2 later does not bring GOAT 1's sign-in back.
#[test]
fn a_sign_out_after_the_adoption_is_not_undone() {
    let f = fixture();
    goat1_file(
        &f.home,
        ".goat",
        "antigravity-oauth-token",
        "goat1",
        Duration::from_secs(1),
    );
    assert_eq!(adopt(&f.target, &f.homes, KEY).unwrap(), Adoption::Adopted);

    std::fs::remove_file(f.target.join("antigravity-oauth-token")).unwrap();
    assert_eq!(
        adopt(&f.target, &f.homes, KEY).unwrap(),
        Adoption::AlreadyChecked
    );
    assert!(sign_in_files(&f.target).is_empty());
}

/// Factories adopting the same profile at once: one copies, the others find the check done, and
/// the profile ends with exactly one sign-in file.
#[test]
fn concurrent_adoptions_copy_once() {
    let f = fixture();
    goat1_file(
        &f.home,
        ".goat",
        "antigravity-oauth-token",
        "a",
        Duration::from_secs(30),
    );
    goat1_file(
        &f.home,
        ".goat/desktop",
        "acp_token.json",
        "b",
        Duration::from_secs(30),
    );
    let barrier = Arc::new(Barrier::new(8));
    let outcomes: Vec<Adoption> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let barrier = barrier.clone();
                let mut homes = f.homes.clone();
                let turn = i % homes.len();
                homes.rotate_left(turn);
                let target = f.target.clone();
                scope.spawn(move || {
                    barrier.wait();
                    adopt(&target, &homes, KEY).unwrap()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(
        outcomes.iter().filter(|o| **o == Adoption::Adopted).count(),
        1,
        "{outcomes:?}"
    );
    assert!(
        outcomes
            .iter()
            .all(|o| matches!(o, Adoption::Adopted | Adoption::AlreadyChecked)),
        "{outcomes:?}"
    );
    assert_eq!(sign_in_files(&f.target).len(), 1);
}

#[test]
fn without_a_goat1_sign_in_nothing_is_copied_and_the_check_is_recorded() {
    let f = fixture();
    assert_eq!(
        adopt(&f.target, &f.homes, KEY).unwrap(),
        Adoption::NoGoat1SignIn
    );
    assert!(f.target.join(MARKER).exists());
    assert!(sign_in_files(&f.target).is_empty());
}

/// A GOAT 1 home that cannot be read for another reason than absence is an error: no marker, so
/// the next start tries again (here a home name longer than the system allows).
#[test]
fn an_unreadable_goat1_home_is_retried_later() {
    let f = fixture();
    // The person's home exists, so the lookup reaches the bad name: over-long on Unix
    // (ENAMETOOLONG); on Windows, where a long path is only "not found", a name with a character
    // Win32 forbids (ERROR_INVALID_NAME).
    std::fs::create_dir_all(&f.home).unwrap();
    let bad = if cfg!(windows) {
        "bad<name".to_owned()
    } else {
        "x".repeat(300)
    };
    let homes = vec![f.home.join(bad)];
    assert!(adopt(&f.target, &homes, KEY).is_err());
    assert!(!f.target.join(MARKER).exists());
    goat1_file(
        &f.home,
        ".goat",
        "antigravity-oauth-token",
        "goat1",
        Duration::from_secs(1),
    );
    assert_eq!(adopt(&f.target, &f.homes, KEY).unwrap(), Adoption::Adopted);
}

/// A GOAT 1 "sign-in" that is a link, a folder, empty or too large is not one, and no folder below
/// a GOAT 1 home may be a link: nothing is read from outside the GOAT 1 profile.
#[cfg(unix)]
#[test]
fn links_and_odd_files_in_the_goat1_profiles_are_not_copied() {
    let f = fixture();
    let elsewhere = f.home.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("secret"), "not a sign-in").unwrap();
    let link = goat1_file(
        &f.home,
        ".goat",
        "antigravity-oauth-token",
        "x",
        Duration::from_secs(1),
    );
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(elsewhere.join("secret"), &link).unwrap();
    let big = "x".repeat(MAX_SIGN_IN_BYTES as usize + 1);
    goat1_file(
        &f.home,
        ".goat/desktop",
        "antigravity-oauth-token",
        &big,
        Duration::from_secs(1),
    );
    goat1_file(
        &f.home,
        ".t3",
        "antigravity-oauth-token",
        "",
        Duration::from_secs(1),
    );
    let folder = goat1_file(
        &f.home,
        ".goat/desktop-nightly",
        "acp_token.json",
        "x",
        Duration::from_secs(1),
    );
    std::fs::remove_file(&folder).unwrap();
    std::fs::create_dir(&folder).unwrap();
    // A GOAT 1 home whose userdata is a link to a folder that holds a real-looking profile.
    let redirected = elsewhere
        .join("userdata/providers/antigravity")
        .join(KEY)
        .join("antigravity-acp");
    std::fs::create_dir_all(&redirected).unwrap();
    std::fs::write(redirected.join("antigravity-oauth-token"), "redirected").unwrap();
    std::fs::create_dir_all(f.home.join("linked")).unwrap();
    std::os::unix::fs::symlink(elsewhere.join("userdata"), f.home.join("linked/userdata")).unwrap();
    let mut homes = f.homes.clone();
    homes.push(f.home.join("linked"));

    assert_eq!(
        adopt(&f.target, &homes, KEY).unwrap(),
        Adoption::NoGoat1SignIn
    );
    assert!(sign_in_files(&f.target).is_empty());
}

/// The GOAT 2 profile folder must be the folder GOAT 2 made: a link there is refused, no marker.
#[cfg(unix)]
#[test]
fn a_linked_goat2_profile_folder_is_refused() {
    let f = fixture();
    goat1_file(
        &f.home,
        ".goat",
        "antigravity-oauth-token",
        "goat1",
        Duration::from_secs(1),
    );
    let real = f.home.join("real-acp");
    std::fs::create_dir_all(&real).unwrap();
    let linked = f.target.parent().unwrap().join("linked-acp");
    std::os::unix::fs::symlink(&real, &linked).unwrap();
    assert!(adopt(&linked, &f.homes, KEY).is_err());
    assert!(std::fs::read_dir(&real).unwrap().next().is_none());
}

/// Another instance's GOAT 1 profile is not this instance's sign-in.
#[test]
fn only_the_same_instance_is_adopted() {
    let f = fixture();
    let other = "0".repeat(64);
    let dir = f
        .home
        .join(".goat/userdata/providers/antigravity")
        .join(&other)
        .join("antigravity-acp");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("antigravity-oauth-token"), "other account").unwrap();

    assert_eq!(
        adopt(&f.target, &f.homes, KEY).unwrap(),
        Adoption::NoGoat1SignIn
    );
    assert!(sign_in_files(&f.target).is_empty());
}
