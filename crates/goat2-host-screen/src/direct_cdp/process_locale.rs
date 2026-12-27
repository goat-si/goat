//! The language a headless browser starts with ("--lang" and "--accept-lang"): the one of this computer's
//! user.
//!
//! A host started by a service manager or the desktop often has neither LC_ALL nor LANG, and Chromium
//! then falls back to English, so sites answer in another language than in the person's own browser.

/// The BCP-47 language of the environment (the first of LC_ALL and LANG that names one: C and POSIX do
/// not), else of the operating system.
pub(super) fn browser_language() -> Option<String> {
    language_of(&|key| std::env::var(key).ok(), &os_locale)
}

/// What pages accept: the language, then the same language of any region.
pub(super) fn accept_languages(language: &str) -> String {
    match language.split_once('-') {
        Some((any_region, _)) => format!("{language},{any_region}"),
        None => language.to_owned(),
    }
}

fn language_of(
    env: &dyn Fn(&str) -> Option<String>,
    os: &dyn Fn() -> Option<String>,
) -> Option<String> {
    ["LC_ALL", "LANG"]
        .into_iter()
        .filter_map(env)
        .find_map(|value| bcp47(&value))
        .or_else(|| os().and_then(|value| bcp47(&value)))
}

/// A locale name such as ko_KR.UTF-8 or zh_Hant_TW as a BCP-47 tag. None for C, POSIX and anything that is
/// not a language tag, so nothing else ever reaches the browser's command line.
fn bcp47(raw: &str) -> Option<String> {
    let name = raw.split(['.', '@']).next().unwrap_or_default().trim();
    let mut tag = String::new();
    for (index, part) in name.split(['_', '-']).enumerate() {
        let alphabetic = part.bytes().all(|b| b.is_ascii_alphabetic());
        if index == 0 {
            if !(2..=3).contains(&part.len()) || !alphabetic {
                return None;
            }
            tag.push_str(&part.to_ascii_lowercase());
            continue;
        }
        if !(1..=8).contains(&part.len()) || !part.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        tag.push('-');
        match part.len() {
            2 if alphabetic => tag.push_str(&part.to_ascii_uppercase()),
            4 if alphabetic => {
                tag.push_str(&part[..1].to_ascii_uppercase());
                tag.push_str(&part[1..].to_ascii_lowercase());
            }
            _ => tag.push_str(part),
        }
    }
    (tag.len() <= 35).then_some(tag)
}

/// The system-wide locale a login would get, from the files systemd and Debian keep it in.
#[cfg(not(any(windows, target_os = "macos")))]
fn os_locale() -> Option<String> {
    ["/etc/locale.conf", "/etc/default/locale"]
        .into_iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .find_map(|text| lang_line(&text))
}

/// The LANG value of a locale file.
#[cfg(any(test, not(any(windows, target_os = "macos"))))]
fn lang_line(text: &str) -> Option<String> {
    text.lines()
        .filter_map(|line| line.trim().strip_prefix("LANG="))
        .map(|value| value.trim_matches(['"', '\'']).to_owned())
        .find(|value| !value.is_empty())
}

/// The first of the user's preferred languages.
#[cfg(target_os = "macos")]
fn os_locale() -> Option<String> {
    use std::ffi::{CStr, c_char, c_void};
    const UTF8: u32 = 0x0800_0100;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFLocaleCopyPreferredLanguages() -> *const c_void;
        fn CFArrayGetCount(array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
        fn CFStringGetCString(
            string: *const c_void,
            buffer: *mut c_char,
            size: isize,
            encoding: u32,
        ) -> u8;
        fn CFRelease(object: *const c_void);
    }
    let mut buffer: [c_char; 64] = [0; 64];
    // SAFETY: the array is released once, its CFString only read before that, and the buffer holds the
    // size it is said to.
    let copied = unsafe {
        let languages = CFLocaleCopyPreferredLanguages();
        if languages.is_null() {
            return None;
        }
        let copied = CFArrayGetCount(languages) > 0
            && CFStringGetCString(
                CFArrayGetValueAtIndex(languages, 0),
                buffer.as_mut_ptr(),
                buffer.len() as isize,
                UTF8,
            ) != 0;
        CFRelease(languages);
        copied
    };
    // SAFETY: a copy that succeeded ends with NUL inside the buffer.
    copied.then(|| {
        unsafe { CStr::from_ptr(buffer.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    })
}

/// The user's locale name, as Windows stores it.
#[cfg(windows)]
fn os_locale() -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key, name) = (wide("Control Panel\\International"), wide("LocaleName"));
    // A locale name has at most 85 characters.
    let mut buffer = [0u16; 86];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: both strings end with NUL, and buffer holds the bytes it is said to.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let end = buffer.iter().position(|&unit| unit == 0)?;
    (status == 0).then(|| String::from_utf16_lossy(&buffer[..end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_names_become_language_tags_and_nothing_else_does() {
        for (name, tag) in [
            ("ko_KR.UTF-8", "ko-KR"),
            ("en-US", "en-US"),
            ("de", "de"),
            ("zh_hant_tw", "zh-Hant-TW"),
            ("ca_ES.UTF-8@valencia", "ca-ES"),
            ("es-419", "es-419"),
        ] {
            assert_eq!(bcp47(name).as_deref(), Some(tag), "{name}");
        }
        for name in [
            "",
            "C",
            "C.UTF-8",
            "POSIX",
            "en US",
            "en_",
            "ko --no-sandbox",
            "../ko",
            "한국어",
        ] {
            assert_eq!(bcp47(name), None, "{name}");
        }
    }

    #[test]
    fn the_operating_system_answers_when_the_environment_names_no_language() {
        let with = |vars: &'static [(&str, &str)]| {
            let env = move |key: &str| {
                let found = vars.iter().find(|(name, _)| *name == key);
                found.map(|(_, value)| (*value).to_owned())
            };
            language_of(&env, &|| Some("ko_KR".to_owned()))
        };
        assert_eq!(with(&[]).as_deref(), Some("ko-KR"));
        assert_eq!(with(&[("LANG", "C.UTF-8")]).as_deref(), Some("ko-KR"));
        assert_eq!(with(&[("LANG", "fr_FR.UTF-8")]).as_deref(), Some("fr-FR"));
        let both = &[("LANG", "fr_FR.UTF-8"), ("LC_ALL", "ja_JP.UTF-8")];
        assert_eq!(with(both).as_deref(), Some("ja-JP"));
        // Services often set LC_ALL=C.UTF-8 for stable output: it names no language.
        let neutral = &[("LC_ALL", "C.UTF-8"), ("LANG", "fr_FR.UTF-8")];
        assert_eq!(with(neutral).as_deref(), Some("fr-FR"));
        assert_eq!(language_of(&|_| None, &|| None), None);
    }

    #[test]
    fn a_locale_file_names_its_language() {
        let text = "# system\nLC_TIME=en_GB.UTF-8\nLANG=\"ko_KR.UTF-8\"\n";
        assert_eq!(lang_line(text).as_deref(), Some("ko_KR.UTF-8"));
        assert_eq!(lang_line("LANG=\nLANGUAGE=ko\n"), None);
    }
}
