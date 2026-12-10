//! The native speech engine: the transcribe.cpp C library (0.4.1) from the bundled `speech-engine` folder,
//! called through its C interface. The calls, structs and checks are the ones the retired Node binding made
//! (contract hash and version check, struct layout check, backend init with the folder as artifact directory,
//! then model, session and stream calls), without a JavaScript runtime in between.
use super::{EngineError, EngineErrorKind, FeedUpdate, LoadedModel, Native, StreamText};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::mem::{align_of, size_of};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

/// The engine version this build speaks to; pre-1.0 needs an exact base-version match.
pub const ENGINE_VERSION: &str = "0.4.1";
/// The C header digest the engine package records in its contract.json.
pub const HEADER_HASH: &str = "f99ad4169374b8f3";
pub const CONTRACT_FILE: &str = "contract.json";
pub const LIBRARY_FILE: &str = if cfg!(target_os = "macos") {
    "libtranscribe.dylib"
} else if cfg!(windows) {
    "transcribe.dll"
} else {
    "libtranscribe.so"
};
const MAX_CONTRACT_BYTES: u64 = 64 * 1024;

const OK: c_int = 0;
const ERR_BACKEND: c_int = 8;
const ERR_INPUT_TOO_LONG: c_int = 17;
const ERR_OUTPUT_TRUNCATED: c_int = 18;
const BACKEND_AUTO: c_int = 0;
const BACKEND_CPU: c_int = 1;
const TASK_TRANSCRIBE: c_int = 0;
const TIMESTAMPS_NONE: c_int = 0;
const MODE_DEFAULT: c_int = 0;
const COMMIT_POLICY_AUTO: c_int = 0;

type Handle = *mut c_void;

#[repr(C)]
struct ModelLoadParams {
    struct_size: u64,
    backend: c_int,
    device: *mut c_void,
    no_mmap: bool,
}

#[repr(C)]
struct SessionParams {
    struct_size: u64,
    n_threads: c_int,
    kv_type: c_int,
    n_ctx: i32,
}

#[repr(C)]
struct RunParams {
    struct_size: u64,
    task: c_int,
    timestamps: c_int,
    pnc: c_int,
    itn: c_int,
    diarize: c_int,
    language: *const c_char,
    target_language: *const c_char,
    keep_special_tags: bool,
    family: *mut c_void,
    spec_k_drafts: i32,
    vocabulary: *mut c_void,
    n_vocabulary: i32,
    prompt: *const c_char,
    prefix: *const c_char,
}

#[repr(C)]
struct Capabilities {
    struct_size: u64,
    native_sample_rate: i32,
    n_languages: c_int,
    languages: *mut c_void,
    max_timestamp_kind: c_int,
    supports_language_detect: bool,
    supports_translate: bool,
    supports_streaming: bool,
    supports_spec_decode: bool,
    max_audio_ms: i64,
    n_translate_target_languages: c_int,
    translate_target_languages: *mut c_void,
}

#[repr(C)]
struct StreamParams {
    struct_size: u64,
    family: *mut c_void,
    commit_policy: c_int,
    stable_prefix_agreement_n: u32,
}

#[repr(C)]
struct StreamUpdate {
    struct_size: u64,
    result_changed: bool,
    is_final: bool,
    revision: i32,
    input_received_ms: i64,
    audio_committed_ms: i64,
    buffered_ms: i64,
    committed_changed: bool,
    tentative_changed: bool,
}

#[repr(C)]
struct RawStreamText {
    struct_size: u64,
    full_text: *const c_char,
    full_text_bytes: u64,
    committed_text: *const c_char,
    committed_text_bytes: u64,
    tentative_text: *const c_char,
    tentative_text_bytes: u64,
    raw_tentative_start_bytes: u64,
}

// The generated layouts of the 0.4.1 header (STRUCT_LAYOUT of the Node binding) on 64-bit targets.
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<ModelLoadParams>() == 32);
    assert!(size_of::<SessionParams>() == 24);
    assert!(size_of::<RunParams>() == 104);
    assert!(size_of::<Capabilities>() == 56);
    assert!(size_of::<StreamParams>() == 24);
    assert!(size_of::<StreamUpdate>() == 48);
    assert!(size_of::<RawStreamText>() == 64);
};

/// The engine's ABI struct ids with this build's size and alignment for each.
const LAYOUTS: [(c_int, usize, usize); 7] = [
    (
        0,
        size_of::<ModelLoadParams>(),
        align_of::<ModelLoadParams>(),
    ),
    (1, size_of::<SessionParams>(), align_of::<SessionParams>()),
    (2, size_of::<RunParams>(), align_of::<RunParams>()),
    (3, size_of::<StreamParams>(), align_of::<StreamParams>()),
    (4, size_of::<Capabilities>(), align_of::<Capabilities>()),
    (9, size_of::<StreamUpdate>(), align_of::<StreamUpdate>()),
    (10, size_of::<RawStreamText>(), align_of::<RawStreamText>()),
];

struct Api {
    version: unsafe extern "C" fn() -> *const c_char,
    status_string: unsafe extern "C" fn(c_int) -> *const c_char,
    abi_struct_size: unsafe extern "C" fn(c_int) -> usize,
    abi_struct_align: unsafe extern "C" fn(c_int) -> usize,
    init_backends: unsafe extern "C" fn(*const c_char) -> c_int,
    init_backends_default: unsafe extern "C" fn() -> c_int,
    device_count: unsafe extern "C" fn() -> c_int,
    model_load_params_init: unsafe extern "C" fn(*mut ModelLoadParams),
    model_load_file:
        unsafe extern "C" fn(*const c_char, *const ModelLoadParams, *mut Handle) -> c_int,
    model_free: unsafe extern "C" fn(Handle),
    model_backend: unsafe extern "C" fn(Handle) -> *const c_char,
    capabilities_init: unsafe extern "C" fn(*mut Capabilities),
    model_get_capabilities: unsafe extern "C" fn(Handle, *mut Capabilities) -> c_int,
    session_params_init: unsafe extern "C" fn(*mut SessionParams),
    session_init: unsafe extern "C" fn(Handle, *const SessionParams, *mut Handle) -> c_int,
    session_free: unsafe extern "C" fn(Handle),
    run_params_init: unsafe extern "C" fn(*mut RunParams),
    run: unsafe extern "C" fn(Handle, *const f32, c_int, *const RunParams) -> c_int,
    full_text: unsafe extern "C" fn(Handle) -> *const c_char,
    stream_params_init: unsafe extern "C" fn(*mut StreamParams),
    stream_update_init: unsafe extern "C" fn(*mut StreamUpdate),
    stream_text_init: unsafe extern "C" fn(*mut RawStreamText),
    stream_begin: unsafe extern "C" fn(Handle, *const RunParams, *const StreamParams) -> c_int,
    stream_feed: unsafe extern "C" fn(Handle, *const f32, c_int, *mut StreamUpdate) -> c_int,
    stream_finalize: unsafe extern "C" fn(Handle, *mut StreamUpdate) -> c_int,
    stream_get_text: unsafe extern "C" fn(Handle, *mut RawStreamText) -> c_int,
    stream_reset: unsafe extern "C" fn(Handle),
}

fn mismatch() -> EngineError {
    EngineError::other("The speech engine does not match this build.".into())
}

/// "0.4.1.post3" -> "0.4.1": the leading dotted-numeric release, as the Node binding compared it.
pub fn base_version(version: &str) -> &str {
    let version = version.trim();
    let end = version
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(version.len());
    version[..end].trim_end_matches('.')
}

/// Checks the engine folder's contract.json against this build (header digest and version).
pub fn check_contract(dir: &Path) -> Result<(), EngineError> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(dir.join(CONTRACT_FILE))
        .and_then(|file| file.take(MAX_CONTRACT_BYTES).read_to_string(&mut text))
        .map_err(|_| EngineError::other("The native speech engine is unavailable.".into()))?;
    let contract: serde_json::Value = serde_json::from_str(&text).map_err(|_| mismatch())?;
    if contract.get("header_hash").and_then(|v| v.as_str()) != Some(HEADER_HASH) {
        return Err(mismatch());
    }
    match contract.get("version").and_then(|v| v.as_str()) {
        Some(version) if base_version(version) != ENGINE_VERSION => Err(mismatch()),
        _ => Ok(()),
    }
}

/// The engine folder as an absolute path. Windows loads the library with LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, which needs a
/// fully qualified path, and the backend init gets the same folder; a relative folder (a release probe, a relative
/// GOAT2_SPEECH_ENGINE_DIR) is resolved against the working folder once, before anything loads.
pub fn absolute_engine_dir(dir: &Path) -> Result<PathBuf, EngineError> {
    std::path::absolute(dir)
        .map_err(|_| EngineError::other("The native speech engine is unavailable.".into()))
}

/// Opens the library so its own dependencies resolve from its folder; the library is never unloaded.
fn open_library(path: &Path) -> Result<&'static libloading::Library, EngineError> {
    #[cfg(windows)]
    let library = {
        use libloading::os::windows::{
            LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, Library,
        };
        // SAFETY: loading runs the engine's initializers; it is the engine this build ships, checked by contract.
        unsafe {
            Library::load_with_flags(
                path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            )
        }
        .map(libloading::Library::from)
    };
    #[cfg(not(windows))]
    // SAFETY: loading runs the engine's initializers; it is the engine this build ships, checked by contract.
    let library = unsafe { libloading::Library::new(path) };
    library
        .map(|library| &*Box::leak(Box::new(library)))
        .map_err(|_| EngineError::other("The native speech engine could not be loaded.".into()))
}

macro_rules! symbols {
    ($library:expr, { $($field:ident: $name:literal),* $(,)? }) => {
        Api { $(
            // SAFETY: the field's type is the C prototype of this symbol in the 0.4.1 header (contract checked), and
            // the library is leaked, so the copied function pointer stays valid for the process.
            $field: *unsafe { $library.get(concat!($name, "\0").as_bytes()) }.map_err(|_| mismatch())?,
        )* }
    };
}

fn bind(dir: &Path) -> Result<&'static Api, EngineError> {
    check_contract(dir)?;
    let library = open_library(&dir.join(LIBRARY_FILE))?;
    let api: Api = symbols!(library, {
        version: "transcribe_version",
        status_string: "transcribe_status_string",
        abi_struct_size: "transcribe_abi_struct_size",
        abi_struct_align: "transcribe_abi_struct_align",
        init_backends: "transcribe_init_backends",
        init_backends_default: "transcribe_init_backends_default",
        device_count: "transcribe_device_count",
        model_load_params_init: "transcribe_model_load_params_init",
        model_load_file: "transcribe_model_load_file",
        model_free: "transcribe_model_free",
        model_backend: "transcribe_model_backend",
        capabilities_init: "transcribe_capabilities_init",
        model_get_capabilities: "transcribe_model_get_capabilities",
        session_params_init: "transcribe_session_params_init",
        session_init: "transcribe_session_init",
        session_free: "transcribe_session_free",
        run_params_init: "transcribe_run_params_init",
        run: "transcribe_run",
        full_text: "transcribe_full_text",
        stream_params_init: "transcribe_stream_params_init",
        stream_update_init: "transcribe_stream_update_init",
        stream_text_init: "transcribe_stream_text_init",
        stream_begin: "transcribe_stream_begin",
        stream_feed: "transcribe_stream_feed",
        stream_finalize: "transcribe_stream_finalize",
        stream_get_text: "transcribe_stream_get_text",
        stream_reset: "transcribe_stream_reset",
    });
    // SAFETY: transcribe_version takes no arguments and returns a static string.
    let version = unsafe { text((api.version)()) };
    if base_version(&version) != ENGINE_VERSION {
        return Err(mismatch());
    }
    for (id, size, align) in LAYOUTS {
        // SAFETY: both take a struct id and only return numbers.
        let (native_size, native_align) =
            unsafe { ((api.abi_struct_size)(id), (api.abi_struct_align)(id)) };
        if native_size != size || native_align != align {
            return Err(mismatch());
        }
    }
    Ok(Box::leak(Box::new(api)))
}

/// Copies a C string the engine owns; null is "".
///
/// # Safety
/// `ptr` is null or a NUL-terminated string valid for this call.
unsafe fn text(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    // SAFETY: the caller's contract.
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

fn c_string(value: &str) -> Result<CString, EngineError> {
    CString::new(value)
        .map_err(|_| EngineError::other("A speech argument contains a NUL character.".into()))
}

pub struct NativeEngine {
    dir: PathBuf,
    api: Option<&'static Api>,
    backends_ready: bool,
    model: Handle,
    stream_session: Handle,
}

impl NativeEngine {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            api: None,
            backends_ready: false,
            model: null_mut(),
            stream_session: null_mut(),
        }
    }

    fn api(&mut self) -> Result<&'static Api, EngineError> {
        if let Some(api) = self.api {
            return Ok(api);
        }
        self.dir = absolute_engine_dir(&self.dir)?;
        let api = bind(&self.dir)?;
        self.api = Some(api);
        Ok(api)
    }

    fn check(api: &Api, status: c_int, context: &str) -> Result<(), EngineError> {
        if status == OK {
            return Ok(());
        }
        // SAFETY: transcribe_status_string returns a static string for any status.
        let message = unsafe { text((api.status_string)(status)) };
        Err(EngineError {
            message: format!("{context}: {message} (status {status})"),
            kind: match status {
                ERR_INPUT_TOO_LONG => EngineErrorKind::InputTooLong,
                ERR_OUTPUT_TRUNCATED => EngineErrorKind::OutputTruncated,
                _ => EngineErrorKind::Other,
            },
        })
    }

    /// Backend init as the Node binding did it: the engine folder first, the built-in default next, and at
    /// least one compute device after either.
    fn init_backends(&mut self, api: &Api) -> Result<(), EngineError> {
        if self.backends_ready {
            return Ok(());
        }
        let dir = c_string(&self.dir.to_string_lossy())?;
        // SAFETY: a NUL-terminated folder path the call only reads; the others take no arguments.
        let mut status = unsafe { (api.init_backends)(dir.as_ptr()) };
        if status != OK {
            // SAFETY: as above.
            status = unsafe { (api.init_backends_default)() };
        }
        // SAFETY: as above.
        if status == OK && unsafe { (api.device_count)() } <= 0 {
            status = ERR_BACKEND;
        }
        Self::check(api, status, "starting the speech compute backends")?;
        self.backends_ready = true;
        Ok(())
    }

    fn open_session(&self, api: &Api) -> Result<Handle, EngineError> {
        // SAFETY: the init fills every field of a struct this build sized to the engine's layout (checked).
        let mut params: SessionParams = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        unsafe { (api.session_params_init)(&mut params) };
        let mut session = null_mut();
        // SAFETY: a live model, initialized params and an out pointer the call fills.
        let status = unsafe { (api.session_init)(self.model, &params, &mut session) };
        Self::check(api, status, "opening session")?;
        if session.is_null() {
            return Err(EngineError::other(
                "session init returned a null handle".into(),
            ));
        }
        Ok(session)
    }

    /// Run parameters: transcription with no timestamps and default modes, in the given language.
    fn run_params(api: &Api, language: Option<&CString>) -> RunParams {
        // SAFETY: the init fills every field of a struct this build sized to the engine's layout (checked).
        let mut params: RunParams = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        unsafe { (api.run_params_init)(&mut params) };
        params.task = TASK_TRANSCRIBE;
        params.timestamps = TIMESTAMPS_NONE;
        params.pnc = MODE_DEFAULT;
        params.itn = MODE_DEFAULT;
        params.diarize = MODE_DEFAULT;
        if let Some(language) = language {
            params.language = language.as_ptr();
        }
        params
    }

    fn samples(pcm: &[f32]) -> Result<c_int, EngineError> {
        c_int::try_from(pcm.len())
            .map_err(|_| EngineError::other("Invalid speech audio length.".into()))
    }

    fn stream(&self) -> Result<Handle, EngineError> {
        if self.stream_session.is_null() {
            return Err(EngineError::other("No speech stream is running.".into()));
        }
        Ok(self.stream_session)
    }
}

impl Native for NativeEngine {
    fn version(&mut self) -> Result<String, EngineError> {
        let api = self.api()?;
        // SAFETY: transcribe_version takes no arguments and returns a static string.
        Ok(unsafe { text((api.version)()) })
    }

    fn load(&mut self, path: &str, acceleration: &str) -> Result<LoadedModel, EngineError> {
        if !self.model.is_null() {
            return Err(EngineError::other(
                "A speech model is already loaded.".into(),
            ));
        }
        if acceleration == "cpu" && self.api.is_none() {
            // GOAT 1 native.ts:214: a CPU load must not even initialize the GPU backends.
            // SAFETY: the engine library is not loaded yet, so no thread of its own exists, and this worker thread
            // is the only one running (the main thread waits for it).
            unsafe { std::env::set_var("TRANSCRIBE_BACKENDS", "cpu") };
        }
        let api = self.api()?;
        self.init_backends(api)?;
        let path = c_string(path)?;
        // SAFETY: the init fills every field of a struct this build sized to the engine's layout (checked).
        let mut params: ModelLoadParams = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        unsafe { (api.model_load_params_init)(&mut params) };
        params.backend = if acceleration == "cpu" {
            BACKEND_CPU
        } else {
            BACKEND_AUTO
        };
        let mut model = null_mut();
        // SAFETY: a NUL-terminated path and initialized params the call reads, and an out pointer it fills.
        let status = unsafe { (api.model_load_file)(path.as_ptr(), &params, &mut model) };
        Self::check(api, status, "loading model")?;
        if model.is_null() {
            return Err(EngineError::other(
                "model load returned a null handle".into(),
            ));
        }
        self.model = model;
        // SAFETY: a live model; the returned string is owned by it.
        let backend = unsafe { text((api.model_backend)(model)) };
        // SAFETY: the init fills every field of a struct this build sized to the engine's layout (checked).
        let mut capabilities: Capabilities = unsafe { std::mem::zeroed() };
        // SAFETY: as above, then a live model and the initialized struct the call fills.
        let status = unsafe {
            (api.capabilities_init)(&mut capabilities);
            (api.model_get_capabilities)(model, &mut capabilities)
        };
        Self::check(api, status, "reading capabilities")?;
        Ok(LoadedModel {
            backend,
            supports_streaming: capabilities.supports_streaming,
            max_audio_ms: capabilities.max_audio_ms,
        })
    }

    fn begin(&mut self, language: Option<&str>) -> Result<(), EngineError> {
        let api = self.api()?;
        if self.model.is_null() {
            return Err(EngineError::other("No speech model is loaded.".into()));
        }
        if !self.stream_session.is_null() {
            return Err(EngineError::other(
                "A speech stream is already running.".into(),
            ));
        }
        let language = language.map(c_string).transpose()?;
        let session = self.open_session(api)?;
        let mut run = Self::run_params(api, language.as_ref());
        run.spec_k_drafts = -1;
        // SAFETY: the init fills every field of a struct this build sized to the engine's layout (checked).
        let mut stream: StreamParams = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        unsafe { (api.stream_params_init)(&mut stream) };
        stream.commit_policy = COMMIT_POLICY_AUTO;
        // SAFETY: a live session and params whose strings outlive the call (begin copies them).
        let status = unsafe { (api.stream_begin)(session, &run, &stream) };
        if let Err(error) = Self::check(api, status, "transcribe_stream_begin") {
            // SAFETY: the session was opened above and nothing else holds it.
            unsafe { (api.session_free)(session) };
            return Err(error);
        }
        self.stream_session = session;
        Ok(())
    }

    fn feed(&mut self, pcm: &[f32]) -> Result<FeedUpdate, EngineError> {
        let api = self.api()?;
        let session = self.stream()?;
        let count = Self::samples(pcm)?;
        // SAFETY: the init fills every field of a struct this build sized to the engine's layout (checked).
        let mut update: StreamUpdate = unsafe { std::mem::zeroed() };
        // SAFETY: as above, then a live streaming session, count samples the call reads, and the update it fills.
        let status = unsafe {
            (api.stream_update_init)(&mut update);
            (api.stream_feed)(session, pcm.as_ptr(), count, &mut update)
        };
        Self::check(api, status, "transcribe_stream_feed")?;
        Ok(FeedUpdate {
            committed_changed: update.committed_changed,
            tentative_changed: update.tentative_changed,
            revision: update.revision,
        })
    }

    fn stream_text(&mut self) -> Result<StreamText, EngineError> {
        let api = self.api()?;
        let session = self.stream()?;
        // SAFETY: the init fills every field of a struct this build sized to the engine's layout (checked).
        let mut raw: RawStreamText = unsafe { std::mem::zeroed() };
        // SAFETY: as above, then a live streaming session and the struct the call fills.
        let status = unsafe {
            (api.stream_text_init)(&mut raw);
            (api.stream_get_text)(session, &mut raw)
        };
        Self::check(api, status, "transcribe_stream_get_text")?;
        // SAFETY: the strings belong to the session, which stays alive while they are copied.
        Ok(unsafe {
            StreamText {
                full: text(raw.full_text),
                committed: text(raw.committed_text),
                tentative: text(raw.tentative_text),
            }
        })
    }

    fn finish(&mut self) -> Result<String, EngineError> {
        let api = self.api()?;
        let session = self.stream()?;
        // SAFETY: the init fills every field of a struct this build sized to the engine's layout (checked).
        let mut update: StreamUpdate = unsafe { std::mem::zeroed() };
        // SAFETY: as above, then a live streaming session and the update the call fills.
        let status = unsafe {
            (api.stream_update_init)(&mut update);
            (api.stream_finalize)(session, &mut update)
        };
        Self::check(api, status, "transcribe_stream_finalize")?;
        let full = self.stream_text()?.full;
        // SAFETY: the stream session is ours; it is reset and freed once and then forgotten.
        unsafe {
            (api.stream_reset)(session);
            (api.session_free)(session);
        }
        self.stream_session = null_mut();
        Ok(full)
    }

    fn run(&mut self, pcm: &[f32], language: Option<&str>) -> Result<String, EngineError> {
        let api = self.api()?;
        if self.model.is_null() {
            return Err(EngineError::other("No speech model is loaded.".into()));
        }
        let count = Self::samples(pcm)?;
        let language = language.map(c_string).transpose()?;
        let session = self.open_session(api)?;
        let params = Self::run_params(api, language.as_ref());
        // SAFETY: a live session, count samples and params whose strings outlive the call.
        let status = unsafe { (api.run)(session, pcm.as_ptr(), count, &params) };
        let result = Self::check(api, status, "transcribe_run")
            // SAFETY: the session ran successfully; its text is copied before it is freed.
            .map(|()| unsafe { text((api.full_text)(session)) });
        // SAFETY: the session was opened above and nothing else holds it.
        unsafe { (api.session_free)(session) };
        result
    }

    fn holds_model(&self) -> bool {
        !self.model.is_null()
    }

    fn release(&mut self) {
        let Some(api) = self.api else { return };
        // SAFETY: each handle is ours, freed once, then forgotten; the stream session goes before its model.
        unsafe {
            if !self.stream_session.is_null() {
                (api.stream_reset)(self.stream_session);
                (api.session_free)(self.stream_session);
                self.stream_session = null_mut();
            }
            if !self.model.is_null() {
                (api.model_free)(self.model);
                self.model = null_mut();
            }
        }
    }
}

impl Drop for NativeEngine {
    fn drop(&mut self) {
        self.release();
    }
}
