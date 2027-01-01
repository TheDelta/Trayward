//! The options an extension's file offers: switches and choices, shown on the Custom extensions
//! page. What the user picks goes into a file beside it, `<id>.options`, which the program reads
//! when it likes: Trayward still starts nothing and tells it nothing. The program only names what
//! can be picked, and a pick is one of those, so the file never holds anything else. Its ending
//! isn't `.json`: it's no extension.

use super::{MAX_BYTES, MAX_NAME, MAX_TEXT, Snapshot, VERSION, clean, valid_id};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// Most options of an extension: what the settings' page has room for.
pub const MAX_OPTIONS: usize = 6;
/// Most values to choose from in one of them.
pub const MAX_CHOICES: usize = 8;

/// One of the values of a choice: what the program calls it, and what the settings say.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub value: String,
    pub label: String,
}

/// What an option is, and how it stands: as picked, else as the file has it by default.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    Switch(bool),
    Choice { choices: Vec<Choice>, value: String },
}

/// An option of an extension.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Setting {
    pub id: String,
    pub label: String,
    pub description: String,
    pub kind: Kind,
}

/// What the user picks for an option.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    On(bool),
    Value(String),
}

impl Setting {
    /// Takes a pick, if it's one this option offers.
    pub fn pick(&mut self, pick: &Pick) -> bool {
        match (&mut self.kind, pick) {
            (Kind::Switch(on), Pick::On(new)) => *on = *new,
            (Kind::Choice { choices, value }, Pick::Value(new)) if choices.iter().any(|c| c.value == *new) => {
                value.clone_from(new);
            }
            _ => return false,
        }
        true
    }
}

/// The options in an extension's file. One of a type this version doesn't know is left out.
pub(super) fn parse(v: &Json) -> Result<Vec<Setting>, String> {
    if v.is_null() {
        return Ok(Vec::new());
    }
    let list = v.as_array().ok_or("\"options\" isn't a list")?;
    if list.len() > MAX_OPTIONS {
        return Err(format!("{} options; at most {MAX_OPTIONS}", list.len()));
    }
    let mut out: Vec<Setting> = Vec::new();
    for (i, o) in list.iter().enumerate() {
        let wrong = |what: &str| format!("\"options\" {}: {what}", i + 1);
        // One of a later version first: what else is in it follows that version's rules.
        let kind = o["type"].as_str().ok_or_else(|| wrong("no \"type\" (switch or choice)"))?;
        if !matches!(kind, "switch" | "choice") {
            continue;
        }
        let id = o["id"].as_str().filter(|id| valid_id(id));
        let id = id.ok_or_else(|| wrong("\"id\" must be lower-case letters, digits or hyphens"))?;
        if out.iter().any(|known| known.id == id) {
            return Err(wrong("its \"id\" is there twice"));
        }
        let label = clean(o["label"].as_str().unwrap_or_default(), MAX_NAME);
        if label.is_empty() {
            return Err(wrong("no \"label\""));
        }
        let kind = if kind == "switch" {
            Kind::Switch(o["default"].as_bool().ok_or_else(|| wrong("\"default\" must be true or false"))?)
        } else {
            choice(o).map_err(|e| wrong(&e))?
        };
        let description = clean(o["description"].as_str().unwrap_or_default(), MAX_TEXT);
        out.push(Setting { id: id.to_string(), label, description, kind });
    }
    Ok(out)
}

fn choice(o: &Json) -> Result<Kind, String> {
    let list = o["choices"].as_array().filter(|l| (2..=MAX_CHOICES).contains(&l.len()));
    let list = list.ok_or_else(|| format!("\"choices\" must be a list of 2 to {MAX_CHOICES}"))?;
    let mut choices: Vec<Choice> = Vec::new();
    for c in list {
        let value = c["value"].as_str().filter(|v| valid_id(v));
        let value = value.ok_or("each \"value\" must be lower-case letters, digits or hyphens")?;
        if choices.iter().any(|known| known.value == value) {
            return Err(format!("the value \"{value}\" is there twice"));
        }
        let label = clean(c["label"].as_str().unwrap_or(value), MAX_NAME);
        choices.push(Choice { value: value.to_string(), label });
    }
    let default = o["default"].as_str().filter(|d| choices.iter().any(|c| c.value == *d));
    let value = default.ok_or("\"default\" must be one of its values")?.to_string();
    Ok(Kind::Choice { choices, value })
}

/// Where the picks for the extension `id` are, in the extensions' folder `dir`.
pub fn path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.options"))
}

/// What an extension's options file says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Stored {
    /// Whether the program was told that the extension is switched on (none: nothing was written
    /// yet, or nothing that can be used).
    pub on: Option<bool>,
    /// It has the options as they stand: no value, and no option, that isn't offered any more.
    pub current: bool,
    /// It's there, as Trayward writes it.
    pub there: bool,
}

/// Takes over what was picked before, as far as it's still offered.
/// A file that is there and can't be read now (another program holds it) is an error: what's
/// picked in it isn't known, so nothing may be written over it.
pub(super) fn load(path: &Path, options: &mut [Setting]) -> std::io::Result<Stored> {
    // A file, not a link elsewhere.
    let bytes = std::fs::symlink_metadata(path)
        .and_then(|m| if m.is_file() && m.len() <= MAX_BYTES { std::fs::read(path).map(Some) } else { Ok(None) });
    match bytes {
        Ok(bytes) => {
            let text = bytes.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            let file = serde_json::from_str::<Json>(&text).unwrap_or_default();
            let on = take(&file, options);
            Ok(Stored {
                on,
                current: file["options"] == Json::Object(picks(options)),
                there: file["options"].is_object(),
            })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Stored::default()),
        Err(e) => Err(e),
    }
}

/// Takes the picks in the `file` into `options`, those they offer; and its `on`.
pub(crate) fn take(file: &Json, options: &mut [Setting]) -> Option<bool> {
    for option in options {
        let pick = match &file["options"][option.id.as_str()] {
            Json::Bool(on) => Pick::On(*on),
            Json::String(value) => Pick::Value(value.clone()),
            _ => continue,
        };
        option.pick(&pick);
    }
    file["on"].as_bool()
}

/// Every option as it stands, as the file has them.
fn picks(options: &[Setting]) -> Map<String, Json> {
    let value = |o: &Setting| match &o.kind {
        Kind::Switch(on) => json!(on),
        Kind::Choice { value, .. } => json!(value),
    };
    options.iter().map(|o| (o.id.clone(), value(o))).collect()
}

/// The file for the program: whether its extension is switched on, and every option as it stands.
fn text(id: &str, options: &[Setting], on: bool) -> String {
    let file = json!({ "version": VERSION, "id": id, "on": on, "options": picks(options) });
    format!("{file:#}\n")
}

/// Writes the picks: whole to a temporary name, then renamed over the old file.
pub fn save(dir: &Path, id: &str, options: &[Setting], on: bool) -> Result<(), String> {
    if !valid_id(id) {
        return Err(format!("not an id: {id}"));
    }
    let path = path(dir, id);
    write(&path, &text(id, options, on)).map_err(|e| crate::i18n::f("Can't write {0}: {1}", &[&path.display(), &e]))
}

fn write(path: &Path, text: &str) -> std::io::Result<()> {
    crate::os::replace_file(path, &path.with_extension("options-tmp"), text.as_bytes())
}

/// What's still to be written into an extension's file.
struct Change {
    id: String,
    /// The options it offers, as they stand here.
    options: Vec<Setting>,
    /// What the user picked since.
    picks: Vec<(String, Pick)>,
    /// Whether it's switched on, if that's to be told.
    on: Option<bool>,
}

/// Files still to be written, with what changes in each.
static WAITING: Mutex<BTreeMap<PathBuf, Change>> = Mutex::new(BTreeMap::new());
/// Held while writing, so two threads don't write one file at once.
static WRITING: Mutex<()> = Mutex::new(());
/// A file couldn't be written: the reader says anew how things stand ([`take_failed`]).
static FAILED: AtomicBool = AtomicBool::new(false);

/// Whether a change couldn't be written since the last call.
pub(super) fn take_failed() -> bool {
    FAILED.swap(false, Ordering::Relaxed)
}

/// Makes a change in the file on a thread, for a window's own: what's picked in it stays, but for
/// what changes (on Linux the settings window writes it too).
fn save_soon(path: PathBuf, new: Change) {
    if let Ok(mut waiting) = WAITING.lock() {
        if let Some(change) = waiting.get_mut(&path) {
            change.options = new.options;
            change.picks.extend(new.picks);
            change.on = new.on.or(change.on);
        } else {
            waiting.insert(path, new);
        }
    }
    std::thread::spawn(|| {
        let Ok(_writing) = WRITING.lock() else { return };
        let files = WAITING.lock().map(|mut w| std::mem::take(&mut *w)).unwrap_or_default();
        for (path, change) in files {
            let made = make(&path, change);
            if made.is_err() {
                FAILED.store(true, Ordering::Relaxed);
            }
            // The kind only: the error's own text could hold the path.
            let why = made.err().map(|e| format!("what's picked couldn't be saved: {}", e.kind()));
            crate::log::state("extension options", why.as_deref());
        }
    });
}

/// Writes `change` into the file at `path`, over what it has.
fn make(path: &Path, change: Change) -> std::io::Result<()> {
    let Change { id, mut options, picks, on } = change;
    let told = load(path, &mut options)?.on;
    for (option, pick) in picks {
        if let Some(o) = options.iter_mut().find(|o| o.id == option) {
            o.pick(&pick);
        }
    }
    write(path, &text(&id, &options, on.or(told).unwrap_or(false)))
}

impl Snapshot {
    /// Tells the programs which of their extensions are switched on (`on` and `ids`, as for
    /// [`Snapshot::shown`]), where that changed or they weren't told yet: one that's off needs no
    /// work done for it. Only those that offer options have such a file; one that offers none any
    /// more keeps it, without its old picks.
    pub fn tell(&mut self, on: bool, ids: &[String]) {
        let Some(dir) = self.dir.clone() else { return };
        for e in
            self.files.iter_mut().filter_map(|f| f.read.as_mut().ok()).filter(|e| !e.options.is_empty() || e.has_file)
        {
            let now = on && ids.contains(&e.id);
            if e.told != Some(now) {
                e.told = Some(now);
                e.has_file = true;
                let change = Change { id: e.id.clone(), options: e.options.clone(), picks: Vec::new(), on: Some(now) };
                save_soon(path(&dir, &e.id), change);
            }
        }
    }

    /// Takes the user's pick for an extension's option, and writes it for the program.
    pub fn pick(&mut self, id: &str, option: &str, pick: &Pick) {
        let Some(dir) = self.dir.clone() else { return };
        let Some(e) = self.files.iter_mut().filter_map(|f| f.read.as_mut().ok()).find(|e| e.id == id) else { return };
        if e.options.iter_mut().any(|o| o.id == option && o.pick(pick)) {
            let picks = vec![(option.to_string(), pick.clone())];
            let change = Change { id: e.id.clone(), options: e.options.clone(), picks, on: e.told };
            save_soon(path(&dir, &e.id), change);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::{self, File};

    const FILE: &str = r#"{"version":1,"id":"ci","label":"CI","options":[
        {"id":"runners","label":"Runners","description":"Whose","type":"choice","default":"auto",
         "choices":[{"value":"auto","label":"Automatic"},{"value":"none"}]},
        {"id":"quiet","label":"Quiet","type":"switch","default":false},
        {"type":"slider","id":"Any Name"}]}"#;

    fn options(list: &str) -> Result<Vec<Setting>, String> {
        extensions::parse(&format!(r#"{{"version":1,"id":"a","label":"A","options":{list}}}"#), 0).map(|e| e.options)
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trayward-options-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The picks as the program reads them, once they're written.
    fn written(dir: &Path, id: &str, want: &Json) {
        let read = || serde_json::from_str::<Json>(&std::fs::read_to_string(path(dir, id)).unwrap_or_default());
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while read().ok().as_ref() != Some(want) {
            assert!(std::time::Instant::now() < end, "{:?}", read());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn reads_what_a_file_offers() {
        let list = extensions::parse(FILE, 0).unwrap().options;
        assert_eq!(list.len(), 2, "a type of a later version is left out");
        let Kind::Choice { choices, value } = &list[0].kind else { panic!("{list:?}") };
        assert_eq!(
            (value.as_str(), choices[0].label.as_str(), choices[1].label.as_str()),
            ("auto", "Automatic", "none")
        );
        assert_eq!((list[0].description.as_str(), &list[1].kind), ("Whose", &Kind::Switch(false)));
        assert_eq!(options("null"), Ok(Vec::new()));
    }

    #[test]
    fn says_what_is_wrong_with_an_option() {
        let bad = |list: &str| options(list).unwrap_err();
        let switch = r#"{"id":"a","label":"A","type":"switch","default":true}"#;
        assert!(bad("5").contains("isn't a list"));
        assert!(bad(&format!("[{}]", [switch; 7].join(","))).contains("at most 6"));
        assert!(bad(&format!("[{switch},{switch}]")).contains("options\" 2: its \"id\" is there twice"));
        assert!(bad(r#"[{"id":"../a","label":"A","type":"switch","default":true}]"#).contains("id"));
        assert!(bad(r#"[{"id":"a","type":"switch","default":true}]"#).contains("label"));
        assert!(bad(r#"[{"id":"a","label":"A"}]"#).contains("type"));
        assert!(bad(r#"[{"id":"a","label":"A","type":"switch"}]"#).contains("true or false"));
        let choice = |rest: &str| bad(&format!(r#"[{{"id":"a","label":"A","type":"choice",{rest}}}]"#));
        assert!(choice(r#""default":"x""#).contains("2 to 8"));
        assert!(choice(r#""choices":[{"value":"x"}],"default":"x""#).contains("2 to 8"));
        assert!(choice(r#""choices":[{"value":"x"},{"value":"x"}],"default":"x""#).contains("twice"));
        assert!(choice(r#""choices":[{"value":"x"},{"value":"Y y"}],"default":"x""#).contains("lower-case"));
        assert!(choice(r#""choices":[{"value":"x"},{"value":"y"}],"default":"z""#).contains("one of its values"));
    }

    #[test]
    fn a_pick_is_one_the_option_offers() {
        let mut list = extensions::parse(FILE, 0).unwrap().options;
        assert!(list[0].pick(&Pick::Value("none".into())) && list[1].pick(&Pick::On(true)));
        assert!(!list[0].pick(&Pick::Value("rm -rf".into())) && !list[0].pick(&Pick::On(true)));
        assert!(!list[1].pick(&Pick::Value("none".into())));
        assert!(matches!(&list[0].kind, Kind::Choice { value, .. } if value == "none"));
        assert_eq!(list[1].kind, Kind::Switch(true));
    }

    #[test]
    fn picks_are_written_for_the_program_and_read_again() {
        let dir = folder("picks");
        std::fs::write(dir.join("ci.json"), FILE).unwrap();
        std::fs::write(dir.join("plain.json"), r#"{"version":1,"id":"plain","label":"Plain"}"#).unwrap();
        let read = || extensions::read(&dir, &mut std::collections::HashMap::new());
        let mut snap = read();
        // Told once that it's off (a new one is), then that it's on.
        snap.tell(true, &[]);
        written(&dir, "ci", &json!({"version":1,"id":"ci","on":false,"options":{"runners":"auto","quiet":false}}));
        snap.tell(true, &["ci".into()]);
        snap.pick("ci", "runners", &Pick::Value("none".into()));
        snap.pick("ci", "quiet", &Pick::On(true));
        snap.pick("ci", "gone", &Pick::On(true));
        snap.pick("gone", "quiet", &Pick::On(true));
        written(&dir, "ci", &json!({"version":1,"id":"ci","on":true,"options":{"runners":"none","quiet":true}}));
        assert!(!path(&dir, "plain").exists(), "without options there's nothing to tell");
        // Read again, it's as picked; the picks' file isn't taken for an extension.
        let again = read();
        assert_eq!(again, snap);
        assert_eq!(again.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["ci.json", "plain.json"]);
        // What's no longer offered, or damaged, is as if never picked.
        std::fs::write(path(&dir, "ci"), r#"{"options":{"runners":"all","quiet":"yes"}}"#).unwrap();
        let default = extensions::parse(FILE, 0).unwrap().options;
        let options = |snap: &Snapshot| snap.extensions().next().unwrap().options.clone();
        assert_eq!(options(&read()), default);
        std::fs::write(path(&dir, "ci"), "{").unwrap();
        assert_eq!((options(&read()), read().extensions().next().unwrap().told), (default, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_only_where_an_id_leads() {
        let dir = folder("ids");
        assert!(save(&dir, "../ci", &[], true).is_err());
        assert!(save(&dir.join("gone"), "ci", &[], true).unwrap_err().contains("ci.options"));
        save(&dir, "ci", &[], true).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temporary file is left");
        // Without a folder (switched off) nothing is told or picked.
        let mut none = Snapshot {
            files: vec![File { name: "a".into(), read: extensions::parse(FILE, 0) }],
            ..Snapshot::default()
        };
        none.tell(true, &["ci".into()]);
        none.pick("ci", "quiet", &Pick::On(true));
        assert_eq!(none.extensions().next().unwrap().told, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A pick that isn't offered any more goes from the program's file too, and doesn't come back.
    #[test]
    fn picks_no_longer_offered_are_written_out() {
        let dir = folder("stale");
        let listed = |file: &str| {
            std::fs::write(dir.join("ci.json"), file).unwrap();
            let mut snap = extensions::read(&dir, &mut std::collections::HashMap::new());
            snap.tell(true, &["ci".into()]);
            snap.extensions().next().unwrap().options.clone()
        };
        let gone = r#"{"version":1,"id":"ci","on":true,"options":{"runners":"gone","quiet":true,"old":true}}"#;
        std::fs::write(path(&dir, "ci"), gone).unwrap();
        assert!(matches!(&listed(FILE)[0].kind, Kind::Choice { value, .. } if value == "auto"));
        written(&dir, "ci", &json!({"version":1,"id":"ci","on":true,"options":{"runners":"auto","quiet":true}}));
        let back = listed(&FILE.replace(r#"{"value":"none"}"#, r#"{"value":"gone"}"#));
        assert!(matches!(&back[0].kind, Kind::Choice { value, .. } if value == "auto"));
        // It offers none for a while: the picks go as well, and the default is back with the option.
        let quiet = json!({"version":1,"id":"ci","on":true,"options":{"runners":"none","quiet":true}});
        std::fs::write(path(&dir, "ci"), quiet.to_string()).unwrap();
        let bare = r#"{"version":1,"id":"ci","label":"CI","options":[]}"#;
        assert!(listed(bare).is_empty());
        written(&dir, "ci", &json!({"version":1,"id":"ci","on":true,"options":{}}));
        // Switched off and on meanwhile: its program still hears of it.
        for on in [false, true] {
            let mut snap = extensions::read(&dir, &mut std::collections::HashMap::new());
            snap.tell(on, &["ci".into()]);
            written(&dir, "ci", &json!({"version":1,"id":"ci","on":on,"options":{}}));
            snap.tell(!on, &["ci".into()]);
            written(&dir, "ci", &json!({"version":1,"id":"ci","on":!on,"options":{}}));
            snap.tell(on, &["ci".into()]);
            written(&dir, "ci", &json!({"version":1,"id":"ci","on":on,"options":{}}));
        }
        assert!(matches!(&listed(FILE)[1].kind, Kind::Switch(false)));
        written(&dir, "ci", &json!({"version":1,"id":"ci","on":true,"options":{"runners":"auto","quiet":false}}));
        // One that never offered any gets no file.
        std::fs::remove_file(path(&dir, "ci")).unwrap();
        assert!(listed(bare).is_empty());
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!path(&dir, "ci").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What another program holds for a moment isn't written over: what's picked in it would be lost.
    #[test]
    fn picks_that_cant_be_read_stay() {
        let dir = folder("held");
        let mut list = extensions::parse(FILE, 0).unwrap().options;
        let file = path(&dir, "ci");
        assert_eq!(load(&file, &mut list).unwrap(), Stored::default(), "nothing there yet");
        std::fs::write(&file, r#"{"version":1,"id":"ci","on":true,"options":{"runners":"none","quiet":true}}"#)
            .unwrap();
        // Told that it's off, with the options as they stood before they were read: the picks stay.
        let defaults = extensions::parse(FILE, 0).unwrap().options;
        let change = |picks, on| Change { id: "ci".into(), options: defaults.clone(), picks, on };
        make(&file, change(Vec::new(), Some(false))).unwrap();
        written(&dir, "ci", &json!({"version":1,"id":"ci","on":false,"options":{"runners":"none","quiet":true}}));
        // A pick changes only its own option, and not whether it's on.
        make(&file, change(vec![("quiet".into(), Pick::On(false))], None)).unwrap();
        written(&dir, "ci", &json!({"version":1,"id":"ci","on":false,"options":{"runners":"none","quiet":false}}));
        // One that can't be read is left alone.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
            assert!(load(&file, &mut list).is_err());
            assert!(make(&file, change(Vec::new(), Some(true))).is_err());
            drop(held);
            written(&dir, "ci", &json!({"version":1,"id":"ci","on":false,"options":{"runners":"none","quiet":false}}));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
