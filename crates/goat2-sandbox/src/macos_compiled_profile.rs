//! A Vault fence profile that was compiled before it is needed.
//!
//! Compiling the text takes some 25 milliseconds and applying the result far less than one. So a host that starts many short
//! programs lets the launcher compile a profile once ([compile_vault_fence]) and sends the result along with the policy.
//!
//! The launcher still works out the text itself, from the policy and the disk as they are at that moment, and takes the
//! compiled form only when it was made from the very same text. After applying it the launcher also looks whether the
//! hidden places are closed. So a compiled form can make a start faster and never weaker.
//!
//! The functions of the system library behind this are not documented. They are looked up while the launcher runs, and
//! without them it loads the text as always.

#[cfg(any(target_os = "macos", test))]
use sha2::{Digest, Sha256};

/// The largest compiled form that is accepted, with its digest. Real ones have some kilobytes.
pub const MAX_COMPILED_PROFILE_BYTES: usize = 1024 * 1024;
#[cfg(any(target_os = "macos", test))]
const DIGEST_BYTES: usize = 32;

/// What [enter](crate::macos_vault_fence::enter_vault_fence_with) loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileForm {
    Text,
    Compiled,
}

#[cfg(any(target_os = "macos", test))]
fn digest(text: &str) -> [u8; DIGEST_BYTES] {
    Sha256::digest(text.as_bytes()).into()
}

/// The digest of `text` and then `bytecode`, as the host keeps and sends it.
#[cfg(any(target_os = "macos", test))]
fn join(text: &str, bytecode: &[u8]) -> Vec<u8> {
    let mut out = digest(text).to_vec();
    out.extend_from_slice(bytecode);
    out
}

/// The bytecode in `compiled`, when that was made from `text`.
#[cfg(any(target_os = "macos", test))]
fn bytecode_for<'a>(text: &str, compiled: &'a [u8]) -> Option<&'a [u8]> {
    if compiled.len() > MAX_COMPILED_PROFILE_BYTES {
        return None;
    }
    let (made_from, bytecode) = compiled.split_at_checked(DIGEST_BYTES)?;
    (made_from == digest(text) && !bytecode.is_empty()).then_some(bytecode)
}

#[cfg(target_os = "macos")]
pub use system::compile_vault_fence;
#[cfg(target_os = "macos")]
pub(crate) use system::{apply, check_hidden};

#[cfg(target_os = "macos")]
mod system {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::os::unix::fs::OpenOptionsExt;

    use super::{MAX_COMPILED_PROFILE_BYTES, bytecode_for, join};
    use crate::vault_fence::{FencePlan, FenceRefusal, VaultFencePolicy};

    const LIBRARY: &CStr = c"/usr/lib/libsandbox.1.dylib";

    /// A profile as the system library holds it.
    #[repr(C)]
    struct Profile {
        /// The name of a profile of the system, for one that is not given as bytes.
        builtin: *mut c_char,
        data: *mut u8,
        size: usize,
    }

    type Compile =
        unsafe extern "C" fn(*const c_char, *mut c_void, *mut *mut c_char) -> *mut Profile;
    type Apply = unsafe extern "C" fn(*mut Profile, *mut c_void) -> c_int;

    /// Look up a function of [LIBRARY]. The library stays loaded.
    fn function(name: &CStr) -> Option<*mut c_void> {
        // SAFETY: both strings end with a zero byte, and the library is the system's own.
        let found = unsafe {
            let library = libc::dlopen(LIBRARY.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
            if library.is_null() {
                return None;
            }
            libc::dlsym(library, name.as_ptr())
        };
        (!found.is_null()).then_some(found)
    }

    /// Compile the profile of `policy`, for a later start with the same one. This changes nothing for this process.
    ///
    /// Only the launcher calls this, in a process made for it, because the library's structure is not documented. If a later
    /// macOS changes it, that process ends and the host starts everything with the text.
    pub fn compile_vault_fence(policy: &VaultFencePolicy) -> Result<Vec<u8>, FenceRefusal> {
        let plan = policy.plan()?;
        let text = crate::macos_vault_fence::compile_vault_fence_profile(&plan)
            .map_err(|err| FenceRefusal::unsupported(err.to_string()))?;
        compile(&text)
            .map(|bytecode| join(&text, &bytecode))
            .ok_or_else(|| FenceRefusal::unsupported("the profile was not compiled"))
    }

    fn compile(text: &str) -> Option<Vec<u8>> {
        let text = CString::new(text).ok()?;
        let compile = function(c"sandbox_compile_string")?;
        // SAFETY: the function has had this form since it exists. The text ends with a zero byte, there are no parameters, and
        // the error text is left to the end of this short process.
        let profile = unsafe {
            let compile = std::mem::transmute::<*mut c_void, Compile>(compile);
            let mut error: *mut c_char = std::ptr::null_mut();
            compile(text.as_ptr(), std::ptr::null_mut(), &mut error).as_ref()
        }?;
        let is_plausible = profile.builtin.is_null()
            && !profile.data.is_null()
            && (1..MAX_COMPILED_PROFILE_BYTES / 2).contains(&profile.size);
        // SAFETY: the library gave this pointer with this size, and nothing frees it.
        is_plausible
            .then(|| unsafe { std::slice::from_raw_parts(profile.data, profile.size) }.to_vec())
    }

    /// Put this process behind the profile `compiled` when that was made from `text`. False = nothing was put up, and the
    /// caller loads the text.
    pub(crate) fn apply(text: &str, compiled: &[u8]) -> bool {
        let Some(bytecode) = bytecode_for(text, compiled) else {
            return false;
        };
        let Some(apply) = function(c"sandbox_apply") else {
            return false;
        };
        let mut bytecode = bytecode.to_vec();
        let mut profile = Profile {
            builtin: std::ptr::null_mut(),
            data: bytecode.as_mut_ptr(),
            size: bytecode.len(),
        };
        // SAFETY: the function has had this form since it exists. It copies the bytes into the kernel, and both outlive the call.
        unsafe {
            let apply = std::mem::transmute::<*mut c_void, Apply>(apply);
            apply(&mut profile, std::ptr::null_mut()) == 0
        }
    }

    /// Whether the hidden places of `plan` are closed for this process. The digest says which text the bytes should belong
    /// to, and this says that they do hide something.
    pub(crate) fn check_hidden(plan: &FencePlan) -> Result<(), FenceRefusal> {
        let mut is_refused = false;
        for hidden in &plan.hidden {
            // The entry itself when it is a link, and no waiting for the other end of a pipe.
            let opened = std::fs::File::options()
                .read(true)
                .custom_flags(libc::O_SYMLINK | libc::O_NONBLOCK)
                .open(&hidden.path);
            match opened {
                Ok(_) => {
                    return Err(FenceRefusal::unsupported(format!(
                        "{:?} is still open behind the compiled profile",
                        hidden.path
                    )));
                }
                Err(err) => is_refused |= err.raw_os_error() == Some(libc::EPERM),
            }
        }
        if is_refused {
            Ok(())
        } else {
            Err(FenceRefusal::unsupported(
                "nothing shows that the compiled profile hides the data folders",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_form_made_from_the_same_text_counts() {
        let compiled = join("(version 1)", b"bytes");
        assert_eq!(bytecode_for("(version 1)", &compiled), Some(&b"bytes"[..]));
        assert_eq!(bytecode_for("(version 1) ", &compiled), None);
        // Nothing to load, or not even a digest.
        assert_eq!(bytecode_for("(version 1)", &join("(version 1)", b"")), None);
        assert_eq!(
            bytecode_for("(version 1)", &compiled[..DIGEST_BYTES - 1]),
            None
        );
        assert_eq!(bytecode_for("(version 1)", b""), None);
        let large = join("(version 1)", &vec![0; MAX_COMPILED_PROFILE_BYTES]);
        assert_eq!(bytecode_for("(version 1)", &large), None);
    }
}
