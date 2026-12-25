//! Writes packages/bot-face/rig/face-rig.json as the constant tables of src/rig.rs, so neither the file nor a JSON parser
//! reaches the phone library. Whatever the engine could not read fails the build: here for unknown names and lists of the
//! wrong length, in the compiler for a field that is new, missing or of another kind.

use std::path::Path;
use std::{env, fs};

use serde_json::{Map, Value};

const RIG: &str = "../../packages/bot-face/rig/face-rig.json";

/// The order of FaceState and MoveName, which index the tables. The written file checks it.
const STATES: [&str; 8] = [
    "idle",
    "reading",
    "working",
    "connecting",
    "waiting",
    "failed",
    "finished",
    "sleeping",
];
const MOVES: [&str; 13] = [
    "inspect",
    "spin",
    "flip",
    "headbutt",
    "hop",
    "nod",
    "shake",
    "flick",
    "wake",
    "bump",
    "shiver",
    "wakeShiver",
    "wakeLids",
];
/// What GOAT and the member shapes share.
const FACE: [&str; 7] = [
    "eyes",
    "roundScale",
    "ball",
    "mouthLift",
    "rollCentre",
    "groundY",
    "centre",
];

fn main() {
    println!("cargo:rerun-if-changed={RIG}");
    let text = fs::read_to_string(RIG).expect("read face-rig.json");
    let rig = serde_json::from_str(&text).expect("parse face-rig.json");
    let out = env::var_os("OUT_DIR").expect("OUT_DIR");
    let tables = Tables::default().write(&rig);
    fs::write(Path::new(&out).join("rig_tables.rs"), tables).expect("write rig_tables.rs");
}

/// The flat tables. Everything else names a part of them by its start and count.
#[derive(Default)]
struct Tables {
    numbers: Vec<i16>,
    keys: Vec<[i32; 2]>,
    cues: Vec<String>,
    bag: Vec<String>,
}

impl Tables {
    fn write(mut self, rig: &Value) -> String {
        let goat = &rig["goat"];
        let shapes = entries(&rig["member"]["shapes"]);
        let gestures = entries(&rig["gestures"]);
        let gesture_names: Vec<&str> = gestures.keys().map(String::as_str).collect();

        let gestures = list(gestures.values(), |gesture| {
            let cues = self.cues(&gesture["cues"]);
            object("Gesture", gesture, &[("cues", cues)])
        });
        let parts = list(items(&goat["parts"]), |part| {
            let balls = self.numbers(&part["balls"], 5);
            object("Part", part, &[("balls", balls)])
        });
        let members = list(shapes.values(), |shape| {
            let outline = self.numbers(&shape["outline"], 1);
            let none = Value::Object(Map::new());
            let rises = named(or(&shape["rise"], &none), &STATES);
            let rise = list(STATES, |state| {
                literal(or(&rises[state], &Value::from(0.0)))
            });
            let own = [
                ("face", face(shape)),
                ("outline", outline),
                ("rise", rise.text),
            ];
            object("Member", &without(shape, &FACE), &own)
        });
        let sizes = list(items(&rig["sizes"]), |size| {
            let own = [
                ("fps", size["fps"].to_string()),
                ("replace", replacements(&size["replace"])),
            ];
            object("SizeRule", &without(size, &["name"]), &own)
        });
        let taps = list(items(&rig["touch"]["taps"]), |tap| move_name(name(tap)));
        let names = list(shapes.keys(), |name| format!("{name:?}"));

        let own = [
            ("goat", {
                let own = [
                    ("face", face(goat)),
                    ("body_points", goat["bodyPoints"].to_string()),
                    ("fill", goat["fill"].to_string()),
                ];
                object("Goat", &without(&without(goat, &FACE), &["parts"]), &own)
            }),
            ("member_depth", literal(&rig["member"]["depth"])),
            (
                "art",
                list(STATES, |state| {
                    self.art(&named(&rig["art"], &STATES)[state])
                })
                .text,
            ),
            (
                "member_art",
                list(STATES, |state| {
                    match &named(&rig["memberArt"], &STATES)[state] {
                        Value::Null => self.art(&rig["art"][state]),
                        art => self.art(art),
                    }
                })
                .text,
            ),
            (
                "moves",
                list(MOVES, |name| {
                    self.movement(&named(&rig["moves"], &MOVES)[name])
                })
                .text,
            ),
            ("member_moves", replacements(&rig["memberMoves"])),
            (
                "states",
                list(STATES, |state| {
                    self.state(&named(&rig["states"], &STATES)[state], &gesture_names)
                })
                .text,
            ),
            ("blink", {
                let lid = self.track(&rig["blink"]["lid"]);
                object("Blink", &rig["blink"], &[("lid", lid)])
            }),
            ("follow", object("Follow", &rig["follow"], &[])),
            ("ears", object("Ears", &rig["ears"], &[])),
            ("springs", object("Springs", &rig["springs"], &[])),
            ("touch", {
                let own = [
                    ("dizzy", self.cues(&rig["touch"]["dizzy"])),
                    ("dizzy_taps", rig["touch"]["dizzyTaps"].to_string()),
                ];
                object("Touch", &without(&rig["touch"], &["taps"]), &own)
            }),
        ];
        let elsewhere = ["version", "member", "gestures", "sizes"];
        let rig = object("Rig", &without(rig, &elsewhere), &own);

        let order = |kind: &str, names: &[&str]| -> String {
            let check = |(i, name): (usize, &&str)| {
                format!("assert!({kind}::{} as usize == {i});\n", pascal(name))
            };
            names.iter().enumerate().map(check).collect()
        };
        [
            format!(
                "const _: () = {{\n{}{}}};\n",
                order("FaceState", &STATES),
                order("MoveName", &MOVES)
            ),
            format!("pub(crate) static RIG: Rig = {rig};\n"),
            table("SHAPES", "&str", names),
            table("MEMBERS", "Member", members),
            table("PARTS", "Part", parts),
            table("GESTURES", "Gesture", gestures),
            table("SIZES", "SizeRule", sizes),
            table("TAPS", "MoveName", taps),
            table("CUES", "Cue", list(self.cues, |cue| cue)),
            table("BAG", "BagEntry", list(self.bag, |entry| entry)),
            table(
                "KEYS",
                "[i32; 2]",
                list(self.keys, |key| format!("{key:?}")),
            ),
            table("NUMBERS", "i16", list(self.numbers, |n| n.to_string())),
        ]
        .concat()
    }

    /// A list of numbers that the engine reads in groups of this size.
    fn numbers(&mut self, value: &Value, group: usize) -> String {
        let small = |n: i32| i16::try_from(n).expect("outlines and times stay below 32");
        let numbers: Vec<i16> = thousandths(value).into_iter().map(small).collect();
        assert!(
            numbers.len().is_multiple_of(group),
            "a list is not in groups of {group}"
        );
        format!("Numbers({})", span(&mut self.numbers, numbers))
    }

    fn track(&mut self, value: &Value) -> String {
        let flat = thousandths(value);
        let (keys, rest) = flat.as_chunks::<2>();
        assert!(rest.is_empty(), "a track has a value for every time");
        format!("Track({})", span(&mut self.keys, keys.to_vec()))
    }

    fn cues(&mut self, value: &Value) -> String {
        let cue = |cue: &Value| {
            let own = [
                ("yaw", maybe(&cue["yaw"], literal)),
                ("pitch", maybe(&cue["pitch"], literal)),
                ("tilt", maybe(&cue["tilt"], literal)),
                ("round", maybe(&cue["round"], literal)),
                ("home", literal(or(&cue["home"], &Value::Bool(false)))),
                ("play", maybe(&cue["play"], |play| move_name(name(play)))),
                (
                    "after_big",
                    maybe(&cue["afterBig"], |play| move_name(name(play))),
                ),
            ];
            object("Cue", cue, &own)
        };
        let cues = items(value).iter().map(cue).collect();
        format!("Cues({})", span(&mut self.cues, cues))
    }

    fn art(&mut self, art: &Value) -> String {
        let mut eye = |eye: &Value| {
            let points = self.numbers(&eye["points"], 2);
            let round = maybe(&eye["round"], |round| self.numbers(round, 2));
            object("Eye", eye, &[("points", points), ("round", round)])
        };
        let (left, right) = (eye(&art["left"]), eye(&art["right"]));
        let mouth = maybe(&art["mouth"], |mouth| {
            let points = self.numbers(&mouth["points"], 2);
            object("Mouth", mouth, &[("points", points)])
        });
        let own = [("left", left), ("right", right), ("mouth", mouth)];
        object("Art", art, &own)
    }

    fn movement(&mut self, data: &Value) -> String {
        let tracks = ["yaw", "pitch", "roll", "ty", "sq", "zoom", "round", "lid"];
        let mut own: Vec<(&str, String)> = tracks
            .iter()
            .map(|name| (*name, maybe(&data[name], |track| self.track(track))))
            .collect();
        own.push(("gaze", self.cues(or_none(&data["gaze"]))));
        own.push(("blink", self.numbers(or_none(&data["blink"]), 1)));
        own.push(("ear_kick", maybe(&data["earKick"], literal)));
        own.push(("big", literal(or(&data["big"], &Value::Bool(false)))));
        object("Move", data, &own)
    }

    fn state(&mut self, state: &Value, gestures: &[&str]) -> String {
        let entry = |entry: &Value| {
            let entry = name(entry);
            if MOVES.contains(&entry) {
                return format!("BagEntry::Move({})", move_name(entry));
            }
            let gesture = gestures.iter().position(|gesture| *gesture == entry);
            let gesture = gesture.unwrap_or_else(|| panic!("a state draws unknown {entry}"));
            format!("BagEntry::Gesture({gesture})")
        };
        let bag = items(&state["bag"]).iter().map(entry).collect();
        let enter = list(items(&state["enter"]), |cues| self.cues(cues));
        let enter = format!("&{}", enter.text);
        let own = [
            ("pose", object("Pose", &state["pose"], &[])),
            ("bob", maybe(&state["bob"], |bob| object("Bob", bob, &[]))),
            (
                "breath",
                maybe(&state["breath"], |breath| object("Breath", breath, &[])),
            ),
            ("enter", enter),
            ("bag", format!("Bag({})", span(&mut self.bag, bag))),
            ("order", format!("Order::{}", pascal(name(&state["order"])))),
        ];
        object("StateMotion", state, &own)
    }
}

/// Finds the entries in the table, or adds them.
fn span<T: PartialEq>(table: &mut Vec<T>, entries: Vec<T>) -> String {
    let count = entries.len();
    let known = match count {
        0 => Some(0),
        _ => table.windows(count).position(|window| window == entries),
    };
    let start = known.unwrap_or(table.len());
    if known.is_none() {
        table.extend(entries);
    }
    format!("Span {{ start: {start}, count: {count} }}")
}

/// The numbers of a list, lists in it included, in thousandths. That is all the precision the file has, and dividing by
/// 1000 again gives exactly the number a JSON parser reads.
fn thousandths(value: &Value) -> Vec<i32> {
    match value {
        Value::Array(list) => list.iter().flat_map(thousandths).collect(),
        value => {
            let number = value.as_f64().expect("a number");
            let whole = (number * 1000.0).round();
            assert!(whole / 1000.0 == number, "{number} has over three decimals");
            assert!(whole.abs() < f64::from(i32::MAX), "{number} is too large");
            vec![whole as i32]
        }
    }
}

/// A list of Rust expressions and how many there are.
struct List {
    count: usize,
    text: String,
}

fn list<T>(items: impl IntoIterator<Item = T>, write: impl FnMut(T) -> String) -> List {
    let items: Vec<String> = items.into_iter().map(write).collect();
    List {
        count: items.len(),
        text: format!("[{}]", items.join(", ")),
    }
}

fn table(name: &str, kind: &str, List { count, text }: List) -> String {
    format!("pub(crate) static {name}: [{kind}; {count}] = {text};\n")
}

/// A struct with these fields and every other key of the object as it stands.
fn object(kind: &str, value: &Value, own: &[(&str, String)]) -> String {
    let mut fields: Vec<String> = own
        .iter()
        .map(|(name, field)| format!("{name}: {field}"))
        .collect();
    for (key, value) in entries(value) {
        let name = snake(key);
        if !own.iter().any(|(own, _)| *own == name) {
            fields.push(format!("{name}: {}", literal(value)));
        }
    }
    format!("{kind} {{ {} }}", fields.join(", "))
}

fn face(value: &Value) -> String {
    let shared = entries(value)
        .iter()
        .filter(|(key, _)| FACE.contains(&key.as_str()));
    let shared = shared
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let own = [
        ("ball", object("Ball", &value["ball"], &[])),
        (
            "mouth_lift",
            literal(or(&value["mouthLift"], &Value::from(0.0))),
        ),
    ];
    object("Face", &Value::Object(shared), &own)
}

/// For each move the one that takes its place, which is mostly itself.
fn replacements(value: &Value) -> String {
    let instead = named(value, &MOVES);
    list(MOVES, |wanted| match &instead[wanted] {
        Value::Null => move_name(wanted),
        other => move_name(name(other)),
    })
    .text
}

/// The object itself, once all its keys are known names. A misspelled one would be left out without a word.
fn named<'a>(value: &'a Value, names: &[&str]) -> &'a Value {
    for key in entries(value).keys() {
        assert!(names.contains(&key.as_str()), "unknown name {key}");
    }
    value
}

fn literal(value: &Value) -> String {
    match value {
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => format!("{:?}", number.as_f64().expect("a number")),
        Value::Array(items) => list(items, literal).text,
        other => panic!("{other} has no Rust form"),
    }
}

fn maybe(value: &Value, write: impl FnOnce(&Value) -> String) -> String {
    match value {
        Value::Null => "None".to_owned(),
        value => format!("Some({})", write(value)),
    }
}

fn move_name(name: &str) -> String {
    assert!(MOVES.contains(&name), "{name} is not a move");
    format!("MoveName::{}", pascal(name))
}

fn or<'a>(value: &'a Value, missing: &'a Value) -> &'a Value {
    if value.is_null() { missing } else { value }
}

/// For the lists that only some moves have.
fn or_none(value: &Value) -> &Value {
    static NONE: Value = Value::Array(Vec::new());
    or(value, &NONE)
}

fn name(value: &Value) -> &str {
    value.as_str().expect("a name")
}

fn entries(value: &Value) -> &Map<String, Value> {
    value.as_object().expect("an object")
}

fn items(value: &Value) -> &[Value] {
    value.as_array().expect("a list")
}

fn without(value: &Value, keys: &[&str]) -> Value {
    let kept = entries(value)
        .iter()
        .filter(|(key, _)| !keys.contains(&key.as_str()));
    kept.map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn pascal(name: &str) -> String {
    let (first, rest) = name.split_at(1);
    first.to_uppercase() + rest
}

fn snake(key: &str) -> String {
    let mut name = String::new();
    for letter in key.chars() {
        if letter.is_uppercase() {
            name.push('_');
        }
        name.extend(letter.to_lowercase());
    }
    name
}
