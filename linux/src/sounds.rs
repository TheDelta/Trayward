//! What each kind of notification sounds like: the desktop's sound theme, none, one of
//! Trayward's own sounds (the core's, `chimes.rs`) or the user's own file. The desktop plays them
//! all: Trayward's own are written to a file once, which the notification names.

use crate::notify::Sound;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use trayward_core::chimes::{self, Volume};
use trayward_core::sounds::Kind;
use trayward_core::{demo, os};

/// The sound chosen for a kind.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SoundChoice {
    /// From the desktop's sound theme.
    #[default]
    Desktop,
    Off,
    /// One of Trayward's own, 1 to 3.
    Builtin(u8),
    /// A file of the user's.
    File(PathBuf),
}

impl SoundChoice {
    /// One of the choices: a number that isn't is the desktop's sound.
    pub fn checked(self) -> SoundChoice {
        match self {
            SoundChoice::Builtin(n) if !(1..=3).contains(&n) => SoundChoice::Desktop,
            choice => choice,
        }
    }

    /// The sound to ask the desktop for. A file that isn't there (yet) is the desktop's own sound.
    pub fn sound(&self, kind: Kind, volume: Volume) -> Sound {
        let file = match self {
            SoundChoice::Off => return Sound::Silent,
            SoundChoice::Desktop => None,
            SoundChoice::Builtin(n) => folder().map(|dir| dir.join(file_name(kind, *n, volume))),
            SoundChoice::File(path) => Some(path.clone()),
        };
        file.filter(|f| f.is_file()).map_or(Sound::Play(kind), Sound::File)
    }

    /// Writes the file of one of Trayward's own sounds, unless it's there. Not on a loop that
    /// mustn't wait.
    pub fn prepare(&self, kind: Kind, volume: Volume) {
        if let (SoundChoice::Builtin(n), Some(dir)) = (self, folder()) {
            // Without it the desktop's own sound plays: nothing else to say.
            let _ = write(&dir, kind, *n, volume);
        }
    }
}

/// Where the files are: Trayward's folder, the demo's own in the demo.
fn folder() -> Option<PathBuf> {
    let base = if demo::active() { Some(std::env::temp_dir().join("trayward-demo")) } else { os::data_dir() };
    base.map(|b| b.join("sounds"))
}

fn file_name(kind: Kind, n: u8, volume: Volume) -> String {
    let kind = match kind {
        Kind::NeedsYou => "needs-you",
        Kind::Done => "done",
        Kind::Cache => "cache",
    };
    let volume = match volume {
        Volume::Quiet => "quiet",
        Volume::Medium => "medium",
        Volume::Loud => "loud",
    };
    format!("{kind}-{n}-{volume}.wav")
}

/// Written beside it and moved in place, so the desktop never plays half a file.
fn write(dir: &Path, kind: Kind, n: u8, volume: Volume) -> std::io::Result<()> {
    let file = dir.join(file_name(kind, n, volume));
    if file.is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    let new = file.with_extension(format!("{}.new", std::process::id()));
    std::fs::write(&new, chimes::sound(kind, n, volume))?;
    std::fs::rename(&new, &file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_is_a_sound_the_desktop_plays() {
        let dir = crate::test_bus::Dir::new("sounds");
        let (kind, volume) = (Kind::Done, Volume::Quiet);
        assert_eq!(SoundChoice::Off.sound(kind, volume), Sound::Silent);
        assert_eq!(SoundChoice::Desktop.sound(kind, volume), Sound::Play(kind));
        let own = dir.path().join("mine.ogg");
        assert_eq!(SoundChoice::File(own.clone()).sound(kind, volume), Sound::Play(kind), "gone: the desktop's");
        std::fs::write(&own, b"x").unwrap();
        assert_eq!(SoundChoice::File(own.clone()).sound(kind, volume), Sound::File(own));
        assert_eq!(SoundChoice::Builtin(9).checked(), SoundChoice::Desktop);
        assert_eq!(SoundChoice::Builtin(3).checked(), SoundChoice::Builtin(3));
    }

    #[test]
    fn writes_each_of_its_own_once() {
        let dir = crate::test_bus::Dir::new("chimes");
        let folder = dir.path().join("sounds");
        write(&folder, Kind::NeedsYou, 2, Volume::Loud).unwrap();
        let file = folder.join("needs-you-2-loud.wav");
        assert!(std::fs::read(&file).unwrap().starts_with(b"RIFF"));
        std::fs::write(&file, b"kept").unwrap();
        write(&folder, Kind::NeedsYou, 2, Volume::Loud).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"kept");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    }

    #[test]
    fn written_in_the_settings_as_words() {
        let json = |c: &SoundChoice| serde_json::to_string(c).unwrap();
        assert_eq!(json(&SoundChoice::Desktop), r#""desktop""#);
        assert_eq!(json(&SoundChoice::Builtin(2)), r#"{"builtin":2}"#);
        let own = SoundChoice::File("/a.wav".into());
        assert_eq!(serde_json::from_str::<SoundChoice>(&json(&own)).unwrap(), own);
    }
}
