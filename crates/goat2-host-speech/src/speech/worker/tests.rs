//! Ports of the retired TypeScript speech helper tests, run against a fake native engine.
use super::pcm::{MAX_REPLY_BYTES, decode_pcm16};
use super::{EngineError, EngineErrorKind, FeedUpdate, LoadedModel, Native, StreamText, Worker};
use base64::Engine as _;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

fn pcm16(samples: &[i16]) -> String {
    let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[derive(Default)]
struct Log {
    loads: Vec<(String, String)>,
    begins: Vec<Option<String>>,
    fed: Vec<usize>,
    runs: Vec<usize>,
    released: bool,
}

/// A scripted engine: every call is recorded in [Log].
struct Fake {
    log: Arc<Mutex<Log>>,
    load_error: Option<String>,
    max_audio_ms: i64,
    text: StreamText,
    changed: bool,
    /// Runs on windows longer than this fail with this kind.
    run_limit: Option<(usize, EngineErrorKind)>,
    loaded: bool,
}

impl Fake {
    fn new(log: Arc<Mutex<Log>>) -> Self {
        Self {
            log,
            load_error: None,
            max_audio_ms: 0,
            text: StreamText {
                full: "hello world".into(),
                committed: "hello".into(),
                tentative: " wor".into(),
            },
            changed: false,
            run_limit: None,
            loaded: false,
        }
    }
}

impl Native for Fake {
    fn version(&mut self) -> Result<String, EngineError> {
        Ok("0.4.1".into())
    }
    fn load(&mut self, path: &str, acceleration: &str) -> Result<LoadedModel, EngineError> {
        self.log
            .lock()
            .unwrap()
            .loads
            .push((path.into(), acceleration.into()));
        if let Some(message) = &self.load_error {
            return Err(EngineError::other(message.clone()));
        }
        self.loaded = true;
        Ok(LoadedModel {
            backend: "cpu".into(),
            supports_streaming: true,
            max_audio_ms: self.max_audio_ms,
        })
    }
    fn begin(&mut self, language: Option<&str>) -> Result<(), EngineError> {
        self.log
            .lock()
            .unwrap()
            .begins
            .push(language.map(str::to_owned));
        Ok(())
    }
    fn feed(&mut self, pcm: &[f32]) -> Result<FeedUpdate, EngineError> {
        let mut log = self.log.lock().unwrap();
        log.fed.push(pcm.len());
        self.changed = !self.changed;
        Ok(FeedUpdate {
            committed_changed: self.changed,
            tentative_changed: false,
            revision: log.fed.len() as i32,
        })
    }
    fn stream_text(&mut self) -> Result<StreamText, EngineError> {
        Ok(self.text.clone())
    }
    fn finish(&mut self) -> Result<String, EngineError> {
        Ok(self.text.full.clone())
    }
    fn run(&mut self, pcm: &[f32], _language: Option<&str>) -> Result<String, EngineError> {
        if let Some((limit, kind)) = self.run_limit
            && pcm.len() > limit
        {
            return Err(EngineError {
                message: "too long".into(),
                kind,
            });
        }
        let mut log = self.log.lock().unwrap();
        log.runs.push(pcm.len());
        Ok(format!("part{}", log.runs.len()))
    }
    fn holds_model(&self) -> bool {
        self.loaded
    }
    fn release(&mut self) {
        self.log.lock().unwrap().released = true;
        self.loaded = false;
    }
}

fn handle(worker: &mut Worker<Fake>, request: Value) -> Value {
    serde_json::from_str(&worker.handle_line(request.to_string().as_bytes())).unwrap()
}

#[test]
fn decodes_16_khz_pcm16_as_is_and_resamples_24_khz_to_16_khz() {
    assert_eq!(
        decode_pcm16(&pcm16(&[16384, -32768]), 16_000).unwrap(),
        vec![0.5, -1.0]
    );
    assert_eq!(
        decode_pcm16(&pcm16(&[0, 16384, 32767, 16384, 0, -16384]), 24_000)
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        decode_pcm16("AA==", 16_000).unwrap_err(),
        "Invalid speech audio length."
    );
    assert_eq!(
        decode_pcm16(&pcm16(&[1]), 96_000).unwrap_err(),
        "Unsupported sample rate."
    );
}

#[test]
fn streams_load_begin_feed_with_a_preview_only_when_the_text_changed_finish() {
    let log = Arc::default();
    let mut worker = Worker::new(Fake::new(Arc::clone(&log)));
    assert_eq!(
        handle(
            &mut worker,
            json!({"id":1,"kind":"load","path":"/m.gguf","acceleration":"auto"})
        ),
        json!({"id":1,"ok":true,"backend":"cpu","supportsStreaming":true})
    );
    assert_eq!(
        log.lock().unwrap().loads,
        vec![("/m.gguf".into(), "auto".into())]
    );
    assert_eq!(
        handle(&mut worker, json!({"id":2,"kind":"begin","language":"en"})),
        json!({"id":2,"ok":true})
    );
    assert_eq!(log.lock().unwrap().begins, vec![Some("en".to_owned())]);
    assert_eq!(
        handle(
            &mut worker,
            json!({"id":3,"kind":"feed","sampleRateHz":16000,"pcm16":pcm16(&[1, 2])})
        ),
        json!({"id":3,"ok":true,"revision":1,"preview":{"committed":"hello","tentative":" wor"}})
    );
    assert_eq!(
        handle(
            &mut worker,
            json!({"id":4,"kind":"feed","sampleRateHz":16000,"pcm16":pcm16(&[1, 2])})
        ),
        json!({"id":4,"ok":true,"revision":2,"preview":null})
    );
    assert_eq!(
        handle(&mut worker, json!({"id":5,"kind":"finish"})),
        json!({"id":5,"ok":true,"text":"hello world"})
    );
    assert_eq!(
        handle(
            &mut worker,
            json!({"id":6,"kind":"feed","sampleRateHz":16000,"pcm16":pcm16(&[1])})
        ),
        json!({"id":6,"ok":false,"error":"No speech stream is running."})
    );
}

#[test]
fn one_shot_transcription_halves_a_window_the_model_refuses_as_too_long() {
    for kind in [
        EngineErrorKind::OutputTruncated,
        EngineErrorKind::InputTooLong,
    ] {
        let log: Arc<Mutex<Log>> = Arc::default();
        let mut fake = Fake::new(Arc::clone(&log));
        fake.run_limit = Some((8000, kind));
        let mut worker = Worker::new(fake);
        handle(
            &mut worker,
            json!({"id":1,"kind":"load","path":"/m.gguf","acceleration":"cpu"}),
        );
        let reply = handle(
            &mut worker,
            json!({"id":2,"kind":"transcribe","sampleRateHz":16000,"pcm16":pcm16(&[100; 16_000]),"language":"en"}),
        );
        assert_eq!(reply, json!({"id":2,"ok":true,"text":"part1 part2"}));
        assert_eq!(log.lock().unwrap().runs, vec![8000, 8000]);
    }
}

#[test]
fn other_engine_failures_are_not_split() {
    let log: Arc<Mutex<Log>> = Arc::default();
    let mut fake = Fake::new(Arc::clone(&log));
    fake.run_limit = Some((8000, EngineErrorKind::Other));
    let mut worker = Worker::new(fake);
    handle(
        &mut worker,
        json!({"id":1,"kind":"load","path":"/m.gguf","acceleration":"cpu"}),
    );
    let reply = handle(
        &mut worker,
        json!({"id":2,"kind":"transcribe","sampleRateHz":16000,"pcm16":pcm16(&[100; 16_000])}),
    );
    assert_eq!(reply, json!({"id":2,"ok":false,"error":"too long"}));
    assert!(log.lock().unwrap().runs.is_empty());
}

#[test]
fn long_audio_is_cut_at_the_quietest_20_ms_in_the_last_quarter_of_each_window() {
    let log: Arc<Mutex<Log>> = Arc::default();
    let mut fake = Fake::new(Arc::clone(&log));
    // 1 s windows (16,000 samples); the quietest 320-sample frame of the last quarter starts at 14,240 (12,000 + 7 x 320).
    fake.max_audio_ms = 2000;
    let mut worker = Worker::new(fake);
    handle(
        &mut worker,
        json!({"id":1,"kind":"load","path":"/m.gguf","acceleration":"cpu"}),
    );
    let mut samples = vec![1000i16; 24_000];
    for sample in &mut samples[14_240..14_560] {
        *sample = 0;
    }
    let reply = handle(
        &mut worker,
        json!({"id":2,"kind":"transcribe","sampleRateHz":16000,"pcm16":pcm16(&samples)}),
    );
    assert_eq!(reply, json!({"id":2,"ok":true,"text":"part1 part2"}));
    assert_eq!(log.lock().unwrap().runs, vec![14_400, 24_000 - 14_400]);
}

#[test]
fn a_load_failure_is_a_reply_never_a_crash_and_requests_need_a_loaded_model() {
    let mut fake = Fake::new(Arc::default());
    fake.load_error = Some("GPU init failed".into());
    let mut worker = Worker::new(fake);
    assert_eq!(
        handle(&mut worker, json!({"id":0,"kind":"probe"})),
        json!({"id":0,"ok":true,"engine":"transcribe-cpp","version":"0.4.1"})
    );
    assert_eq!(
        handle(
            &mut worker,
            json!({"id":1,"kind":"load","path":"/m.gguf","acceleration":"auto"})
        ),
        json!({"id":1,"ok":false,"error":"GPU init failed"})
    );
    assert_eq!(
        handle(&mut worker, json!({"id":2,"kind":"begin"})),
        json!({"id":2,"ok":false,"error":"No speech model is loaded."})
    );
}

#[test]
fn load_validates_its_fields_and_loads_once() {
    let mut worker = Worker::new(Fake::new(Arc::default()));
    assert_eq!(
        handle(
            &mut worker,
            json!({"id":1,"kind":"load","path":"","acceleration":"auto"})
        ),
        json!({"id":1,"ok":false,"error":"A model path is required."})
    );
    assert_eq!(
        handle(
            &mut worker,
            json!({"id":2,"kind":"load","path":"/m.gguf","acceleration":"gpu"})
        ),
        json!({"id":2,"ok":false,"error":"Unknown acceleration."})
    );
    handle(
        &mut worker,
        json!({"id":3,"kind":"load","path":"/m.gguf","acceleration":"auto"}),
    );
    assert_eq!(
        handle(
            &mut worker,
            json!({"id":4,"kind":"load","path":"/m.gguf","acceleration":"auto"})
        ),
        json!({"id":4,"ok":false,"error":"A speech model is already loaded."})
    );
    handle(&mut worker, json!({"id":5,"kind":"begin"}));
    assert_eq!(
        handle(&mut worker, json!({"id":6,"kind":"begin"})),
        json!({"id":6,"ok":false,"error":"A speech stream is already running."})
    );
}

#[test]
fn rejects_malformed_request_lines_with_the_id_when_it_has_one() {
    let mut worker = Worker::new(Fake::new(Arc::default()));
    let reply = |worker: &mut Worker<Fake>, line: &str| -> Value {
        serde_json::from_str(&worker.handle_line(line.as_bytes())).unwrap()
    };
    let invalid = |id: Value| json!({"id":id,"ok":false,"error":"Invalid speech request."});
    assert_eq!(reply(&mut worker, "not json"), invalid(Value::Null));
    assert_eq!(reply(&mut worker, "[1]"), invalid(Value::Null));
    assert_eq!(
        reply(&mut worker, r#"{"id":7,"kind":"explode"}"#),
        invalid(json!(7))
    );
    assert_eq!(
        reply(&mut worker, r#"{"id":1.5,"kind":"probe"}"#),
        invalid(Value::Null)
    );
    assert_eq!(
        reply(&mut worker, r#"{"id":9007199254740992,"kind":"probe"}"#),
        invalid(Value::Null)
    );
    assert_eq!(
        reply(&mut worker, r#"{"id":8,"kind":"finish"}"#),
        json!({"id":8,"ok":false,"error":"No speech stream is running."})
    );
}

#[test]
fn refuses_oversized_audio_before_decoding_it() {
    let log: Arc<Mutex<Log>> = Arc::default();
    let mut worker = Worker::new(Fake::new(Arc::clone(&log)));
    handle(
        &mut worker,
        json!({"id":1,"kind":"load","path":"/m.gguf","acceleration":"auto"}),
    );
    handle(&mut worker, json!({"id":2,"kind":"begin"}));
    // 11 s of 24 kHz audio in one live chunk, 301 s in one transcription.
    let feed = "A".repeat((24_000usize * 2 * 11).div_ceil(3) * 4);
    assert_eq!(
        handle(
            &mut worker,
            json!({"id":3,"kind":"feed","sampleRateHz":24000,"pcm16":feed})
        ),
        json!({"id":3,"ok":false,"error":"Invalid speech chunk length."})
    );
    let one_shot = "A".repeat((8_000usize * 2 * 301).div_ceil(3) * 4);
    assert_eq!(
        handle(
            &mut worker,
            json!({"id":4,"kind":"transcribe","sampleRateHz":8000,"pcm16":one_shot})
        ),
        json!({"id":4,"ok":false,"error":"Invalid speech audio length."})
    );
    let log = log.lock().unwrap();
    assert!(log.fed.is_empty() && log.runs.is_empty());
}

#[test]
fn a_reply_over_the_size_cap_becomes_an_error_reply() {
    assert_eq!(
        super::serialize_reply(&json!({"id":1,"ok":true,"text":"short"})),
        r#"{"id":1,"ok":true,"text":"short"}"#
    );
    let quoted = "\"".repeat(MAX_REPLY_BYTES / 2 + 1);
    assert_eq!(
        super::serialize_reply(
            &json!({"id":2,"ok":true,"preview":{"committed":quoted,"tentative":""}})
        ),
        r#"{"id":2,"ok":false,"error":"Speech response is too large."}"#
    );
}

#[test]
fn the_serve_loop_answers_each_line_and_frees_the_model_at_eof() {
    let log: Arc<Mutex<Log>> = Arc::default();
    let mut worker = Worker::new(Fake::new(Arc::clone(&log)));
    let input = concat!(
        "{\"id\":1,\"kind\":\"load\",\"path\":\"/m.gguf\",\"acceleration\":\"cpu\"}\n",
        "\n",
        "{\"id\":2,\"kind\":\"probe\"}\r\n",
        "{\"id\":3,\"kind\":\"probe\"}"
    );
    let mut out = Vec::new();
    let held = worker.serve(std::io::Cursor::new(input), &mut out).unwrap();
    assert!(
        held,
        "a loaded model is reported so the caller skips exit teardown"
    );
    let lines: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[2]["id"], json!(3));
    assert!(log.lock().unwrap().released);
}

#[test]
fn an_oversized_line_is_refused_without_buffering_it_and_the_next_line_still_runs() {
    let mut worker = Worker::new(Fake::new(Arc::default()));
    let mut input = vec![b'x'; super::MAX_LINE_BYTES + 10];
    input.extend_from_slice(b"\n{\"id\":4,\"kind\":\"probe\"}\n");
    let mut out = Vec::new();
    worker.serve(std::io::Cursor::new(input), &mut out).unwrap();
    let lines: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        lines,
        vec![
            json!({"id":null,"ok":false,"error":"Invalid speech request."}),
            json!({"id":4,"ok":true,"engine":"transcribe-cpp","version":"0.4.1"})
        ]
    );
}

#[test]
fn a_relative_engine_folder_is_made_absolute_before_the_library_loads() {
    let dir =
        super::native::absolute_engine_dir(std::path::Path::new("build/speech-engine-deploy"))
            .unwrap();
    assert!(dir.is_absolute(), "{}", dir.display());
    assert_eq!(
        dir,
        std::env::current_dir()
            .unwrap()
            .join("build/speech-engine-deploy")
    );
    let given = std::env::temp_dir().join("engine");
    assert_eq!(super::native::absolute_engine_dir(&given).unwrap(), given);
}
