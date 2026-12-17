//! Secrets in the desktop's Secret Service (`org.freedesktop.secrets`, over the session's
//! D-Bus): GNOME Keyring, KDE's KWallet, KeePassXC, which keep them encrypted with the
//! user's login or their own password. Each of Trayward's is an item in the default
//! collection with the attributes `application` (Trayward's id) and `target` (its name, as
//! on Windows: `trayward:…`); only those items are read, written, listed or removed. The
//! user sees them in the keyring's app (Passwords and Keys, KWalletManager) and can remove
//! them there too.
//!
//! Secrets travel to and from the service in the "plain" session: the session's bus is the
//! user's own, and a program of the user's could ask the service for them itself (the desktop's
//! own library, libsecret, encrypts the transfer when it can, and goes plain otherwise). A locked
//! collection or item is unlocked first,
//! which may show the service's own dialog asking for its password: callers run on a
//! thread of their own.

use dbus::arg::{PropMap, RefArg, Variant};
use dbus::blocking::{Connection, Proxy};
use dbus::message::MatchRule;
use dbus::strings::Path;
use std::collections::HashMap;
use std::time::{Duration, Instant};

const SERVICE: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SERVICE_IFACE: &str = "org.freedesktop.Secret.Service";
const ITEM_IFACE: &str = "org.freedesktop.Secret.Item";
const COLLECTION_IFACE: &str = "org.freedesktop.Secret.Collection";
const PROMPT_IFACE: &str = "org.freedesktop.Secret.Prompt";
/// The `application` attribute of Trayward's items.
const APPLICATION: &str = "io.github.thedelta.Trayward";
/// How long a call to the service may take.
const CALL: Duration = Duration::from_secs(10);
/// How long the service's dialog may wait for the user.
const PROMPT: Duration = Duration::from_secs(120);

/// A secret as the service sends it: its session, parameters, value and content type.
type Secret = (Path<'static>, Vec<u8>, Vec<u8>, String);

/// The attributes an item of `target` has (or all of Trayward's, without one).
fn attributes(target: Option<&str>) -> HashMap<&str, &str> {
    let mut a = HashMap::from([("application", APPLICATION)]);
    if let Some(t) = target {
        a.insert("target", t);
    }
    a
}

/// A connection to the service, with a "plain" session open on it.
struct Store {
    conn: Connection,
    session: Path<'static>,
}

impl Store {
    fn open() -> Result<Store, String> {
        let conn = Connection::new_session().map_err(|e| format!("no session bus: {e}"))?;
        let (_, session): (Variant<Box<dyn RefArg>>, Path<'static>) = conn
            .with_proxy(SERVICE, SERVICE_PATH, CALL)
            .method_call(SERVICE_IFACE, "OpenSession", ("plain", Variant(String::new())))
            .map_err(|e| format!("no secret service (GNOME Keyring, KWallet, KeePassXC): {e}"))?;
        Ok(Store { conn, session })
    }

    fn proxy<'a>(&'a self, path: &'a Path<'static>) -> Proxy<'a, &'a Connection> {
        self.conn.with_proxy(SERVICE, path.clone(), CALL)
    }

    fn service(&self) -> Proxy<'_, &Connection> {
        self.conn.with_proxy(SERVICE, SERVICE_PATH, CALL)
    }

    /// Trayward's items with these attributes, unlocked first where they're locked.
    fn search(&self, target: Option<&str>) -> Result<Vec<Path<'static>>, String> {
        let (mut unlocked, locked): (Vec<Path<'static>>, Vec<Path<'static>>) = self
            .service()
            .method_call(SERVICE_IFACE, "SearchItems", (attributes(target),))
            .map_err(|e| e.to_string())?;
        if !locked.is_empty() {
            unlocked.extend(self.unlock(locked)?);
        }
        Ok(unlocked)
    }

    /// Unlocks `paths`; the ones that are unlocked now.
    fn unlock(&self, paths: Vec<Path<'static>>) -> Result<Vec<Path<'static>>, String> {
        let (done, prompt): (Vec<Path<'static>>, Path<'static>) =
            self.service().method_call(SERVICE_IFACE, "Unlock", (paths,)).map_err(|e| e.to_string())?;
        if &*prompt == "/" {
            return Ok(done);
        }
        // The service asks the user: what it unlocked comes with its answer.
        Ok(self.prompt(&prompt)?.iter().filter_map(|p| owned_path(p)).collect())
    }

    /// Shows the service's dialog at `prompt` and waits for the user; the objects it gave
    /// (what it unlocked, the item it made).
    fn prompt(&self, prompt: &Path<'static>) -> Result<Vec<String>, String> {
        let answer = std::sync::Arc::new(std::sync::Mutex::new(None));
        let got = answer.clone();
        let rule = MatchRule::new_signal(PROMPT_IFACE, "Completed").with_path(prompt.clone());
        let token = self
            .conn
            .add_match(rule, move |(dismissed, result): (bool, Variant<Box<dyn RefArg>>), _, _| {
                if let Ok(mut a) = got.lock() {
                    *a = Some((dismissed, paths(&result.0)));
                }
                false
            })
            .map_err(|e| e.to_string())?;
        // No window to put the dialog over: the service places it itself.
        let started: Result<(), dbus::Error> = self.proxy(prompt).method_call(PROMPT_IFACE, "Prompt", ("",));
        let deadline = Instant::now() + PROMPT;
        let outcome = loop {
            if let Err(e) = &started {
                break Err(e.to_string());
            }
            if let Some(answer) = answer.lock().ok().and_then(|mut a| a.take()) {
                break Ok(answer);
            }
            if Instant::now() >= deadline {
                break Err("the keyring didn't answer".into());
            }
            if let Err(e) = self.conn.process(Duration::from_millis(200)) {
                break Err(e.to_string());
            }
        };
        let _ = self.conn.remove_match(token);
        match outcome? {
            (true, _) => Err("the keyring wasn't unlocked".into()),
            (false, result) => Ok(result),
        }
    }

    /// The default collection, unlocked.
    fn collection(&self) -> Result<Path<'static>, String> {
        let (path,): (Path<'static>,) =
            self.service().method_call(SERVICE_IFACE, "ReadAlias", ("default",)).map_err(|e| e.to_string())?;
        if &*path == "/" {
            return Err("the keyring has no default collection".into());
        }
        let locked: bool = dbus::blocking::stdintf::org_freedesktop_dbus::Properties::get(
            &self.proxy(&path),
            COLLECTION_IFACE,
            "Locked",
        )
        .unwrap_or(false);
        if locked && self.unlock(vec![path.clone()])?.is_empty() {
            return Err("the keyring wasn't unlocked".into());
        }
        Ok(path)
    }

    fn value(&self, item: &Path<'static>) -> Option<String> {
        let (secret,): (Secret,) = self.proxy(item).method_call(ITEM_IFACE, "GetSecret", (&self.session,)).ok()?;
        String::from_utf8(secret.2).ok()
    }

    /// Runs the prompt a call returned, if it did.
    fn finish(&self, prompt: &Path<'static>) -> Result<(), String> {
        if &**prompt == "/" { Ok(()) } else { self.prompt(prompt).map(drop) }
    }
}

fn owned_path(s: &str) -> Option<Path<'static>> {
    Path::new(s.to_string()).ok()
}

/// The object paths in a prompt's result: one, or a list of them.
fn paths(v: &dyn RefArg) -> Vec<String> {
    match v.as_iter() {
        Some(items) => items.filter_map(|p| p.as_str().map(str::to_string)).collect(),
        None => v.as_str().map(str::to_string).into_iter().collect(),
    }
}

/// What's kept under `target`, if anything (and it's text).
pub fn read(target: &str) -> Option<String> {
    let store = Store::open().ok()?;
    let items = store.search(Some(target)).ok()?;
    items.iter().find_map(|item| store.value(item))
}

/// Keeps `secret` under `target` (replacing what was there), with `user` as the name the
/// keyring shows for it.
pub fn write(target: &str, user: &str, secret: &str) -> Result<(), String> {
    let store = Store::open()?;
    let collection = store.collection()?;
    let label = if user.is_empty() { format!("Trayward: {target}") } else { format!("Trayward: {target} ({user})") };
    let attributes: HashMap<String, String> =
        attributes(Some(target)).into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let mut properties = PropMap::new();
    properties.insert(format!("{ITEM_IFACE}.Label"), Variant(Box::new(label)));
    properties.insert(format!("{ITEM_IFACE}.Attributes"), Variant(Box::new(attributes)));
    let value = (store.session.clone(), Vec::<u8>::new(), secret.as_bytes().to_vec(), "text/plain");
    let (_, prompt): (Path<'static>, Path<'static>) = store
        .proxy(&collection)
        .method_call(COLLECTION_IFACE, "CreateItem", (properties, value, true))
        .map_err(|e| e.to_string())?;
    store.finish(&prompt)
}

/// Removes what's kept under `target`; nothing to remove is no error.
pub fn delete(target: &str) -> Result<(), String> {
    let store = Store::open()?;
    for item in store.search(Some(target))? {
        let (prompt,): (Path<'static>,) =
            store.proxy(&item).method_call(ITEM_IFACE, "Delete", ()).map_err(|e| e.to_string())?;
        store.finish(&prompt)?;
    }
    Ok(())
}

/// The targets of Trayward's secrets that start with `prefix`.
pub fn list(prefix: &str) -> Vec<String> {
    let Ok(store) = Store::open() else { return Vec::new() };
    let mut targets: Vec<String> = store
        .search(None)
        .unwrap_or_default()
        .iter()
        .filter_map(|item| {
            let a: HashMap<String, String> = dbus::blocking::stdintf::org_freedesktop_dbus::Properties::get(
                &store.proxy(item),
                ITEM_IFACE,
                "Attributes",
            )
            .ok()?;
            a.get("target").filter(|t| t.starts_with(prefix)).cloned()
        })
        .collect();
    targets.sort();
    targets.dedup();
    targets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_items_are_found_by_trayward_and_their_name() {
        let all = attributes(None);
        assert_eq!(all.len(), 1);
        assert_eq!(all.get("application"), Some(&APPLICATION));
        let one = attributes(Some("trayward:mqtt"));
        assert_eq!(one.get("target"), Some(&"trayward:mqtt"));
    }

    /// The desktop's Secret Service: needs one running and unlocked (GNOME Keyring, KWallet),
    /// e.g. `dbus-run-session -- sh -c 'echo pw | gnome-keyring-daemon --unlock --components=secrets
    /// && cargo test -p trayward-core a_keyring -- --ignored'`.
    #[test]
    #[ignore]
    fn a_keyring() {
        let target = format!("trayward:test:{}", std::process::id());
        assert_eq!(read(&target), None);
        write(&target, "me", "secret ü").unwrap();
        assert_eq!(read(&target).as_deref(), Some("secret ü"));
        // Replaced, not added.
        write(&target, "me", "other").unwrap();
        assert_eq!(read(&target).as_deref(), Some("other"));
        assert_eq!(list("trayward:test:"), std::slice::from_ref(&target));
        delete(&target).unwrap();
        assert_eq!(read(&target), None);
        assert!(list("trayward:test:").is_empty());
        delete(&target).unwrap();
    }
}
