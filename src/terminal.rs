//! Switching to a session that runs in a terminal: the window of its console
//! and, in Windows Terminal, the tab it runs in.
//!
//! The console is found by attaching to it (`AttachConsole` with the Claude
//! process's id). A classic console window is that window itself. Windows
//! Terminal shows a hidden pseudo console window instead, owned by the
//! terminal's window. To find the tab, the console gets a unique title for a
//! moment, which Windows Terminal shows as the tab's name; UI Automation finds
//! that tab and selects it, and the old title is put back.
//!
//! A terminal inside VS Code (or an editor built on it) has no window of
//! its own: its pseudo console belongs to no window. Such a session is told
//! by VS Code among its parent processes. The same unique title shows in
//! VS Code as the name of its terminal, so UI Automation finds the VS Code
//! window it's in and the terminal itself: the text area of the terminal
//! shown (`Terminal 3, <title>`), or, for one that isn't shown, its entry in
//! the panel's list of terminals (`Terminal 3 <title>`), which is opened.
//! What was found is remembered (window and terminal number) for when the
//! title doesn't show next time; failing all that, the window named after the
//! session's folder comes to the front.
//!
//! Attaching to a console ties a process to it: when the console closes (its
//! tab or window is closed), Windows ends every process attached to it. So
//! Trayward doesn't attach itself: it starts itself once more as a helper
//! ([`ARG`]) that attaches, looks, writes one line saying what it found
//! ([`Looked`]) and ends. If the terminal closes in that second or two, only
//! the helper goes with it.
//!
//! Runs on its own thread: it waits for the helper, which waits for the
//! terminal and calls UI Automation.
//!
//! The same helper types a text a phone sent into a session's terminal ([`type_into`]):
//! attached, it writes key presses into the console's input, as a keyboard would, then
//! Enter. The text reaches it in an environment variable of its own process, never on the
//! command line, which other programs can read. It types only when nobody used the PC for a
//! moment ([`AT_PC`]) and the screen shows Claude Code's input line empty, and presses Enter
//! only when the line then shows the text whole and the PC still wasn't used
//! (`trayward_core::web::screen`); else the text isn't sent, and it says why ([`Typed`]).

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use trayward_core::web::router::Answer;
use trayward_core::web::screen::{self, Dialog, DialogKind, Line};
use windows::Win32::Foundation::{FALSE, HWND, TRUE};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Console::{
    AttachConsole, CONSOLE_SCREEN_BUFFER_INFO, COORD, CTRL_BREAK_EVENT, CTRL_C_EVENT, FreeConsole,
    GetConsoleScreenBufferInfo, GetConsoleTitleW, GetConsoleWindow, INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT,
    KEY_EVENT_RECORD, KEY_EVENT_RECORD_0, ReadConsoleOutputCharacterW, SetConsoleCtrlHandler, SetConsoleTitleW,
    WriteConsoleInputW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCondition, IUIAutomationElement,
    IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern, IUIAutomationSelectionItemPattern,
    TreeScope_Descendants, UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_InvokePatternId,
    UIA_LegacyIAccessiblePatternId, UIA_ListItemControlTypeId, UIA_NamePropertyId, UIA_SelectionItemPatternId,
    UIA_TabItemControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, GA_ROOT, GW_OWNER, GetAncestor, GetClassNameW, GetWindow, IsIconic, IsWindow,
    IsWindowVisible, SW_RESTORE, SetForegroundWindow, ShowWindow,
};
use windows::core::{BOOL, HSTRING, Interface};

/// Windows Terminal's top-level window class.
const WINDOWS_TERMINAL: &str = "CASCADIA_HOSTING_WINDOW_CLASS";
/// The hidden window a pseudo console (ConPTY) has in place of a console window.
const PSEUDO_CONSOLE: &str = "PseudoConsoleWindow";
/// How long to wait for Windows Terminal to show the new tab name.
const TAB_WAIT: Duration = Duration::from_millis(1500);

/// The argument Trayward starts itself with to look at a terminal: `trayward.exe
/// trayward-terminal <pid> <VS Code's pid or 0> <the folder's window name or "">`.
/// Trayward's own, not for anything else to call: it can change with any version.
pub const ARG: &str = "trayward-terminal";
/// How long the helper gets: it waits for a tab's new name, and going through all
/// of VS Code's windows takes seconds.
const LOOK_TIMEOUT: Duration = Duration::from_secs(20);
/// The helper's own limit, well before it's stopped: it gives up looking in time to
/// put the console's title back.
const HELPER_DEADLINE: Duration = Duration::from_secs(14);

/// The helper's first argument (after [`ARG`]) to type: `trayward.exe trayward-terminal
/// type <pid> <its start time or 0>`, with the text in [`TEXT_VAR`].
const TYPE: &str = "type";
/// The helper's environment variable with the text it types.
const TEXT_VAR: &str = "TRAYWARD_TYPE_TEXT";
/// The helper's first argument to read the dialog a session shows: `look <pid> <its start
/// time or 0>`; it writes [`DIALOG`] and the dialog as JSON, or why not.
const LOOK: &str = "look";
/// What the helper's line starts with when it read a dialog.
const DIALOG: &str = "dialog";
/// The helper's first argument to answer it: `answer <pid> <its start time or 0>`, with the
/// answer as JSON in [`ANSWER_VAR`].
const ANSWER: &str = "answer";
/// The helper's environment variable with the answer.
const ANSWER_VAR: &str = "TRAYWARD_ANSWER";
/// As [`ANSWER`], picked at the PC (the live view): not held back while the PC is in use.
const ANSWER_HERE: &str = "answer-here";
/// The helper's first argument to stop the turn a session works on (Esc): `stop <pid> <its
/// start time or 0>`.
const STOP: &str = "stop";
/// The helper's environment variable with the app's language ([`lang_word`]): the reasons it
/// writes are shown in it.
const LANG_VAR: &str = "TRAYWARD_LANGUAGE";
/// After an answer's key, how often and how far apart the helper looks whether its dialog
/// went (1.5 seconds in all): only then was it taken.
const ANSWER_LOOKS: u32 = 6;
const ANSWER_LOOK_GAP: Duration = Duration::from_millis(250);
/// How long typing gets.
pub const TYPE_TIMEOUT: Duration = Duration::from_secs(10);
/// The pause between the text and Enter: both at once look like a paste to Claude Code,
/// which keeps a pasted Enter as a line break, and the text would wait there unsent. It's
/// also the time Claude Code gets to show the text, before the screen is read again.
const ENTER_AFTER: Duration = Duration::from_millis(400);
/// Someone used the PC's keyboard or mouse less than this ago: they may be typing in that
/// terminal, and a text would go in with theirs. Nothing is typed.
const AT_PC: Duration = Duration::from_secs(10);
/// The text goes in parts of this many characters, a moment apart, as fast typing would:
/// a long text at once may look like a paste to Claude Code, which then shows it folded
/// away, not as typed.
const PART: usize = 16;
/// The moment between the parts.
const PART_GAP: Duration = Duration::from_millis(10);
/// Before a line break's Enter, and after it: time for Claude Code to show the line.
const LINE_LOOK: Duration = Duration::from_millis(150);

/// When the helper started (see [`HELPER_DEADLINE`], and [`Console`]'s time).
static HELPER_START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// Whether the helper must stop looking: [`HELPER_DEADLINE`] has passed since `start`
/// ([`HELPER_START`]; never without one: outside the helper).
fn past_deadline(start: Option<&Instant>) -> bool {
    start.is_some_and(|t| t.elapsed() >= HELPER_DEADLINE)
}

/// UI Automation with short time limits: a window that doesn't answer (a hung VS Code)
/// can't hold one call up for long.
///
/// # Safety
/// COM must be initialised on this thread.
unsafe fn automation() -> windows::core::Result<IUIAutomation> {
    // SAFETY: creating the UI Automation object, and setting its limits.
    unsafe {
        // The newer class: only it has the limits (IUIAutomation2, there since Windows 8).
        let created: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let limits: IUIAutomation2 = created.cast()?;
        let _ = limits.SetConnectionTimeout(2_000);
        let _ = limits.SetTransactionTimeout(3_000);
        Ok(created)
    }
}

/// Editors built on VS Code, by their exe: a terminal of theirs runs inside them.
const VSCODE_EXES: [&str; 5] = ["Code.exe", "Code - Insiders.exe", "Cursor.exe", "Windsurf.exe", "VSCodium.exe"];

/// The VS Code process (its main one) that `pid` runs in, if it runs in a
/// terminal of VS Code: an ancestor with VS Code's exe, the topmost of them.
fn vscode_ancestor(table: &std::collections::HashMap<u32, crate::win::ProcEntry>, pid: u32) -> Option<u32> {
    let mut found = None;
    let mut at = pid;
    // A few levels: the shell, VS Code's terminal host, VS Code.
    for _ in 0..12 {
        let Some(e) = table.get(&at) else { break };
        if e.parent == 0 || e.parent == at {
            break;
        }
        at = e.parent;
        match table.get(&at) {
            Some(p) if VSCODE_EXES.iter().any(|x| p.exe.eq_ignore_ascii_case(x)) => found = Some(at),
            // Above VS Code's own processes: no need to look further.
            _ if found.is_some() => break,
            _ => {}
        }
    }
    found
}

/// What the helper found, and the one line it writes for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Looked {
    /// The process has no console to attach to (any more).
    Gone,
    /// Attached, but no window or terminal of it was found.
    Nothing,
    /// The console's window, or the terminal's whose tab was selected.
    Window(isize),
    /// In VS Code: its window and the terminal's number there, now shown.
    Terminal(isize, u32),
}

impl Looked {
    fn line(self) -> String {
        match self {
            Looked::Gone => "gone".into(),
            Looked::Nothing => "none".into(),
            Looked::Window(w) => format!("window {w}"),
            Looked::Terminal(w, n) => format!("terminal {w} {n}"),
        }
    }

    /// What the helper wrote. Nothing at all means it ended before it could
    /// write: its console closed while it was attached, so the terminal is gone.
    fn parse(text: &str) -> Looked {
        let mut words = text.split_whitespace();
        let what = words.next();
        let mut number = || words.next().and_then(|w| w.parse::<isize>().ok()).filter(|&n| n > 0);
        match what {
            Some("none") => Looked::Nothing,
            Some("window") => number().map_or(Looked::Nothing, Looked::Window),
            Some("terminal") => match (number(), number().and_then(|n| u32::try_from(n).ok())) {
                (Some(w), Some(n)) => Looked::Terminal(w, n),
                _ => Looked::Nothing,
            },
            _ => Looked::Gone,
        }
    }
}

/// What the helper does with the events of the console it's attached to. Windows
/// sends them to every program of a console:
///
/// - Ctrl+C and Ctrl+Break are for the programs that run there: nothing.
/// - The console closes: Windows ends the helper, as it would any program there.
unsafe extern "system" fn console_event(kind: u32) -> BOOL {
    if kind == CTRL_C_EVENT || kind == CTRL_BREAK_EVENT { TRUE } else { FALSE }
}

/// The helper: attaches to the console of process `pid`, finds its window (and tab
/// or terminal), and writes what it found. `args` are the ones after [`ARG`].
/// Returns the exit code.
pub fn helper(args: &[String]) -> i32 {
    use std::io::Write;
    use std::os::windows::io::AsHandle;
    if let Some(mode) = args.first().filter(|a| [TYPE, LOOK, ANSWER, ANSWER_HERE, STOP].contains(&a.as_str())) {
        return console_helper(mode, args.get(1), args.get(2));
    }
    if let Some(mode) = args.first().filter(|a| [TITLES, SET_TITLE].contains(&a.as_str())) {
        return title_helper(mode == SET_TITLE, args.get(1..).unwrap_or_default());
    }
    let _ = HELPER_START.set(Instant::now());
    let Some(pid) = args.first().and_then(|a| a.parse::<u32>().ok()) else { return 2 };
    let code = args.get(1).and_then(|a| a.parse::<u32>().ok()).filter(|&c| c != 0);
    let folder = args.get(2).map(String::as_str).filter(|f| !f.is_empty());
    // Where to write, taken before attaching: a console brings its own output along.
    let out = std::io::stdout().as_handle().try_clone_to_owned().map(std::fs::File::from);
    // SAFETY: attaching to and detaching from another process's console; this
    // process does nothing else.
    let found = unsafe {
        let _ = FreeConsole();
        if AttachConsole(pid).is_err() {
            Looked::Gone
        } else {
            // After attaching: a handler set before is dropped by it.
            let _ = SetConsoleCtrlHandler(Some(console_event), true);
            let found = match code {
                // In VS Code: its window that shows this terminal.
                Some(code) => with_marker(|marker| find_in_vscode(code, folder, marker))
                    .flatten()
                    .map_or(Looked::Nothing, |(window, number)| Looked::Terminal(window.0 as isize, number)),
                None => match console_window() {
                    Some((window, tabs)) => {
                        if tabs {
                            with_marker(|marker| find_and_select(window, marker));
                        }
                        Looked::Window(window.0 as isize)
                    }
                    None => Looked::Nothing,
                },
            };
            let _ = FreeConsole();
            found
        }
    };
    if let Ok(mut out) = out {
        let _ = writeln!(out, "{}", found.line());
    }
    0
}

/// What became of a text the helper was to type, and the word it writes for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Typed {
    /// Typed and sent (Enter pressed): `typed`.
    Sent,
    /// The session has no console to attach to (any more): `gone`.
    Gone,
    /// Someone used the PC a moment ago ([`AT_PC`]): nothing typed. `in_use`.
    InUse,
    /// Claude Code's input line holds a text already: nothing typed. `draft`.
    Draft,
    /// No empty input line on the screen (a menu or dialog in its place): nothing typed.
    /// `unseen`.
    Unseen,
    /// Typed, but the line didn't show it whole, or the PC was used meanwhile: not sent,
    /// it waits in the input line. `unsent`. (An answer: its key pressed, but the dialog is
    /// still there.)
    Unsent,
    /// No dialog a phone can answer on the screen: `none`.
    NoDialog,
    /// Not the dialog the answer was for, or not an option a phone may pick: `changed`.
    Changed,
    /// No turn running to stop: `idle`.
    Idle,
    /// A turn runs (its footer says Esc stops it), and a dialog it brings up would take the
    /// keys: nothing typed. `busy`.
    Busy,
    /// Its terminal is no console on Windows (one of VS Code's WSL window): `unreachable`.
    Unreachable,
    /// It couldn't be typed, and why: `failed <why>`.
    Failed(String),
}

impl Typed {
    fn line(&self) -> String {
        match self {
            Typed::Sent => "typed".into(),
            Typed::Gone => "gone".into(),
            Typed::InUse => "in_use".into(),
            Typed::Draft => "draft".into(),
            Typed::Unseen => "unseen".into(),
            Typed::Unsent => "unsent".into(),
            Typed::NoDialog => "none".into(),
            Typed::Changed => "changed".into(),
            Typed::Idle => "idle".into(),
            Typed::Busy => "busy".into(),
            Typed::Unreachable => "unreachable".into(),
            Typed::Failed(why) => format!("failed {why}"),
        }
    }

    /// What the helper wrote. Nothing at all means it ended before it could write: its
    /// console closed while it was attached, so the terminal is gone.
    fn parse(text: &str) -> Typed {
        match text.trim() {
            "typed" => Typed::Sent,
            "gone" | "" => Typed::Gone,
            "in_use" => Typed::InUse,
            "draft" => Typed::Draft,
            "unseen" => Typed::Unseen,
            "unsent" => Typed::Unsent,
            "none" => Typed::NoDialog,
            "changed" => Typed::Changed,
            "idle" => Typed::Idle,
            "busy" => Typed::Busy,
            "unreachable" => Typed::Unreachable,
            other => Typed::Failed(other.strip_prefix("failed ").unwrap_or(other).to_string()),
        }
    }
}

/// The helper that works in a session's console: attaches to the console of process `pid`
/// (if it's still the one that started then, `started`: else the pid is another's by now)
/// and, by `mode`, types the text of [`TEXT_VAR`] and Enter if it may ([`type_checked`]),
/// reads the dialog it shows ([`look_line`]) or answers it with the answer of
/// [`ANSWER_VAR`] ([`answer_checked`]); it writes what became of it.
fn console_helper(mode: &str, pid: Option<&String>, started: Option<&String>) -> i32 {
    use std::io::Write;
    use std::os::windows::io::AsHandle;
    // Its time ([`TYPE_TIMEOUT`]) runs from here: what's typed must end by then.
    let _ = HELPER_START.set(Instant::now());
    let Some(pid) = pid.and_then(|a| a.parse::<u32>().ok()) else { return 2 };
    let started = started.and_then(|a| a.parse::<u64>().ok()).filter(|&s| s != 0);
    if let Some(choice) = std::env::var(LANG_VAR).ok().as_deref().and_then(lang_choice) {
        crate::i18n::set(choice);
    }
    let out = std::io::stdout().as_handle().try_clone_to_owned().map(std::fs::File::from);
    let said = in_console(pid, started, || {
        // Attached by now: the console's own input and screen, whatever this process's are.
        let console = match Console::open() {
            Ok(console) => console,
            Err(e) => return Typed::Failed(e.to_string()).line(),
        };
        match mode {
            TYPE => type_checked(&console, &std::env::var(TEXT_VAR).unwrap_or_default(), Some(AT_PC)).line(),
            LOOK => look_line(&console),
            STOP => stop_checked(&console).line(),
            _ => match serde_json::from_str::<Answer>(&std::env::var(ANSWER_VAR).unwrap_or_default()) {
                Ok(answer) => answer_checked(&console, &answer, (mode == ANSWER).then_some(AT_PC)).line(),
                Err(e) => Typed::Failed(e.to_string()).line(),
            },
        }
    });
    if let Ok(mut out) = out {
        let _ = writeln!(out, "{said}");
    }
    0
}

/// The app's language choice as the helper gets it ([`LANG_VAR`]).
fn lang_word(choice: crate::i18n::Choice) -> &'static str {
    match choice {
        crate::i18n::Choice::System => "system",
        crate::i18n::Choice::English => "en",
        crate::i18n::Choice::German => "de",
    }
}

/// The language choice [`lang_word`] wrote; none for anything else.
fn lang_choice(word: &str) -> Option<crate::i18n::Choice> {
    [crate::i18n::Choice::System, crate::i18n::Choice::English, crate::i18n::Choice::German]
        .into_iter()
        .find(|&c| lang_word(c) == word)
}

/// Runs `work` attached to the console of `pid` (that started at `started`), and returns
/// what it says; or, if it can't attach, why: gone (no such process, or no console any
/// more) or failed (another reason, a terminal run as administrator).
fn in_console(pid: u32, started: Option<u64>, work: impl FnOnce() -> String) -> String {
    use windows::Win32::Foundation::{ERROR_INVALID_HANDLE, ERROR_INVALID_PARAMETER};
    // The same process as the session's, by its start time; without one, not known to be.
    if started.is_none() || crate::win::process_start_time(pid) != started {
        return Typed::Gone.line();
    }
    // SAFETY: attaching to and detaching from another process's console; this process does
    // nothing else meanwhile.
    unsafe {
        let _ = FreeConsole();
        match AttachConsole(pid) {
            Err(e) if [ERROR_INVALID_PARAMETER, ERROR_INVALID_HANDLE].iter().any(|n| e.code() == n.to_hresult()) => {
                Typed::Gone.line()
            }
            Err(e) => Typed::Failed(e.message()).line(),
            Ok(()) => {
                let _ = SetConsoleCtrlHandler(Some(console_event), true);
                let said = work();
                let _ = FreeConsole();
                said
            }
        }
    }
}

/// A key Trayward presses in a session's terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key<'a> {
    /// Text, typed as it is (no line break in it), in parts; none after a dialog came up,
    /// which would take them (a digit picks an option).
    Text(&'a str),
    /// Text typed into a dialog's field (no line break in it), in parts: a dialog shows, the
    /// one it's for.
    Field(&'a str),
    Enter,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Backspace,
}

/// A terminal Trayward reads and presses keys in: the console it's attached to on Windows
/// ([`Console`]), or a tmux pane in WSL ([`Tmux`]). The checks before and after each key are
/// the same for both (`type_checked` and the others).
trait Term {
    /// What it shows now: its visible rows, top to bottom.
    fn screen(&self) -> std::io::Result<Vec<String>>;

    /// Presses `keys`, one after the other.
    fn press(&self, keys: &[Key<'_>]) -> std::io::Result<()>;

    /// Presses `keys`, waits `wait` for the session to draw what they did, and reads the
    /// screen.
    fn press_look(&self, keys: &[Key<'_>], wait: Duration) -> std::io::Result<Vec<String>> {
        self.press(keys)?;
        std::thread::sleep(wait);
        self.screen()
    }

    /// Whether `runs` key presses and screen reads, with `waits` between them, end in the time
    /// it has: a console's helper what's left of its [`TYPE_TIMEOUT`] (it starts only in time
    /// to use it all, [`target_of`]), a tmux pane what's left of its job.
    fn in_time(&self, runs: u32, waits: Duration) -> bool;
}

/// Stops the turn the session in `term` works on: Esc, if it shows a turn running (its
/// footer says Esc stops it, and no dialog is in its input line's place, which Esc would
/// refuse); then it looks whether the turn stopped. Not held back while the PC is in use:
/// stopping takes nothing away that's typed there.
fn stop_checked(term: &impl Term) -> Typed {
    let Ok(rows) = term.screen() else { return Typed::Unseen };
    if !screen::working(&rows) {
        return Typed::Idle;
    }
    // A draft in the line: Esc would close its suggestions, or switch vim's mode, instead.
    if matches!(screen::input_line(&rows), Line::Holds(_)) {
        return Typed::Draft;
    }
    if let Err(e) = term.press(&[Key::Escape]) {
        return Typed::Failed(e.to_string());
    }
    // Stopped once the screen shows no turn running: one that can't be read shows nothing.
    let mut read = false;
    for _ in 0..ANSWER_LOOKS {
        std::thread::sleep(ANSWER_LOOK_GAP);
        match term.screen() {
            Ok(rows) if !screen::working(&rows) => return Typed::Sent,
            Ok(_) => read = true,
            Err(_) => {}
        }
    }
    if read { Typed::Unsent } else { unread() }
}

/// After a key, the screen couldn't be read: whether the key was taken isn't known.
fn unread() -> Typed {
    Typed::Failed(crate::i18n::t("its screen couldn't be read after the key").to_string())
}

/// The screen after a key, looked at a few times if it can't be read at once ([`unread`]).
fn screen_after(term: &impl Term) -> Result<Vec<String>, Typed> {
    for n in 0..ANSWER_LOOKS {
        if n > 0 {
            std::thread::sleep(ANSWER_LOOK_GAP);
        }
        if let Ok(rows) = term.screen() {
            return Ok(rows);
        }
    }
    Err(unread())
}

/// The dialog `term` shows that a phone can answer; none when there's none.
fn dialog_of(term: &impl Term) -> Result<Option<Dialog>, Typed> {
    term.screen().map(|rows| screen::dialog(&rows)).map_err(|e| Typed::Failed(e.to_string()))
}

/// [`dialog_of`] as the helper writes it: `dialog <JSON>`, or `none`.
fn look_line(term: &impl Term) -> String {
    match dialog_of(term) {
        Ok(Some(dialog)) => match serde_json::to_string(&dialog) {
            Ok(json) => format!("{DIALOG} {json}"),
            Err(e) => Typed::Failed(e.to_string()).line(),
        },
        Ok(None) => Typed::NoDialog.line(),
        Err(typed) => typed.line(),
    }
}

/// Answers the dialog `term` shows with `answer`, if it may: nobody used the PC for `at_pc`
/// (none: not asked, for a test), the dialog is the one the answer is for (its key), and the
/// option is one a phone may pick, with that label. An option goes by its number key (in a
/// question, the cursor moved to it first: [`move_to`]); `Submit`
/// (of a question that ticks several) by ↓ to it and Enter; a question's field by ↓ to it, the
/// text typed in and, once it shows there whole, Enter ([`fill`]). Then it looks whether the
/// dialog took it: still the same, its cursor where it was, the key wasn't taken (`Unsent`).
fn answer_checked(term: &impl Term, answer: &Answer, at_pc: Option<Duration>) -> Typed {
    if at_pc.is_some_and(|wait| u128::from(crate::win::idle_ms()) < wait.as_millis()) {
        return Typed::InUse;
    }
    let rows = match term.screen() {
        Ok(rows) => rows,
        Err(e) => return Typed::Failed(e.to_string()),
    };
    let Some(shown) = screen::dialog(&rows) else { return Typed::NoDialog };
    if let Some(tab) = answer.tab {
        return to_tab(term, &rows, &shown, answer, tab);
    }
    let picks = shown.answers().into_iter().find(|c| c.number == answer.number && c.label == answer.label).cloned();
    // A text for the field, and only for it.
    let picks = picks.filter(|c| c.typed == answer.text.is_some());
    let (Some(choice), true) = (picks, shown.key().as_deref() == Some(answer.key.as_str())) else {
        return Typed::Changed;
    };
    // What the dialog is just before the last key, and its cursor: taken, either changes.
    let (before, at) = match (&answer.text, choice.number) {
        (Some(text), number) => match fill(term, &rows, &shown, number, text, at_pc) {
            Ok(before) => before,
            Err(typed) => return typed,
        },
        (None, screen::SUBMIT) => match move_to(term, &rows, &shown, screen::SUBMIT) {
            Ok(_) => (shown.key(), Some(screen::SUBMIT)),
            Err(typed) => return typed,
        },
        (None, number) => {
            let Some(digit) = char::from_digit(number, 10) else { return Typed::Changed };
            // In a question the cursor goes to the option first: on its field a digit is typed
            // into it, on Submit it does nothing.
            let rows = match shown.kind {
                DialogKind::Question => match move_to(term, &rows, &shown, number) {
                    Ok(rows) => rows,
                    Err(typed) => return typed,
                },
                DialogKind::Permission => rows,
            };
            if let Err(e) = term.press(&[Key::Text(&digit.to_string())]) {
                return Typed::Failed(e.to_string());
            }
            (shown.key(), screen::cursor(&rows))
        }
    };
    if choice.number == screen::SUBMIT || answer.text.is_some() {
        if let Err(e) = term.press(&[Key::Enter]) {
            return Typed::Failed(e.to_string());
        }
    }
    // Taken: gone, or another (the next question, an option ticked), or its cursor moved on.
    // Claude Code may take a moment to show it, so look a few times. A screen that can't be
    // read shows nothing taken.
    let mut read = false;
    for _ in 0..ANSWER_LOOKS {
        std::thread::sleep(ANSWER_LOOK_GAP);
        let Ok(rows) = term.screen() else { continue };
        read = true;
        if screen::dialog(&rows).and_then(|d| d.key()) != before || screen::cursor(&rows) != at {
            return Typed::Sent;
        }
    }
    if read { Typed::Unsent } else { unread() }
}

/// Goes to tab `tab` of several questions at once (`shown`, read from `rows`), if it's the
/// tab `answer` says and the dialog the one it's for: the cursor to the first option first (on a
/// field's text the arrows would move in it), then ← as many times as there are tabs (they stop
/// at the first: which one shows isn't read, a terminal's colour says), and → to it. Gone to,
/// once a dialog shows after.
fn to_tab(term: &impl Term, rows: &[String], shown: &Dialog, answer: &Answer, tab: u32) -> Typed {
    let index = usize::try_from(tab).unwrap_or(usize::MAX);
    let named = shown.tabs.get(index).is_some_and(|t| t.label == answer.label);
    if !named || shown.key().as_deref() != Some(answer.key.as_str()) {
        return Typed::Changed;
    }
    if let Err(typed) = move_to(term, rows, shown, 1) {
        return typed;
    }
    let mut keys = vec![Key::Left; shown.tabs.len()];
    keys.extend(std::iter::repeat_n(Key::Right, index));
    match term.press_look(&keys, LINE_LOOK) {
        Ok(rows) if screen::dialog(&rows).is_some() => Typed::Sent,
        Ok(_) => Typed::Unsent,
        Err(e) => Typed::Failed(e.to_string()),
    }
}

/// Moves the cursor of `shown`, read from `rows`, to option `number` ([`screen::SUBMIT`] for
/// `Submit`) with ↓ or ↑: the screen then, once it shows the same dialog with its cursor there;
/// else why not (the cursor moved, nothing else: `Unsent`).
fn move_to(term: &impl Term, rows: &[String], shown: &Dialog, number: u32) -> Result<Vec<String>, Typed> {
    let place = |n: Option<u32>| n.and_then(|n| shown.options.iter().position(|c| c.number == n));
    let (Some(from), Some(to)) = (place(screen::cursor(rows)), place(Some(number))) else {
        return Err(Typed::Unseen);
    };
    if from == to {
        return Ok(rows.to_vec());
    }
    let key = if to > from { Key::Down } else { Key::Up };
    let keys = vec![key; from.abs_diff(to)];
    let after = term.press_look(&keys, LINE_LOOK).map_err(|e| Typed::Failed(e.to_string()))?;
    let same = screen::dialog(&after).and_then(|d| d.key()) == shown.key();
    if same && screen::cursor(&after) == Some(number) { Ok(after) } else { Err(Typed::Unsent) }
}

/// Types `text` into the field of `shown` (option `number`, its last), read from `rows`: the
/// cursor moved there ([`move_to`]), the text typed, and the screen read; Enter is left to the
/// caller, if the field shows the text whole, the rest of the dialog is as it was and the PC
/// wasn't used (`at_pc`). What the dialog is then, and its cursor (on the field); else why not:
/// before any key, why; after, what was typed waits in the field (`Unsent`).
fn fill(
    term: &impl Term,
    rows: &[String],
    shown: &Dialog,
    number: u32,
    text: &str,
    at_pc: Option<Duration>,
) -> Result<(Option<String>, Option<u32>), Typed> {
    // All of it in the time it has, or nothing: the arrows, the text, Enter, their looks.
    let (runs, waits) = typing_cost(text);
    if !term.in_time(runs.saturating_add(1), waits.saturating_add(LINE_LOOK)) {
        return Err(Typed::Failed(crate::i18n::t("it would take too long to type, so nothing was typed").to_string()));
    }
    let before = crate::win::last_input();
    let rows = move_to(term, rows, shown, number)?;
    let held = term.press_look(&[Key::Field(text)], ENTER_AFTER).map_err(|_| Typed::Unsent)?;
    // The same dialog but for the field: what it asks, and its other options.
    let others = |d: &Dialog| -> Vec<(u32, String)> {
        d.options.iter().filter(|c| c.number != number).map(|c| (c.number, c.label.clone())).collect()
    };
    let now = screen::dialog(&held);
    let same = now.as_ref().is_some_and(|d| d.text == shown.text && others(d) == others(shown));
    let used = at_pc.is_some() && crate::win::last_input() != before;
    if !same || used || !screen::field_shows(&held, number, text) || screen::cursor(&held) != screen::cursor(&rows) {
        return Err(Typed::Unsent);
    }
    Ok((now.and_then(|d| d.key()), Some(number)))
}

/// What typing `text` takes ([`type_checked`]): its runs of keys and screen reads, and the
/// waits between them. Each line break: its line and its Enter, each looked at; then the last
/// line, Enter, a look.
fn typing_cost(text: &str) -> (u32, Duration) {
    let breaks = u32::try_from(text.matches('\n').count()).unwrap_or(u32::MAX);
    let parts = u32::try_from(text.chars().count() / PART).unwrap_or(u32::MAX);
    let waits = LINE_LOOK
        .saturating_mul(breaks.saturating_mul(2))
        .saturating_add(ENTER_AFTER.saturating_mul(2))
        .saturating_add(PART_GAP.saturating_mul(parts.saturating_mul(2)));
    (breaks.saturating_mul(2).saturating_add(3), waits)
}

/// Types `text` into `term` and presses Enter, if it may: nobody used the PC for `at_pc`
/// (none: not asked, for a test), the screen shows Claude Code's input line empty; Enter
/// only when the line then shows the text whole and the PC wasn't used.
fn type_checked(term: &impl Term, text: &str, at_pc: Option<Duration>) -> Typed {
    if at_pc.is_some_and(|wait| u128::from(crate::win::idle_ms()) < wait.as_millis()) {
        return Typed::InUse;
    }
    // A turn that runs can bring up a dialog any moment, which would take the rest of the
    // keys (a digit picks an option): none typed then, whatever the session list said. A
    // screen that can't be read says why, not that something else showed.
    let rows = match term.screen() {
        Ok(rows) => rows,
        Err(e) => return Typed::Failed(e.to_string()),
    };
    if screen::working(&rows) {
        return Typed::Busy;
    }
    // A dialog on the screen takes the keys (a digit picks an option), whatever else shows.
    if screen::dialog(&rows).is_some() {
        return Typed::Unseen;
    }
    let held = match screen::input_line(&rows) {
        Line::Empty => None,
        Line::Holds(held) => Some(held),
        Line::Unseen => return Typed::Unseen,
    };
    // All of it in the time it has, or nothing: cut off by its end, it would wait half typed.
    // A line that holds something: a key and Backspace more, each looked at (below).
    let (runs, waits) = typing_cost(text);
    let (runs, waits) = match held {
        Some(_) => (runs.saturating_add(2), waits.saturating_add(LINE_LOOK.saturating_mul(2))),
        None => (runs, waits),
    };
    if !term.in_time(runs, waits) {
        return Typed::Failed(crate::i18n::t("it would take too long to type, so nothing was typed").to_string());
    }
    let before = crate::win::last_input();
    let used = || at_pc.is_some() && crate::win::last_input() != before;
    let shows = |rows: &[String], text: &str| screen::dialog(rows).is_none() && screen::shows(rows, text);
    // A run of keys that failed: before any key went in, why; after, what was typed waits in
    // the input line, unsent (whatever the failed run says of its own keys).
    let failed = |e: std::io::Error, keyed: bool| if keyed { Typed::Unsent } else { Typed::Failed(e.to_string()) };
    // What the line holds may be the prompt Claude Code suggests after a turn, drawn faint (which a
    // console's screen doesn't tell from text): a key typed replaces it whole. A draft gets the
    // key where its cursor is, taken back with Backspace: nothing typed, as the draft says.
    let mut skip = 0;
    if let Some(held) = held {
        let Some(first) = text.chars().next().map(String::from) else { return Typed::Draft };
        match term.press_look(&[Key::Text(&first)], LINE_LOOK) {
            Ok(rows) if shows(&rows, &first) && !used() => skip = 1,
            Ok(rows) if shows(&rows, &first) => return Typed::Unsent,
            Ok(_) => {
                return match term.press_look(&[Key::Backspace], LINE_LOOK) {
                    Ok(rows) if screen::shows(&rows, &held) => Typed::Draft,
                    _ => Typed::Unsent,
                };
            }
            Err(e) => return Typed::Failed(e.to_string()),
        }
    }
    // Line by line. A line break as Claude Code takes one typed: a backslash, then Enter;
    // that Enter checked as the last one is (no dialog came up, the line shows what was typed,
    // the PC wasn't used), and afterwards the line must still hold it: broken, not sent.
    let lines: Vec<&str> = text.split('\n').collect();
    let last = lines.len().saturating_sub(1);
    let mut typed = String::new();
    let mut shown = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        if n > 0 {
            match term.press_look(&[Key::Enter], LINE_LOOK) {
                Ok(rows) if shows(&rows, &typed) => {}
                // The line is empty again: that Enter sent what was typed before it as a prompt.
                Ok(rows) if screen::dialog(&rows).is_none() && screen::input_line(&rows) == Line::Empty => {
                    return Typed::Failed(
                        crate::i18n::t(
                            "Enter for a line break sent the text before it as a prompt, so the rest wasn't typed",
                        )
                        .to_string(),
                    );
                }
                Ok(_) => return Typed::Unsent,
                Err(e) => return failed(e, true),
            }
            typed.push('\n');
        }
        typed.push_str(line);
        // The first line without what replaced a suggestion. The first run of keys is the
        // first line's: any later one comes after keys went in.
        let keys: String = line.chars().skip(if n == 0 { skip } else { 0 }).collect();
        let keyed_before = n > 0 || skip > 0;
        if n < last {
            let keyed = format!("{keys}\\");
            match term.press_look(&[Key::Text(&keyed)], LINE_LOOK) {
                Ok(rows) if shows(&rows, &format!("{typed}\\")) && !used() => {}
                Ok(_) => return Typed::Unsent,
                Err(e) => return failed(e, keyed_before),
            }
        } else {
            match term.press_look(&[Key::Text(&keys)], ENTER_AFTER) {
                Ok(rows) => shown = rows,
                Err(e) => return failed(e, keyed_before),
            }
        }
    }
    // Still no dialog: one that came up meanwhile would take Enter as its first option.
    if !shows(&shown, text) || used() {
        return Typed::Unsent;
    }
    // Sent, the line is empty again (or the session shows something else now). The text
    // still there: Enter went elsewhere (a suggestion list took it), it waits unsent.
    if let Err(e) = term.press(&[Key::Enter]) {
        return failed(e, true);
    }
    std::thread::sleep(ENTER_AFTER);
    // Another text there is no draft of the text's: a suggestion for the next prompt.
    match screen_after(term) {
        Ok(rows) if screen::shows(&rows, text) => Typed::Unsent,
        Ok(_) => Typed::Sent,
        Err(unread) => unread,
    }
}

/// The attached console's input and screen.
struct Console {
    input: std::fs::File,
    output: std::fs::File,
    /// When the helper is stopped: [`TYPE_TIMEOUT`] after it started (outside the helper,
    /// after the console was opened).
    until: Instant,
}

/// What a run of keys and a screen read take on a console, at most.
const CONSOLE_RUN: Duration = Duration::from_millis(10);
/// What a console's helper keeps of its time to spare: it started a moment before it timed
/// itself, and a text's parts are read between.
const CONSOLE_SPARE: Duration = Duration::from_secs(1);

/// Whether `runs` on a console, and `waits`, end within `left`, with [`CONSOLE_SPARE`].
fn console_fits(runs: u32, waits: Duration, left: Duration) -> bool {
    CONSOLE_RUN.saturating_mul(runs).saturating_add(waits).saturating_add(CONSOLE_SPARE) <= left
}

impl Console {
    /// The console this process is attached to, whatever its own stdin and stdout are.
    fn open() -> std::io::Result<Console> {
        let open = |name: &str| std::fs::OpenOptions::new().read(true).write(true).open(name);
        let start = HELPER_START.get().copied().unwrap_or_else(Instant::now);
        let until = start.checked_add(TYPE_TIMEOUT).unwrap_or(start);
        Ok(Console { input: open("CONIN$")?, output: open("CONOUT$")?, until })
    }

    fn handle(file: &std::fs::File) -> windows::Win32::Foundation::HANDLE {
        use std::os::windows::io::AsRawHandle;
        windows::Win32::Foundation::HANDLE(file.as_raw_handle())
    }

    /// Writes `records` into the console's input.
    fn write(&self, records: &[INPUT_RECORD]) -> std::io::Result<()> {
        let handle = Console::handle(&self.input);
        let mut left = records;
        while !left.is_empty() {
            let mut written = 0u32;
            // SAFETY: the console's input handle, open while `self` lives; the records are read
            // within their length.
            unsafe { WriteConsoleInputW(handle, left, &mut written) }.map_err(std::io::Error::other)?;
            if written == 0 {
                return Err(std::io::Error::other("the console took no input"));
            }
            left = left.get(written as usize..).unwrap_or_default();
        }
        Ok(())
    }

    /// Types `line` (no line break in it), in parts ([`PART`]); `guarded`, none after a dialog
    /// came up, which would take them (a digit picks an option).
    fn type_line(&self, line: &str, guarded: bool) -> std::io::Result<()> {
        let chars: Vec<char> = line.chars().collect();
        for (n, part) in chars.chunks(PART).enumerate() {
            if n > 0 {
                std::thread::sleep(PART_GAP);
                if guarded && self.rows().is_ok_and(|rows| screen::dialog(&rows).is_some()) {
                    return Err(std::io::Error::other(crate::i18n::t("a dialog came up while it typed")));
                }
            }
            self.write(&key_presses(&part.iter().collect::<String>()))?;
        }
        Ok(())
    }

    /// What the console shows now: its visible rows, top to bottom. Where the user scrolled a
    /// console window up, away from its cursor, the rows as high as its window that end at the
    /// last one written below the cursor instead ([`scrolled_view`]): what Claude Code shows
    /// now, not an old screen.
    fn rows(&self) -> std::io::Result<Vec<String>> {
        let handle = Console::handle(&self.output);
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        // SAFETY: the console's screen handle, open while `self` lives; a valid out-pointer.
        unsafe { GetConsoleScreenBufferInfo(handle, &mut info) }.map_err(std::io::Error::other)?;
        let view = info.srWindow;
        let width = usize::try_from(i32::from(view.Right) - i32::from(view.Left) + 1).unwrap_or(0);
        let mut cells = vec![0u16; width];
        let mut row = |y: i32| -> std::io::Result<String> {
            let y = i16::try_from(y).unwrap_or(i16::MAX);
            let mut read = 0u32;
            // SAFETY: as above; `cells` is written within its length.
            unsafe { ReadConsoleOutputCharacterW(handle, &mut cells, COORD { X: view.Left, Y: y }, &mut read) }
                .map_err(std::io::Error::other)?;
            let row = String::from_utf16_lossy(cells.get(..read as usize).unwrap_or_default());
            Ok(row.trim_end().to_string())
        };
        let (cursor, last) = (i32::from(info.dwCursorPosition.Y), i32::from(info.dwSize.Y) - 1);
        let (top, bottom) = scrolled_view((i32::from(view.Top), i32::from(view.Bottom)), cursor, last, |y| {
            row(y).is_ok_and(|r| !r.is_empty())
        });
        (top..=bottom).map(row).collect()
    }
}

/// The rows (`top`, `bottom`) to read of a console whose window shows rows `view` of its
/// buffer (its last row `last`), with its cursor on row `cursor`: the window itself, unless the
/// user scrolled it away from the cursor; then as many rows, ending at the last row with
/// something on it (`written`) up to a window's height below the cursor. Claude Code may keep
/// its cursor on its input line, above the line's other rows, its bottom rule and footer.
fn scrolled_view(view: (i32, i32), cursor: i32, last: i32, mut written: impl FnMut(i32) -> bool) -> (i32, i32) {
    let (top, bottom) = view;
    if (top..=bottom).contains(&cursor) {
        return view;
    }
    let height = bottom - top;
    let below = (cursor + height).min(last);
    let end = (cursor + 1..=below).rev().find(|&y| written(y)).unwrap_or(cursor);
    ((end - height).max(0), end)
}

impl Term for Console {
    fn screen(&self) -> std::io::Result<Vec<String>> {
        self.rows()
    }

    fn press(&self, keys: &[Key<'_>]) -> std::io::Result<()> {
        for key in keys {
            match key {
                Key::Text(text) => self.type_line(text, true)?,
                Key::Field(text) => self.type_line(text, false)?,
                Key::Enter => self.write(&enter())?,
                Key::Escape => self.write(&escape())?,
                Key::Up => self.write(&arrow(VK_UP))?,
                Key::Down => self.write(&arrow(VK_DOWN))?,
                Key::Left => self.write(&arrow(VK_LEFT))?,
                Key::Right => self.write(&arrow(VK_RIGHT))?,
                Key::Backspace => self.write(&backspace())?,
            }
        }
        Ok(())
    }

    fn in_time(&self, runs: u32, waits: Duration) -> bool {
        console_fits(runs, waits, self.until.saturating_duration_since(Instant::now()))
    }
}

/// A key press (`down`) or release of `unit` (a UTF-16 unit), as a console's input holds it.
fn key(unit: u16, virtual_key: u16, down: bool) -> INPUT_RECORD {
    INPUT_RECORD {
        EventType: KEY_EVENT as u16,
        Event: INPUT_RECORD_0 {
            KeyEvent: KEY_EVENT_RECORD {
                bKeyDown: down.into(),
                wRepeatCount: 1,
                wVirtualKeyCode: virtual_key,
                wVirtualScanCode: 0,
                uChar: KEY_EVENT_RECORD_0 { UnicodeChar: unit },
                dwControlKeyState: 0,
            },
        },
    }
}

/// The key presses that type `text` (each UTF-16 unit pressed and released; a character
/// beyond the BMP as its two halves, which the reading program joins).
fn key_presses(text: &str) -> Vec<INPUT_RECORD> {
    text.encode_utf16().flat_map(|u| [key(u, 0, true), key(u, 0, false)]).collect()
}

/// Esc, pressed and released.
fn escape() -> [INPUT_RECORD; 2] {
    const VK_ESCAPE: u16 = 0x1B;
    [key(0x1B, VK_ESCAPE, true), key(0x1B, VK_ESCAPE, false)]
}

/// The virtual key codes of the arrows.
const VK_LEFT: u16 = 0x25;
const VK_UP: u16 = 0x26;
const VK_RIGHT: u16 = 0x27;
const VK_DOWN: u16 = 0x28;

/// An arrow key (`virtual_key`), pressed and released: no character.
fn arrow(virtual_key: u16) -> [INPUT_RECORD; 2] {
    [key(0, virtual_key, true), key(0, virtual_key, false)]
}

/// Backspace, pressed and released.
fn backspace() -> [INPUT_RECORD; 2] {
    const VK_BACK: u16 = 0x08;
    [key(VK_BACK, VK_BACK, true), key(VK_BACK, VK_BACK, false)]
}

/// Enter, pressed and released.
fn enter() -> [INPUT_RECORD; 2] {
    const VK_RETURN: u16 = 0x0D;
    [key(u16::from(b'\r'), VK_RETURN, true), key(u16::from(b'\r'), VK_RETURN, false)]
}

/// Types `text` and Enter into the terminal of the Claude process `pid` (that started at
/// `started`), as if typed there, through the helper, if it may (see the module's documentation): what became of
/// it. On a thread of its own: it waits for the helper.
pub fn type_into(pid: u32, started: Option<u64>, text: &str) -> Typed {
    match run_helper(TYPE, pid, started, &[(TEXT_VAR, text)]) {
        Ok(said) => Typed::parse(&said),
        Err(typed) => typed,
    }
}

/// Reads the dialog the terminal of the Claude process `pid` (that started at `started`)
/// shows, through the helper: the dialog, or why not. On a thread of its own.
pub fn look_into(pid: u32, started: Option<u64>) -> Result<Dialog, Typed> {
    let said = run_helper(LOOK, pid, started, &[])?;
    match said.trim().split_once(' ') {
        Some((DIALOG, json)) => serde_json::from_str(json).map_err(|e| Typed::Failed(e.to_string())),
        _ => Err(Typed::parse(&said)),
    }
}

/// Answers the dialog the terminal of the Claude process `pid` (that started at `started`)
/// shows with `answer`, through the helper, if it may (see `answer_checked`): what became
/// of it ([`Typed::Sent`]: answered). On a thread of its own.
///
/// `here`: picked at the PC, so not held back while it's in use.
pub fn answer_into(pid: u32, started: Option<u64>, answer: &Answer, here: bool) -> Typed {
    let json = serde_json::to_string(answer).unwrap_or_default();
    let mode = if here { ANSWER_HERE } else { ANSWER };
    match run_helper(mode, pid, started, &[(ANSWER_VAR, &json)]) {
        Ok(said) => Typed::parse(&said),
        Err(typed) => typed,
    }
}

/// Starts the helper in `mode` for the console of `pid`, with `env`: what it wrote.
fn run_helper(mode: &str, pid: u32, started: Option<u64>, env: &[(&str, &str)]) -> Result<String, Typed> {
    let exe = std::env::current_exe().map_err(|e| Typed::Failed(e.to_string()))?;
    let (pid, started) = (pid.to_string(), started.unwrap_or(0).to_string());
    // In the app's language: what it writes is shown in it.
    let mut env = env.to_vec();
    env.push((LANG_VAR, lang_word(crate::i18n::choice())));
    let out = trayward_core::os::run_env(exe.as_os_str(), &[ARG, mode, &pid, &started], &env, TYPE_TIMEOUT)
        .map_err(|e| Typed::Failed(e.to_string()))?;
    helper_said(&out)
}

/// What a helper wrote, if it ended by itself. Stopped because it took too long, it wrote
/// nothing yet, which would read as gone: the session runs on, and a text may be half typed.
fn helper_said(out: &trayward_core::os::Output) -> Result<String, Typed> {
    if !out.complete {
        return Err(Typed::Failed(crate::i18n::t("it took too long").to_string()));
    }
    Ok(out.stdout_text())
}

/// Stops the turn the Claude process `pid` (that started at `started`) works on, through the
/// helper (see `stop_checked`): what became of it ([`Typed::Sent`]: stopped).
pub fn stop_into(pid: u32, started: Option<u64>) -> Typed {
    match run_helper(STOP, pid, started, &[]) {
        Ok(said) => Typed::parse(&said),
        Err(typed) => typed,
    }
}

/// A tmux pane in WSL that a session runs in: the distribution, the tmux server's socket and
/// the pane's id (`%3`). It works whatever terminal shows tmux (VS Code's WSL window too), and
/// while none does. Each look and each run of keys is one `wsl.exe` run of tmux there (about
/// 150 ms); a text goes in an environment variable, never on the command line.
pub struct Tmux {
    distro: String,
    socket: String,
    pane: String,
    /// When it stops: no run starts after it, and none goes on past it, so nothing is typed
    /// after the phone was told it failed (the job's own end, see [`target_of`]).
    until: Instant,
    /// The SHA-256 (hex) of what the checks read of the pane when it was last read, until keys
    /// went to it: keys go only while it still shows that (see [`TMUX_SCRIPT`]).
    seen: std::sync::Mutex<Option<String>>,
    /// How long its last read took: each run starts `wsl.exe` ([`Term::in_time`]).
    cost: std::sync::Mutex<Option<Duration>>,
}

/// What a run of [`TMUX_SCRIPT`] is taken to take before one was timed.
const TMUX_RUN: Duration = Duration::from_millis(300);

/// Whether `runs` that take `cost` each, and `waits`, end within `left`, with a quarter to spare.
fn fits(cost: Duration, runs: u32, waits: Duration, left: Duration) -> bool {
    let need = cost.saturating_mul(runs).saturating_add(waits);
    need.saturating_add(need / 4) <= left
}

/// Where a session's keys go: the console of a process on Windows (and that one's start
/// time), or a tmux pane in WSL.
pub enum Target {
    Console(u32, Option<u64>),
    Tmux(Tmux),
}

/// The environment variable a text reaches tmux in.
const TMUX_TEXT_VAR: &str = "TRAYWARD_TMUX_TEXT";

/// Inside the distribution: with tmux server socket `$1`, in pane `$2`, presses the keys
/// named after `$4` (`text`: the next part of the text of [`TMUX_TEXT_VAR`], which holds one
/// part a line, literally; `semi`: a semicolon, as its key code; `enter`, `escape`, `up`,
/// `down`, `left`, `right`, `bspace`; `gap`: a moment between a text's parts ([`PART_GAP`]), after which a pane that ends
/// as a dialog does takes no more keys: it writes `dialog` and ends, 8; `pause`: the moment
/// alone, between the parts of a text for a dialog's field), then, unless `$3` is `-`, waits `$3`
/// seconds and writes the SHA-256 of what the checks read of the pane (`v`, below) on a line,
/// and then what the pane shows. Before any key, the pane must be as its screen was read: not
/// in a mode (copy mode, scrolled back, where keys are tmux's commands), its window's panes not
/// synchronized (keys would go to all of them) and its input not off, else it writes `mode`
/// and ends (8); and, unless `$4` is `-`, showing what it showed when it was read, as far as
/// the checks read it, whose SHA-256 `$4` is (a dialog that came up since would take the keys),
/// else it writes `moved` and ends (8).
///
/// What the checks read (`v`): every row with something on it, but those below the last rule
/// (the input line's footer: a status line, hints, which change by themselves) only as one
/// each, and whether one says a turn runs (Esc stops it); unless the last row ends a dialog,
/// which is read whole.
const TMUX_SCRIPT: &str = r#"s=$1; t=$2; w=$3; g=$4; shift 4
r=$TRAYWARD_TMUX_TEXT
n='
'
v() {
  sed 's/[[:space:]]*$//' | grep -v '^$' | awk '
    { row[NR] = $0 }
    /^(╭|╰)?──────────(─)*(╮|╯)?$/ { last = NR }
    END {
      d = tolower(row[NR]) ~ /esc to cancel/
      for (i = 1; i <= NR; i++)
        if (d || i <= last) print row[i]
        else if (tolower(row[i]) ~ /esc to interrupt/) print "x"
        else print "-"
    }' | sha256sum
}
if [ $# -gt 0 ]; then
  m=$(tmux -S "$s" display-message -p -t "$t" '#{pane_in_mode}#{synchronize-panes}#{pane_input_off}') || exit 6
  [ "$m" = 000 ] || { echo mode; exit 8; }
  if [ "$g" != - ]; then
    h=$(tmux -S "$s" capture-pane -p -t "$t" | v) || exit 6
    [ "${h%% *}" = "$g" ] || { echo moved; exit 8; }
  fi
fi
for k in "$@"; do
  case $k in
    text) p=${r%%"$n"*}; r=${r#*"$n"}; tmux -S "$s" send-keys -t "$t" -l -- "$p" || exit 6;;
    gap) sleep 0.01
      l=$(tmux -S "$s" capture-pane -p -t "$t" | grep -v '^[[:space:]]*$' | tail -n 1)
      case $l in *[Ee]"sc to cancel"*) echo dialog; exit 8;; esac;;
    pause) sleep 0.01;;
    semi) tmux -S "$s" send-keys -t "$t" -H 3b || exit 6;;
    enter) tmux -S "$s" send-keys -t "$t" Enter || exit 6;;
    escape) tmux -S "$s" send-keys -t "$t" Escape || exit 6;;
    up) tmux -S "$s" send-keys -t "$t" Up || exit 6;;
    down) tmux -S "$s" send-keys -t "$t" Down || exit 6;;
    left) tmux -S "$s" send-keys -t "$t" Left || exit 6;;
    right) tmux -S "$s" send-keys -t "$t" Right || exit 6;;
    bspace) tmux -S "$s" send-keys -t "$t" BSpace || exit 6;;
    *) exit 7;;
  esac
done
[ "$w" = "-" ] && exit 0
sleep "$w"
c=$(tmux -S "$s" capture-pane -p -t "$t") || exit 6
h=$(printf '%s\n' "$c" | v)
printf '%s\n%s\n' "${h%% *}" "$c""#;

/// Inside the distribution: the terminals of the tmux clients that show pane `$2`'s session
/// (tmux server socket `$1`), one a line.
const CLIENTS_SCRIPT: &str = r#"tmux -S "$1" list-clients -t "$2" -F '#{client_tty}'"#;

/// `keys` as one run of [`TMUX_SCRIPT`]: its words, and the text its `text` words type, one
/// part a line. A text goes in parts of [`PART`] characters a moment apart, as on a console:
/// at once, a long one looks like a paste to Claude Code, which shows it folded away. Semicolons
/// at a part's end go as their key code: tmux takes an argument that ends in one as the end of
/// its command (and `\;` as `;`).
fn tmux_keys(keys: &[Key<'_>]) -> (Vec<&'static str>, String) {
    let (mut words, mut text) = (Vec::new(), String::new());
    for key in keys {
        match key {
            Key::Text(line) | Key::Field(line) => {
                // Between a field's parts only a moment: a dialog shows, the one it's for.
                let gap = if matches!(key, Key::Field(_)) { "pause" } else { "gap" };
                let chars: Vec<char> = line.chars().collect();
                for (n, part) in chars.chunks(PART).enumerate() {
                    if n > 0 {
                        words.push(gap);
                    }
                    let part: String = part.iter().collect();
                    let body = part.trim_end_matches(';');
                    if !body.is_empty() {
                        words.push("text");
                        text.push_str(body);
                        text.push('\n');
                    }
                    words.extend(std::iter::repeat_n("semi", part.len() - body.len()));
                }
            }
            Key::Enter => words.push("enter"),
            Key::Escape => words.push("escape"),
            Key::Up => words.push("up"),
            Key::Down => words.push("down"),
            Key::Left => words.push("left"),
            Key::Right => words.push("right"),
            Key::Backspace => words.push("bspace"),
        }
    }
    (words, text)
}

/// Whether `said` names a tmux pane ([`TTY_SCRIPT`]'s `tmux <socket> <pane>`): the socket an
/// absolute path of plain characters, the pane `%` and digits. They're passed to tmux as
/// arguments, never into a script.
fn tmux_target(said: &str) -> Option<(String, String)> {
    let (socket, pane) = said.strip_prefix("tmux ")?.rsplit_once(' ')?;
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"/._-".contains(&b);
    let socket_ok = socket.starts_with('/') && !socket.contains("..") && socket.bytes().all(plain);
    let pane_ok = pane.strip_prefix('%').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    (socket_ok && pane_ok).then(|| (socket.to_string(), pane.to_string()))
}

impl Tmux {
    fn new(distro: String, socket: String, pane: String, until: Instant) -> Self {
        Tmux { distro, socket, pane, until, seen: std::sync::Mutex::new(None), cost: std::sync::Mutex::new(None) }
    }

    /// What the pane showed when it was last read (none: keys went since, or not read).
    fn seen(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One run of [`TMUX_SCRIPT`]: `words`, `text`, and then the pane's rows after `wait`
    /// (none: not read). With `guard`, keys go only while the pane shows what it showed when
    /// it was last read.
    fn run(&self, words: &[&str], text: Option<&str>, wait: Option<Duration>, guard: bool) -> std::io::Result<String> {
        let failed = |why: &str| std::io::Error::other(why.to_string());
        let wsl = trayward_core::os::system_program("wsl.exe").ok_or_else(|| failed("wsl.exe"))?;
        let reads = wait.is_some();
        let wait = wait.map_or_else(|| "-".to_string(), |w| format!("{:.2}", w.as_secs_f64()));
        let moved = || failed(crate::i18n::t("its tmux pane changed before the keys went, so none was pressed"));
        // Guarded, but not read since keys went (or never): nothing to hold it to, so no keys.
        let seen = if guard { self.seen().clone().ok_or_else(moved)? } else { "-".to_string() };
        if !words.is_empty() {
            *self.seen() = None;
        }
        let mut args =
            vec!["-d", &self.distro, "-e", "sh", "-c", TMUX_SCRIPT, "sh", &self.socket, &self.pane, &wait, &seen];
        args.extend_from_slice(words);
        // The text into WSL by the environment (WSLENV), as it is: never on a command line.
        let wslenv = match std::env::var("WSLENV") {
            Ok(had) if !had.is_empty() => format!("{had}:{TMUX_TEXT_VAR}/u"),
            _ => format!("{TMUX_TEXT_VAR}/u"),
        };
        let env: Vec<(&str, &str)> = text.map(|t| vec![(TMUX_TEXT_VAR, t), ("WSLENV", &wslenv)]).unwrap_or_default();
        let time = left(self.until).ok_or_else(|| failed(crate::i18n::t("it took too long")))?;
        let began = Instant::now();
        let out = trayward_core::os::run_env(wsl.as_os_str(), &args, &env, time).map_err(|e| failed(&e))?;
        // A read alone (no keys, no wait), timed: what a run takes.
        if words.is_empty() && wait == "0.00" {
            *self.cost.lock().unwrap_or_else(PoisonError::into_inner) = Some(began.elapsed());
        }
        if !out.success {
            if out.stdout_text().trim() == "mode" {
                return Err(failed(crate::i18n::t(
                    "its tmux pane is scrolled back (copy mode) or synchronized with other panes",
                )));
            }
            if out.stdout_text().trim() == "moved" {
                return Err(moved());
            }
            if out.stdout_text().trim() == "dialog" {
                return Err(failed(crate::i18n::t("a dialog came up while it typed")));
            }
            let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(failed(if why.is_empty() { crate::i18n::t("tmux didn't take it") } else { &why }));
        }
        let said = out.stdout_text();
        if !reads {
            return Ok(said);
        }
        // Read: what the checks read of it, hashed, on a line of its own before the rows.
        let (hash, rows) = said.split_once('\n').unwrap_or((said.as_str(), ""));
        let hash = hash.trim();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(failed(crate::i18n::t("tmux didn't take it")));
        }
        *self.seen() = Some(hash.to_string());
        Ok(rows.to_string())
    }

    /// The run `keys` take, reading the pane after `wait` (none: not read): what it showed.
    /// It goes only while the pane shows what it showed when it was read (Esc alone, which
    /// stops a turn, goes anyway: the screen moves while one runs, and Esc picks nothing in a
    /// dialog).
    fn keys(&self, keys: &[Key<'_>], wait: Option<Duration>) -> std::io::Result<String> {
        let (words, text) = tmux_keys(keys);
        let guard = !matches!(keys, [Key::Escape]);
        self.run(&words, Some(text.as_str()).filter(|t| !t.is_empty()), wait, guard)
    }

    /// The terminals of the tmux clients that show this pane's session.
    fn clients(&self) -> Vec<String> {
        let Some(wsl) = trayward_core::os::system_program("wsl.exe") else { return Vec::new() };
        let args = ["-d", &self.distro, "-e", "sh", "-c", CLIENTS_SCRIPT, "sh", &self.socket, &self.pane];
        let out = trayward_core::os::run(wsl.as_os_str(), &args, WSL_TIMEOUT).map(|o| o.stdout_text());
        out.unwrap_or_default().lines().map(str::trim).filter(|t| linux_terminal(t)).map(str::to_string).collect()
    }
}

/// Rows as tmux writes a pane: one a line, without the spaces at their ends.
fn pane_rows(said: &str) -> Vec<String> {
    said.lines().map(|l| l.trim_end().to_string()).collect()
}

impl Term for Tmux {
    fn screen(&self) -> std::io::Result<Vec<String>> {
        self.run(&[], None, Some(Duration::ZERO), false).map(|said| pane_rows(&said))
    }

    fn press(&self, keys: &[Key<'_>]) -> std::io::Result<()> {
        self.keys(keys, None).map(|_| ())
    }

    fn press_look(&self, keys: &[Key<'_>], wait: Duration) -> std::io::Result<Vec<String>> {
        self.keys(keys, Some(wait)).map(|said| pane_rows(&said))
    }

    fn in_time(&self, runs: u32, waits: Duration) -> bool {
        let cost = self.cost.lock().unwrap_or_else(PoisonError::into_inner).unwrap_or(TMUX_RUN);
        fits(cost, runs, waits, self.until.saturating_duration_since(Instant::now()))
    }
}

/// Types `text` and Enter into `target`, if it may (see `type_checked`): what became of it.
/// On a thread of its own.
pub fn type_to(target: &Target, text: &str) -> Typed {
    match target {
        Target::Console(pid, started) => type_into(*pid, *started, text),
        Target::Tmux(tmux) => type_checked(tmux, text, Some(AT_PC)),
    }
}

/// The dialog `target` shows, or why not. On a thread of its own.
pub fn look_at(target: &Target) -> Result<Dialog, Typed> {
    match target {
        Target::Console(pid, started) => look_into(*pid, *started),
        Target::Tmux(tmux) => dialog_of(tmux)?.ok_or(Typed::NoDialog),
    }
}

/// Answers the dialog `target` shows with `answer`, if it may (see `answer_checked`; `here`:
/// picked at the PC, so not held back while it's in use). On a thread of its own.
pub fn answer_to(target: &Target, answer: &Answer, here: bool) -> Typed {
    match target {
        Target::Console(pid, started) => answer_into(*pid, *started, answer, here),
        Target::Tmux(tmux) => answer_checked(tmux, answer, (!here).then_some(AT_PC)),
    }
}

/// Stops the turn `target`'s session works on (see `stop_checked`). On a thread of its own.
pub fn stop_at(target: &Target) -> Typed {
    match target {
        Target::Console(pid, started) => stop_into(*pid, *started),
        Target::Tmux(tmux) => stop_checked(tmux),
    }
}

/// What keys were pressed for, so [`typed_why`] says what wasn't done in its words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// A text typed and sent.
    Text,
    /// A dialog's option picked.
    Answer,
    /// A turn stopped (Esc).
    Stop,
}

/// Why a text wasn't sent, a dialog not answered or a turn not stopped (`press`), for the
/// user (none: it was).
pub fn typed_why(press: Press, typed: &Typed) -> Option<String> {
    let t = |text| Some(crate::i18n::t(text).to_string());
    let text = press == Press::Text;
    match typed {
        Typed::Sent => None,
        Typed::Gone => t("The terminal of this session is gone: the session has ended."),
        Typed::InUse if text => t("The PC was in use a moment ago, so nothing was typed."),
        Typed::InUse => t("The PC was in use a moment ago, so nothing was pressed."),
        Typed::Draft if text => t("The session's input line holds a text already, so nothing was typed."),
        Typed::Draft => t("The session's input line holds a text, so nothing was pressed."),
        Typed::Unseen if text => t(
            "Claude Code's input line wasn't showing in the session's terminal (a question or menu in its place?), so nothing was typed.",
        ),
        Typed::Unseen => t("The session's terminal couldn't be read, so nothing was pressed."),
        Typed::Unsent => match press {
            Press::Text => {
                t("Typed, but not sent: the input line didn't show it whole, or the PC was used. It waits there.")
            }
            Press::Answer => t("The option's key was pressed, but the dialog is still there."),
            Press::Stop => t("Esc was pressed, but the turn still runs."),
        },
        Typed::NoDialog => t("The session shows no dialog that can be answered from a phone."),
        Typed::Changed => t("The session's dialog isn't the one the phone answered any more, so nothing was pressed."),
        Typed::Idle => t("The session showed no turn running, so nothing was pressed."),
        Typed::Busy => t("The session was working on a turn, so nothing was typed."),
        Typed::Unreachable => t(
            "Its terminal is in VS Code's WSL window, which Trayward can't type into or read. Started in tmux there, it can.",
        ),
        Typed::Failed(why) => Some(type_failed(why)),
    }
}

/// Why the text couldn't be typed, for the user.
fn type_failed(e: impl std::fmt::Display) -> String {
    crate::i18n::f("Couldn't type into the terminal: {0}", &[&e.to_string()])
}

/// Why the terminal couldn't be looked at, for the user.
fn look_failed(e: impl std::fmt::Display) -> String {
    crate::i18n::f("Couldn't look at the terminal: {0}", &[&e.to_string()])
}

/// Starts the helper (`exe`: Trayward itself) for the console of process `pid` and
/// reads what it found.
fn look(exe: &std::path::Path, pid: u32, code: Option<u32>, folder: Option<&str>) -> Result<Looked, String> {
    let (pid, code) = (pid.to_string(), code.unwrap_or(0).to_string());
    let args = [ARG, pid.as_str(), code.as_str(), folder.unwrap_or("")];
    // The helper brings VS Code's window to the front itself. Trayward may (it was
    // just clicked) and passes that on, to the helper alone; without it, the window
    // still comes to the front below, only the terminal in it might not get the focus.
    let allow = |helper: u32| {
        // SAFETY: a plain call.
        let _ = unsafe { AllowSetForegroundWindow(helper) };
    };
    let out = trayward_core::os::run_started(exe.as_os_str(), &args, &[], LOOK_TIMEOUT, allow).map_err(look_failed)?;
    // Stopped because it took too long: nothing found, the terminal may well be there.
    Ok(if out.complete { Looked::parse(&out.stdout_text()) } else { Looked::Nothing })
}

/// The window a helper named, if it is one (still).
fn window_of(handle: isize) -> Option<HWND> {
    let window = HWND(handle as *mut core::ffi::c_void);
    // SAFETY: a plain query; any value may be asked about.
    unsafe { IsWindow(Some(window)) }.as_bool().then_some(window)
}

/// Brings the terminal of the Claude process `pid` to the front, on its tab.
/// `cwd` is the session's folder (in VS Code, its window is looked at first).
pub fn switch_to(pid: u32, cwd: &str) -> Result<(), String> {
    // What VS Code calls the folder's window: its name, or the start of a custom title.
    let folder = (!cwd.is_empty())
        .then(|| crate::vscode::window_name(std::path::Path::new(cwd), crate::vscode::user_window_title().as_deref()));
    let vscode = vscode_ancestor(&crate::win::process_table(), pid);
    let exe = std::env::current_exe().map_err(look_failed)?;
    let window = match look(&exe, pid, vscode, folder.as_deref())? {
        Looked::Gone => {
            return Err(crate::i18n::t("The terminal of this session is gone: the session has ended.").to_string());
        }
        Looked::Nothing => None,
        Looked::Window(window) => window_of(window),
        // Remembered for when its title doesn't show next time.
        Looked::Terminal(window, number) => window_of(window).inspect(|w| remember(pid, *w, number)),
    };
    // In VS Code, but its title didn't show: where it was found before, else
    // at least the window named after the session's folder.
    let window = match (window, vscode) {
        (None, Some(code)) => from_memory(code, pid).or_else(|| folder_window(code, folder.as_deref())),
        (window, _) => window,
    };
    if window.is_none() && vscode.is_some() {
        return Err(
            crate::i18n::t("Couldn't find this session's terminal in VS Code. Is its terminal panel open?").into()
        );
    }
    let window =
        window.ok_or_else(|| crate::i18n::t("Couldn't find the terminal window of this session.").to_string())?;
    // SAFETY: plain window calls on a window that exists (it may close meanwhile: then they fail).
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        if !SetForegroundWindow(window).as_bool() {
            return Err(crate::i18n::t("Windows didn't let Trayward bring the terminal to the front.").into());
        }
    }
    Ok(())
}

/// The window showing the attached console, and whether it's Windows Terminal.
///
/// # Safety
/// The process must be attached to the console.
unsafe fn console_window() -> Option<(HWND, bool)> {
    // SAFETY: plain window queries; the caller attached the console.
    unsafe {
        let console = GetConsoleWindow();
        if console.is_invalid() {
            return None;
        }
        if class_name(console) != PSEUDO_CONSOLE {
            return IsWindowVisible(console).as_bool().then_some((console, false)); // a classic console window
        }
        // A terminal's pseudo console window (it counts as visible, but isn't
        // shown), owned by the terminal's window.
        let owner = GetWindow(console, GW_OWNER).ok()?;
        let root = GetAncestor(owner, GA_ROOT);
        let root = if root.is_invalid() { owner } else { root };
        Some((root, class_name(root) == WINDOWS_TERMINAL))
    }
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: the buffer's length is passed with it.
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(buf.get(..usize::try_from(n).unwrap_or(0)).unwrap_or_default())
}

/// Gives the attached console a unique title for as long as `find` runs
/// (the terminal shows it as its name), then puts the old one back. `None`
/// if the title couldn't be set.
///
/// # Safety
/// The process must be attached to the console.
unsafe fn with_marker<T>(find: impl FnOnce(&str) -> windows::core::Result<T>) -> Option<T> {
    // SAFETY: the caller attached the console.
    let mut old = unsafe { console_title() };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let marker = format!("Trayward {:08x}", nanos ^ std::process::id());
    // SAFETY: setting the attached console's title, put back below.
    if unsafe { SetConsoleTitleW(&HSTRING::from(marker.as_str())) }.is_err() {
        return None;
    }
    let found = find(&marker).ok();
    // Put back, unless the session has set a title of its own meanwhile (newer than the old one).
    // SAFETY: as above.
    if is_marker(&unsafe { console_title() }, &marker) {
        old.push(0);
        // SAFETY: a NUL-terminated title.
        let _ = unsafe { SetConsoleTitleW(windows::core::PCWSTR(old.as_ptr())) };
    }
    found
}

/// The longest console title read (UTF-16 units): a console keeps far shorter ones.
const TITLE_MAX: usize = 1 << 16;

/// The attached console's title, however long: read again into a buffer of its length when
/// the first one was too short for it.
///
/// # Safety
/// The process must be attached to the console.
unsafe fn console_title() -> Vec<u16> {
    let mut size = 1024;
    loop {
        let mut title = vec![0u16; size];
        // SAFETY: the buffer's length is passed with it; the caller attached the console.
        let len = unsafe { GetConsoleTitleW(&mut title) } as usize;
        // It says the title's whole length; a buffer too short holds what fits, and its end.
        if len < size || size >= TITLE_MAX {
            title.truncate(len.min(size.saturating_sub(1)));
            return title;
        }
        size = len.saturating_add(1).min(TITLE_MAX);
    }
}

/// Whether the console's `title` is still `marker`: only then is the old one put back.
fn is_marker(title: &[u16], marker: &str) -> bool {
    title.iter().copied().eq(marker.encode_utf16())
}

/// Waits for VS Code (process `code`) to name a terminal after `marker`: in
/// one of its windows, the terminal's text area is named
/// `Terminal 3, <title> …`. Focuses that terminal and returns its window.
fn find_in_vscode(code: u32, folder: Option<&str>, marker: &str) -> windows::core::Result<Option<(HWND, u32)>> {
    // SAFETY: COM on this thread (the caller's own thread), and UI Automation
    // calls on valid interfaces.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let automation = automation()?;
        let (cache, terminals) = terminal_query(&automation)?;
        // The window named after the session's folder most likely has the
        // terminal: only it at first (VS Code takes a moment to show the new
        // name), then all of them once (going through all takes seconds).
        let all = crate::win::windows_of(code);
        let likely: Vec<_> = all
            .iter()
            .filter(|(_, title)| folder.is_some_and(|f| crate::vscode::title_is(title, f)))
            .cloned()
            .collect();
        let start = Instant::now();
        let mut looked_at_all = false;
        while !looked_at_all {
            let windows = if start.elapsed() < LIKELY_FIRST && !likely.is_empty() {
                &likely
            } else {
                looked_at_all = true;
                &all
            };
            for (window, _) in windows.iter().cloned() {
                if past_deadline(HELPER_START.get()) {
                    return Ok(None);
                }
                let window = window.get();
                let Ok(root) = automation.ElementFromHandle(window) else { continue };
                let Ok(found) = root.FindAllBuildCache(TreeScope_Descendants, &terminals, &cache) else { continue };
                for i in 0..found.Length().unwrap_or(0) {
                    let Ok(e) = found.GetElement(i) else { continue };
                    let Some(number) =
                        e.CachedName().ok().and_then(|n| terminal_number(&n.display().to_string(), Some(marker)))
                    else {
                        continue;
                    };
                    bring_to_front(window);
                    show_terminal(&automation, &root, &e, number);
                    return Ok(Some((window, number)));
                }
            }
            if !looked_at_all {
                std::thread::sleep(Duration::from_millis(60));
            }
        }
        Ok(None)
    }
}

/// What finds VS Code's terminals: text areas and list entries, with their
/// type and name read along (UI Automation filters them itself: a VS Code
/// window has thousands of elements, and reading every one's name takes seconds).
///
/// # Safety
/// COM must be initialised on this thread.
unsafe fn terminal_query(
    automation: &IUIAutomation,
) -> windows::core::Result<(windows::Win32::UI::Accessibility::IUIAutomationCacheRequest, IUIAutomationCondition)> {
    use windows::Win32::System::Variant::VARIANT;
    // SAFETY: plain UI Automation calls on a valid interface.
    unsafe {
        let cache = automation.CreateCacheRequest()?;
        cache.AddProperty(UIA_ControlTypePropertyId)?;
        cache.AddProperty(UIA_NamePropertyId)?;
        let edits =
            automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_EditControlTypeId.0))?;
        let items = automation
            .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_ListItemControlTypeId.0))?;
        Ok((cache, automation.CreateOrCondition(&edits, &items)?))
    }
}

/// Shows terminal `number` (its element `e` was found in `root`): an entry
/// of the list of terminals is opened first; then its text area gets the focus.
///
/// # Safety
/// COM must be initialised on this thread; `e` was found with [`terminal_query`]'s cache.
unsafe fn show_terminal(
    automation: &IUIAutomation,
    root: &IUIAutomationElement,
    e: &IUIAutomationElement,
    number: u32,
) {
    // SAFETY: plain UI Automation calls on valid interfaces.
    unsafe {
        let is_entry = e.CachedControlType().is_ok_and(|t| t == UIA_ListItemControlTypeId);
        if !is_entry {
            // Its text area: focusing it is all it takes.
            let _ = e.SetFocus();
            return;
        }
        // An entry of the list: opened the way the list allows.
        let opened = e
            .GetCurrentPattern(UIA_SelectionItemPatternId)
            .and_then(|p| p.cast::<IUIAutomationSelectionItemPattern>())
            .and_then(|p| p.Select())
            .or_else(|_| {
                e.GetCurrentPattern(UIA_InvokePatternId)
                    .and_then(|p| p.cast::<IUIAutomationInvokePattern>())
                    .and_then(|p| p.Invoke())
            })
            .or_else(|_| {
                e.GetCurrentPattern(UIA_LegacyIAccessiblePatternId)
                    .and_then(|p| p.cast::<IUIAutomationLegacyIAccessiblePattern>())
                    .and_then(|p| p.DoDefaultAction())
            });
        if opened.is_err() {
            let _ = e.SetFocus();
        }
        // Now shown: its text area takes the focus.
        let Ok((cache, terminals)) = terminal_query(automation) else { return };
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(800) {
            if let Ok(found) = root.FindAllBuildCache(TreeScope_Descendants, &terminals, &cache) {
                for i in 0..found.Length().unwrap_or(0) {
                    let Ok(area) = found.GetElement(i) else { continue };
                    let is_area = area.CachedControlType().is_ok_and(|t| t == UIA_EditControlTypeId);
                    let named = area.CachedName().ok().and_then(|n| terminal_number(&n.display().to_string(), None));
                    if is_area && named == Some(number) {
                        let _ = area.SetFocus();
                        return;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(60));
        }
    }
}

/// Where each session's terminal in VS Code was found: the Claude process,
/// the window and the terminal's number. Kept while Trayward runs.
static FOUND: Mutex<Vec<(u32, isize, u32)>> = Mutex::new(Vec::new());

fn remember(pid: u32, window: HWND, number: u32) {
    let mut found = FOUND.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    found.retain(|(p, _, _)| *p != pid);
    found.push((pid, window.0 as isize, number));
    // A few dozen at most: sessions come and go.
    if found.len() > 64 {
        found.remove(0);
    }
}

/// The terminal of `pid` where it was found before, if its window is still
/// one of VS Code's (process `code`): brought to the front, the terminal shown.
fn from_memory(code: u32, pid: u32) -> Option<HWND> {
    let (window, number) = FOUND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(p, _, _)| *p == pid)
        .map(|(_, w, n)| (*w, *n))?;
    let window = crate::win::windows_of(code).into_iter().map(|(w, _)| w.get()).find(|w| w.0 as isize == window)?;
    bring_to_front(window);
    // SAFETY: COM on this thread, and UI Automation calls on valid interfaces.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let automation = automation().ok()?;
        let (cache, terminals) = terminal_query(&automation).ok()?;
        let root = automation.ElementFromHandle(window).ok()?;
        let found = root.FindAllBuildCache(TreeScope_Descendants, &terminals, &cache).ok()?;
        // Its text area if it's shown, else its entry in the list.
        let mut entry = None;
        for i in 0..found.Length().unwrap_or(0) {
            let Ok(e) = found.GetElement(i) else { continue };
            if e.CachedName().ok().and_then(|n| terminal_number(&n.display().to_string(), None)) != Some(number) {
                continue;
            }
            if e.CachedControlType().is_ok_and(|t| t == UIA_EditControlTypeId) {
                let _ = e.SetFocus();
                return Some(window);
            }
            entry = Some(e);
        }
        if let Some(e) = entry {
            show_terminal(&automation, &root, &e, number);
        }
    }
    Some(window)
}

/// The VS Code window (of process `code`) named after the session's folder, brought to the front.
fn folder_window(code: u32, folder: Option<&str>) -> Option<HWND> {
    let folder = folder?;
    let window =
        crate::win::windows_of(code).into_iter().find(|(_, title)| crate::vscode::title_is(title, folder))?.0.get();
    bring_to_front(window);
    Some(window)
}

/// How long only the window named after the session's folder is looked at
/// (VS Code takes a moment to show the new name), before all are, once.
const LIKELY_FIRST: Duration = Duration::from_millis(1500);

/// The number of the terminal VS Code names `name`: its text area
/// (`Terminal 3, <title> Run the command: …`) or its entry in the list of
/// terminals (`Terminal 3 <title>`). With `marker`, only if the title starts with it.
fn terminal_number(name: &str, marker: Option<&str>) -> Option<u32> {
    let rest = name.strip_prefix("Terminal ")?;
    let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    let number = rest.strip_suffix(after)?.parse().ok()?;
    let title = after.strip_prefix(", ").or_else(|| after.strip_prefix(' '))?;
    marker.is_none_or(|m| title.starts_with(m)).then_some(number)
}

/// Brings `window` to the front, restored if it was minimised.
fn bring_to_front(window: HWND) {
    // SAFETY: plain window calls (the window may close meanwhile: then they fail).
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window);
    }
}

/// Waits for the tab named `name` in `window` and selects it.
fn find_and_select(window: HWND, name: &str) -> windows::core::Result<bool> {
    // SAFETY: COM on this thread (the caller's own thread), and UI Automation
    // calls on valid interfaces.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let automation = automation()?;
        let root = automation.ElementFromHandle(window)?;
        let cache = automation.CreateCacheRequest()?;
        cache.AddProperty(UIA_ControlTypePropertyId)?;
        cache.AddProperty(UIA_NamePropertyId)?;
        // Only the tabs, filtered in Windows Terminal (asked every 40 ms).
        let tabs = automation.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &windows::Win32::System::Variant::VARIANT::from(UIA_TabItemControlTypeId.0),
        )?;
        let start = Instant::now();
        while start.elapsed() < TAB_WAIT && !past_deadline(HELPER_START.get()) {
            let found = root.FindAllBuildCache(TreeScope_Descendants, &tabs, &cache)?;
            for i in 0..found.Length()? {
                let e = found.GetElement(i)?;
                if e.CachedControlType()? == UIA_TabItemControlTypeId && e.CachedName()? == name {
                    let item: IUIAutomationSelectionItemPattern =
                        e.GetCurrentPattern(UIA_SelectionItemPatternId)?.cast()?;
                    item.Select()?;
                    return Ok(true);
                }
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        Ok(false)
    }
}

// ---------- sessions in WSL: their terminal's console on Windows ----------
//
// A session in WSL runs in a Linux terminal (`/dev/pts/N`) that a Windows console shows: the
// console of the `wsl.exe` (or a distribution's launcher) that started its shell, in a console
// window, Windows Terminal or VS Code. Typed into, that console's keys reach the Linux terminal;
// read, it shows what Claude Code draws there. Which console is found by a title: Trayward sets
// a marker as the Linux terminal's title (a control sequence written to it, which shows
// nothing), looks which of those consoles took it, and puts that console's title back. Found,
// it's kept by the session's distribution and Linux process, while that console's process lives.

/// The helper's first argument to read consoles' titles: `titles <pid>…`; it writes
/// `<pid>\t<title>` for each one it could attach to.
const TITLES: &str = "titles";
/// The helper's first argument to set a console's title: `set-title <pid>`, the title in
/// [`TITLE_VAR`].
const SET_TITLE: &str = "set-title";
/// The helper's environment variable with the title it sets.
const TITLE_VAR: &str = "TRAYWARD_TITLE";
/// How long a command in the distribution gets.
const WSL_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a command in the distribution gets, to end by `until`: [`WSL_TIMEOUT`] at most,
/// none when it's past.
fn left(until: Instant) -> Option<Duration> {
    Some(until.saturating_duration_since(Instant::now()).min(WSL_TIMEOUT)).filter(|d| !d.is_zero())
}

/// How long work that no phone waits for may take (the live view's answer, Go to session).
pub const LOCAL_TIME: Duration = Duration::from_secs(30);

/// Inside the distribution: whether process `$1` is still the one (its name `$3`, and its
/// start time `$2` in clock ticks, if known); with `$4` (keys are to go to it), `behind`
/// unless it's in front in its terminal (not stopped, its process group the terminal's
/// foreground one: not suspended with Ctrl+Z, another program started there after it); then
/// where its terminal is: `tmux <socket>
/// <pane>` if it runs in a tmux pane (its `TMUX` and `TMUX_PANE`, and that pane's terminal is
/// its own), else `vscode` if it runs under VS Code's server (a terminal of VS Code's WSL
/// window, which is no console on Windows), else its terminal (the first of its standard
/// files that is one). `gone` when it's not that process any more, or it has no terminal: a
/// failure to run it (WSL busy, too slow) is no answer, and never taken for one.
const TTY_SCRIPT: &str = r#"p=$1; s=$2; c=$3; k=$4
[ "$(cat /proc/$p/comm 2>/dev/null)" = "$c" ] || { echo gone; exit 0; }
t=$(sed 's/.*) //' /proc/$p/stat | cut -d' ' -f20)
[ -z "$s" ] || [ "$t" = "$s" ] || { echo gone; exit 0; }
if [ -n "$k" ]; then
  set -- $(sed 's/.*) //' /proc/$p/stat)
  case $1 in T|t) echo behind; exit 0;; esac
  [ "$3" = "$6" ] || { echo behind; exit 0; }
fi
e=$(tr '\0' '\n' < /proc/$p/environ 2>/dev/null)
m=$(printf '%s\n' "$e" | sed -n 's/^TMUX=\([^,]*\),.*/\1/p' | head -n 1)
n=$(printf '%s\n' "$e" | sed -n 's/^TMUX_PANE=//p' | head -n 1)
if [ -n "$m" ] && [ -n "$n" ] && [ -S "$m" ]; then
  y=$(tmux -S "$m" display-message -p -t "$n" '#{pane_tty}' 2>/dev/null)
  for f in 0 1 2; do
    [ -n "$y" ] && [ "$(readlink /proc/$p/fd/$f)" = "$y" ] && { echo "tmux $m $n"; exit 0; }
  done
fi
q=$p
for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16; do
  q=$(sed 's/.*) //' /proc/$q/stat 2>/dev/null | cut -d' ' -f2)
  [ -n "$q" ] && [ "$q" -gt 1 ] || break
  case "$(tr '\0' ' ' < /proc/$q/cmdline 2>/dev/null)" in *.vscode-server/*) echo vscode; exit 0;; esac
done
for f in 0 1 2; do
  case "$(readlink /proc/$p/fd/$f)" in /dev/pts/*) readlink /proc/$p/fd/$f; exit 0;; esac
done
echo gone"#;
/// Inside the distribution: terminal `$1`'s title to `$2` (OSC 0, which shows nothing), its
/// title before kept on the terminal's stack of titles, where it has one (xterm's, VTE's; others
/// ignore it).
const MARK_SCRIPT: &str = r#"printf '\033[22;0t\033]0;%s\007' "$2" > "$1""#;
/// Inside the distribution: terminal `$1`'s title back from its stack where it has one, else
/// none ([`MARK_SCRIPT`]).
const UNMARK_SCRIPT: &str = r#"printf '\033]0;\007\033[23;0t' > "$1""#;
/// How long putting a terminal's title back gets.
const UNMARK_TIME: Duration = Duration::from_secs(5);

/// The consoles found for sessions in WSL, by Linux process: the Windows process attached
/// to it, and that one's start time. Only what the lookup found: the process is checked
/// again each time ([`target_of`]).
static WSL_CONSOLES: Mutex<Option<HashMap<WslProcess, (u32, u64)>>> = Mutex::new(None);

/// A process in WSL: its distribution, its process id there and its start time (another
/// process that gets the id later is another key).
type WslProcess = (String, u32, u64);

/// How many processes the caches keep: more, and they start afresh (sessions come and go).
const WSL_KEPT: usize = 256;

/// Whether a session in WSL can be reached, as last found out.
#[derive(Clone, Copy)]
struct Reach {
    /// Yes (a console on Windows or a tmux pane), no (VS Code's WSL window, a terminal no
    /// console shows, or it ended), or being found out (none).
    known: Option<bool>,
    /// When it's found out again: after a failure (WSL slow or busy), in a while.
    again: Option<Instant>,
    /// No console on Windows showed its terminal's marker (until `again`).
    nowhere: bool,
}

/// Whether sessions in WSL can be reached, by process.
static WSL_REACH: std::sync::LazyLock<Mutex<HashMap<WslProcess, Reach>>> = std::sync::LazyLock::new(Mutex::default);

fn reach() -> std::sync::MutexGuard<'static, HashMap<WslProcess, Reach>> {
    WSL_REACH.lock().unwrap_or_else(PoisonError::into_inner)
}

/// After a failed look whether a session can be reached, when it's looked again.
const REACH_RETRY: Duration = Duration::from_secs(60);

/// Whether `place`'s terminal can be typed into and read: a session on Windows can; one in
/// WSL if it runs in tmux or isn't in VS Code's WSL window (and its start time is known, to
/// tell it from a process that gets its id later). Not known yet: none, and it's found out
/// on a thread of its own (once per session process, again a while after a failure), for
/// the next time it's asked.
pub fn reachable(place: &Place) -> Option<bool> {
    let Place::Wsl(distro, pid, started) = place else { return Some(true) };
    let Some(started) = *started else { return Some(false) };
    let key = (distro.clone(), *pid, started);
    let mut known = reach();
    if let Some(r) = known.get(&key).filter(|r| r.again.is_none_or(|at| Instant::now() < at)) {
        return r.known;
    }
    if known.len() >= WSL_KEPT {
        known.clear();
    }
    known.insert(key.clone(), Reach { known: None, again: None, nowhere: false });
    drop(known);
    let (distro, pid) = (distro.clone(), *pid);
    std::thread::spawn(move || {
        let found = resolve(&distro, pid, Some(started), "claude", false, Instant::now() + WSL_TIMEOUT);
        reach().insert(key, reach_of(&found));
    });
    None
}

/// Whether a session in WSL can be reached, by where its terminal was found: for good, but
/// after a failure (WSL slow or busy), found out again in a while.
fn reach_of(found: &Result<Resolved, Typed>) -> Reach {
    let (known, again) = match found {
        Ok(Resolved::Tty(_) | Resolved::Tmux(..)) => (Some(true), None),
        Ok(Resolved::VsCode) | Err(Typed::Gone) => (Some(false), None),
        Err(_) => (Some(false), Some(Instant::now() + REACH_RETRY)),
    };
    Reach { known, again, nowhere: false }
}

/// After no console showed a terminal's marker, when it's looked for again: each look writes
/// the marker into that terminal's title.
const NOWHERE_RETRY: Duration = Duration::from_secs(5 * 60);

/// Where a session's Claude Code runs, as Trayward reaches its terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// On Windows: its process, and that one's start time.
    Windows(u32, Option<u64>),
    /// In WSL: the distribution, its Linux process and that one's start time (clock ticks).
    Wsl(String, u32, Option<u64>),
}

/// Where the keys for `place`'s session go: its console on Windows, or, in WSL, the tmux pane
/// it runs in or the console its terminal is (found once, [`console_for_tty`], and kept while
/// that process lives). In WSL the process is checked each time (that it's still Claude Code
/// started then), the start time must be known, and keys go nowhere after `until` (when the
/// phone is told it failed): a console's helper, which types for up to [`TYPE_TIMEOUT`], only
/// starts in time to end by then. On a thread of its own: finding it runs `wsl.exe` and the
/// helper.
pub fn target_of(place: &Place, until: Instant) -> Result<Target, Typed> {
    target_for(place, until, true)
}

/// [`target_of`]; with `keys`, keys are to go to it, so in WSL Claude Code must be the program
/// in front in its terminal (switching to it presses none).
fn target_for(place: &Place, until: Instant, keys: bool) -> Result<Target, Typed> {
    let too_late = || Typed::Failed(crate::i18n::t("it took too long").to_string());
    let in_time = |win: u32, started: Option<u64>| {
        let ends = Instant::now().checked_add(TYPE_TIMEOUT);
        if ends.is_some_and(|ends| ends <= until) { Ok(Target::Console(win, started)) } else { Err(too_late()) }
    };
    let (distro, pid, started) = match place {
        Place::Windows(pid, started) => return in_time(*pid, *started),
        Place::Wsl(distro, pid, Some(started)) => (distro, *pid, *started),
        Place::Wsl(..) => return Err(Typed::Gone),
    };
    let key = (distro.clone(), pid, started);
    match resolve(distro, pid, Some(started), "claude", keys, until)? {
        Resolved::Tmux(socket, pane) => Ok(Target::Tmux(Tmux::new(distro.clone(), socket, pane, until))),
        Resolved::VsCode => {
            reach().insert(key, Reach { known: Some(false), again: None, nowhere: false });
            Err(Typed::Unreachable)
        }
        Resolved::Tty(tty) => {
            let consoles = || WSL_CONSOLES.lock().unwrap_or_else(PoisonError::into_inner);
            let kept = || {
                let kept = consoles().as_ref().and_then(|m| m.get(&key).copied());
                kept.filter(|&(win, s)| crate::win::process_start_time(win) == Some(s))
            };
            if let Some((win, win_started)) = kept() {
                return in_time(win, Some(win_started));
            }
            // One lookup at a time for this terminal (the live view's look and a phone's job may
            // come together): another one's marker would be taken for its title. What the one
            // before found, or found missing, holds.
            let lookup = tty_lookup(distro, &tty);
            let _one = lookup.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((win, win_started)) = kept() {
                return in_time(win, Some(win_started));
            }
            if reach().get(&key).is_some_and(|r| r.nowhere && r.again.is_some_and(|at| Instant::now() < at)) {
                return Err(not_shown());
            }
            let (win, win_started) = match find_console(distro, &tty, &titles, &set_title, until) {
                Ok(found) => found,
                // No console shows it (a terminal of WSLg, ssh into WSL, screen): no keys go to
                // it, nor markers into its title, for a while.
                Err(NoConsole::Nowhere) => {
                    let again = Some(Instant::now() + NOWHERE_RETRY);
                    reach().insert(key, Reach { known: Some(false), again, nowhere: true });
                    return Err(not_shown());
                }
                Err(NoConsole::Failed(typed)) => return Err(typed),
            };
            let mut kept = consoles();
            let map = kept.get_or_insert_with(HashMap::new);
            if map.len() >= WSL_KEPT {
                map.clear();
            }
            map.insert(key, (win, win_started));
            drop(kept);
            in_time(win, Some(win_started))
        }
    }
}

/// The console `place`'s terminal is shown in, on Windows, to switch to it: a process attached
/// to it, and that one's start time. A session in tmux: the console of a tmux client that shows
/// its pane's session. It presses no keys, so a Claude Code in the background there (Ctrl+Z)
/// is switched to as well. On a thread of its own.
pub fn console_of(place: &Place) -> Result<(u32, Option<u64>), Typed> {
    match target_for(place, Instant::now() + LOCAL_TIME, false)? {
        Target::Console(pid, started) => Ok((pid, started)),
        Target::Tmux(tmux) => {
            let not_found = || Typed::Failed(crate::i18n::t("its terminal on Windows wasn't found").to_string());
            let found = tmux
                .clients()
                .iter()
                .find_map(|tty| console_for_tty(&tmux.distro, tty, &titles, &set_title, tmux.until).ok());
            found.map(|(win, started)| (win, Some(started))).ok_or_else(not_found)
        }
    }
}

/// Where a terminal in WSL is ([`TTY_SCRIPT`]).
#[derive(Debug, PartialEq, Eq)]
enum Resolved {
    /// A Linux terminal (`/dev/pts/N`), a console on Windows shows it, if any.
    Tty(String),
    /// A tmux pane: the server's socket, the pane's id.
    Tmux(String, String),
    /// A terminal of VS Code's WSL window.
    VsCode,
}

/// Runs `script` in WSL distribution `distro` with `args`, to end by `until`: what it wrote.
fn wsl_sh(distro: &str, script: &str, args: &[&str], until: Instant) -> Result<String, Typed> {
    let not_found = || Typed::Failed(crate::i18n::t("its terminal on Windows wasn't found").to_string());
    let time = left(until).ok_or_else(|| Typed::Failed(crate::i18n::t("it took too long").to_string()))?;
    let wsl = trayward_core::os::system_program("wsl.exe").ok_or_else(not_found)?;
    let mut all = vec!["-d", distro, "-e", "sh", "-c", script, "sh"];
    all.extend_from_slice(args);
    let out = trayward_core::os::run(wsl.as_os_str(), &all, time).map_err(Typed::Failed)?;
    wsl_said(&out)
}

/// What a command in WSL wrote, if it ran to its end. Stopped because it took too long, or
/// not run (`wsl.exe` failed: WSL starting or busy), it failed: never a terminal that's gone,
/// which the scripts say themselves.
fn wsl_said(out: &trayward_core::os::Output) -> Result<String, Typed> {
    if !out.complete {
        return Err(Typed::Failed(crate::i18n::t("it took too long").to_string()));
    }
    if !out.success {
        // wsl.exe writes its own errors in UTF-16: its zeros dropped, they read in ASCII at least.
        let words =
            |b: &[u8]| String::from_utf8_lossy(b).replace('\0', "").split_whitespace().collect::<Vec<_>>().join(" ");
        let why = [words(&out.stderr), words(&out.stdout)].into_iter().find(|w| !w.is_empty());
        return Err(Typed::Failed(why.unwrap_or_else(|| crate::i18n::t("WSL didn't run it").to_string())));
    }
    Ok(out.stdout_text())
}

/// Where the terminal of process `pid` (named `comm`, started at `started`) in WSL
/// distribution `distro` is, found by `until`; gone if it's not that process any more. With
/// `keys` (they're to go to it), it must be the program in front in its terminal.
fn resolve(
    distro: &str,
    pid: u32,
    started: Option<u64>,
    comm: &str,
    keys: bool,
    until: Instant,
) -> Result<Resolved, Typed> {
    let (pid, started) = (pid.to_string(), started.map(|s| s.to_string()).unwrap_or_default());
    let keys = if keys { "keys" } else { "" };
    resolved(&wsl_sh(distro, TTY_SCRIPT, &[&pid, &started, comm, keys], until)?)
}

/// Where [`TTY_SCRIPT`] said the terminal is.
fn resolved(said: &str) -> Result<Resolved, Typed> {
    let said = said.trim();
    if said == "gone" {
        return Err(Typed::Gone);
    }
    if said == "behind" {
        return Err(Typed::Failed(
            crate::i18n::t(
                "Claude Code isn't the program in front in its terminal (suspended with Ctrl+Z, or another one runs there)",
            )
            .to_string(),
        ));
    }
    if said == "vscode" {
        return Ok(Resolved::VsCode);
    }
    if let Some((socket, pane)) = tmux_target(said) {
        return Ok(Resolved::Tmux(socket, pane));
    }
    if linux_terminal(said) {
        return Ok(Resolved::Tty(said.to_string()));
    }
    // Not an answer of the script's: found out again later.
    Err(Typed::Failed(crate::i18n::t("its terminal on Windows wasn't found").to_string()))
}

/// Finds the console of the terminal process `pid` (named `comm`, started at `started`) runs
/// in, in WSL distribution `distro` (in tmux: that of a client showing it). `titles` reads
/// consoles' titles and `set_title` sets one's ([`titles`], [`set_title`]: through the helper).
#[cfg(test)]
fn find_wsl_console(
    distro: &str,
    pid: u32,
    started: Option<u64>,
    comm: &str,
    titles: &dyn Fn(&[u32]) -> HashMap<u32, String>,
    set_title: &dyn Fn(u32, &str),
) -> Result<(u32, u64), Typed> {
    let not_found = || Typed::Failed(crate::i18n::t("its terminal on Windows wasn't found").to_string());
    let until = Instant::now() + LOCAL_TIME;
    match resolve(distro, pid, started, comm, false, until)? {
        Resolved::VsCode => Err(Typed::Unreachable),
        Resolved::Tty(tty) => console_for_tty(distro, &tty, titles, set_title, until),
        Resolved::Tmux(socket, pane) => {
            let tmux = Tmux::new(distro.to_string(), socket, pane, until);
            let found =
                tmux.clients().iter().find_map(|tty| console_for_tty(distro, tty, titles, set_title, until).ok());
            found.ok_or_else(not_found)
        }
    }
}

/// Why the console of a Linux terminal wasn't found.
#[derive(Debug, PartialEq, Eq)]
enum NoConsole {
    /// No console on Windows showed its marker: none shows it (a terminal of WSLg, ssh into
    /// WSL, screen), or none Trayward can attach to.
    Nowhere,
    /// Something else, and what: the terminal gone, WSL slow or busy, out of time.
    Failed(Typed),
}

/// A terminal's console wasn't found, as the user hears it.
fn not_shown() -> Typed {
    Typed::Failed(crate::i18n::t("its terminal on Windows wasn't found").to_string())
}

/// What a Linux terminal's console is looked for under: one lookup at a time, as each sets its
/// own marker as the title.
type Lookup = std::sync::Arc<Mutex<()>>;

/// Each Linux terminal's [`Lookup`], by distribution and terminal.
static TTY_LOOKUPS: std::sync::LazyLock<Mutex<HashMap<(String, String), Lookup>>> =
    std::sync::LazyLock::new(Mutex::default);

/// The lock the console of terminal `tty` in `distro` is looked for under.
fn tty_lookup(distro: &str, tty: &str) -> Lookup {
    let mut all = TTY_LOOKUPS.lock().unwrap_or_else(PoisonError::into_inner);
    if all.len() >= WSL_KEPT {
        // Those no lookup holds now.
        all.retain(|_, lock| std::sync::Arc::strong_count(lock) > 1);
    }
    all.entry((distro.to_string(), tty.to_string())).or_default().clone()
}

/// Finds the console on Windows that shows Linux terminal `tty` of WSL distribution `distro`
/// ([`find_console`]), one lookup at a time for that terminal.
fn console_for_tty(
    distro: &str,
    tty: &str,
    titles: &dyn Fn(&[u32]) -> HashMap<u32, String>,
    set_title: &dyn Fn(u32, &str),
    until: Instant,
) -> Result<(u32, u64), Typed> {
    let lookup = tty_lookup(distro, tty);
    let _one = lookup.lock().unwrap_or_else(PoisonError::into_inner);
    find_console(distro, tty, titles, set_title, until).map_err(|e| match e {
        NoConsole::Nowhere => not_shown(),
        NoConsole::Failed(typed) => typed,
    })
}

/// Finds the console on Windows that shows Linux terminal `tty` of WSL distribution `distro`:
/// see the section's comment. Its caller holds the terminal's lookup ([`tty_lookup`]).
fn find_console(
    distro: &str,
    tty: &str,
    titles: &dyn Fn(&[u32]) -> HashMap<u32, String>,
    set_title: &dyn Fn(u32, &str),
    until: Instant,
) -> Result<(u32, u64), NoConsole> {
    if !linux_terminal(tty) {
        return Err(NoConsole::Failed(Typed::Gone));
    }
    // The consoles it may be in: those of the programs WSL starts a terminal's shell through.
    let table = crate::win::process_table();
    let candidates: Vec<u32> = table.iter().filter(|(_, e)| wsl_host(&e.exe, distro)).map(|(p, _)| *p).collect();
    if candidates.is_empty() {
        return Err(NoConsole::Nowhere);
    }
    let before = titles(&candidates);
    let mut bytes = [0u8; 8];
    trayward_core::os::random(&mut bytes).map_err(|e| NoConsole::Failed(Typed::Failed(e)))?;
    let marker = format!("Trayward {}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>());
    wsl_sh(distro, MARK_SCRIPT, &[tty, &marker], until).map_err(NoConsole::Failed)?;
    let looked = Instant::now();
    let Some(win) = marked_console(&candidates, &marker, &table, titles, until) else {
        // Out of time before the marker had its while: whether a console shows it isn't known.
        let waited = looked.elapsed() >= TAB_WAIT;
        // Not found: the terminal's own title back where it keeps one, else none rather than
        // the marker. Even past the job's time: it's no key.
        let _ = wsl_sh(distro, UNMARK_SCRIPT, &[tty], Instant::now() + UNMARK_TIME);
        if !waited {
            return Err(NoConsole::Failed(Typed::Failed(crate::i18n::t("it took too long").to_string())));
        }
        return Err(NoConsole::Nowhere);
    };
    // Its title back: Claude Code sets its own again as it goes. Not read before (the helper
    // couldn't attach then): none rather than the marker.
    set_title(win, before.get(&win).map_or("", String::as_str));
    let win_started = crate::win::process_start_time(win).ok_or_else(|| NoConsole::Failed(not_shown()))?;
    Ok((win, win_started))
}

/// How often the consoles' titles are read while the marker is on its way.
const MARK_GAP: Duration = Duration::from_millis(100);

/// Which of `candidates` (in process table `table`) shows `marker` as its console's title. It
/// gets there a moment after it was written, through WSL's relay: looked for up to [`TAB_WAIT`]
/// (by `until`). Several processes share a console (wsl.exe starts itself again in it): the
/// first that isn't another's child among them.
fn marked_console(
    candidates: &[u32],
    marker: &str,
    table: &HashMap<u32, crate::win::ProcEntry>,
    titles: &dyn Fn(&[u32]) -> HashMap<u32, String>,
    until: Instant,
) -> Option<u32> {
    let start = Instant::now();
    loop {
        let marked: Vec<u32> = titles(candidates).into_iter().filter(|(_, t)| t == marker).map(|(p, _)| p).collect();
        let topmost = marked.iter().copied().find(|p| table.get(p).is_none_or(|e| !marked.contains(&e.parent)));
        if let Some(win) = topmost.or_else(|| marked.first().copied()) {
            return Some(win);
        }
        if start.elapsed() >= TAB_WAIT || Instant::now() >= until {
            return None;
        }
        std::thread::sleep(MARK_GAP);
    }
}

/// Whether `tty` is a Linux pseudo terminal's path (`/dev/pts/<n>`): the one place the
/// marker is written to.
fn linux_terminal(tty: &str) -> bool {
    tty.strip_prefix("/dev/pts/").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether a process named `exe` may hold a WSL terminal's console for distribution `distro`:
/// `wsl.exe`, `bash.exe`, or the distribution's own launcher (`ubuntu.exe`, `ubuntu2204.exe`).
fn wsl_host(exe: &str, distro: &str) -> bool {
    let exe = exe.to_ascii_lowercase();
    let name: String = distro.chars().take_while(char::is_ascii_alphabetic).collect::<String>().to_ascii_lowercase();
    exe == "wsl.exe" || exe == "bash.exe" || (!name.is_empty() && exe.starts_with(&name) && exe.ends_with(".exe"))
}

/// The titles of the consoles processes `pids` are attached to, through the helper.
fn titles(pids: &[u32]) -> HashMap<u32, String> {
    let pids: Vec<String> = pids.iter().map(u32::to_string).collect();
    let mut args = vec![ARG, TITLES];
    args.extend(pids.iter().map(String::as_str));
    run_titles(&args, &[])
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .filter_map(|(p, t)| Some((p.parse().ok()?, t.to_string())))
        .collect()
}

/// Sets the title of the console process `pid` is attached to, through the helper.
fn set_title(pid: u32, title: &str) {
    let pid = pid.to_string();
    run_titles(&[ARG, SET_TITLE, &pid], &[(TITLE_VAR, title)]);
}

/// Runs the helper with `args` and `env`: what it wrote (nothing if it couldn't run).
fn run_titles(args: &[&str], env: &[(&str, &str)]) -> String {
    let Ok(exe) = std::env::current_exe() else { return String::new() };
    trayward_core::os::run_env(exe.as_os_str(), args, env, TYPE_TIMEOUT).map(|o| o.stdout_text()).unwrap_or_default()
}

/// The helper that reads consoles' titles (`pids`) or sets one's ([`TITLE_VAR`]): attaches
/// to each in turn and writes `<pid>\t<title>` for those it read.
fn title_helper(set: bool, pids: &[String]) -> i32 {
    use std::io::Write;
    use std::os::windows::io::AsHandle;
    let out = std::io::stdout().as_handle().try_clone_to_owned().map(std::fs::File::from);
    let title = std::env::var(TITLE_VAR).unwrap_or_default();
    let pids: Vec<u32> = pids.iter().filter_map(|p| p.parse().ok()).collect();
    let mut lines = String::new();
    if set {
        for &pid in &pids {
            write_title(pid, &title);
        }
    } else {
        for (pid, text) in read_titles(&pids) {
            lines.push_str(&format!("{pid}\t{}\n", text.replace(['\t', '\n', '\r'], " ")));
        }
    }
    if let Ok(mut out) = out {
        let _ = out.write_all(lines.as_bytes());
    }
    0
}

/// The titles of the consoles `pids` are attached to: this process attaches to each in turn
/// (the helper's to do, never Trayward's own).
fn read_titles(pids: &[u32]) -> HashMap<u32, String> {
    let mut titles = HashMap::new();
    for &pid in pids {
        // SAFETY: attaching to and detaching from another process's console and reading its
        // title; this process does nothing else meanwhile.
        unsafe {
            let _ = FreeConsole();
            if AttachConsole(pid).is_err() {
                continue;
            }
            let _ = SetConsoleCtrlHandler(Some(console_event), true);
            titles.insert(pid, String::from_utf16_lossy(&console_title()));
            let _ = FreeConsole();
        }
    }
    titles
}

/// Sets the title of the console `pid` is attached to (as [`read_titles`]).
fn write_title(pid: u32, title: &str) {
    // SAFETY: as in read_titles, setting the title instead.
    unsafe {
        let _ = FreeConsole();
        if AttachConsole(pid).is_ok() {
            let _ = SetConsoleCtrlHandler(Some(console_event), true);
            let _ = SetConsoleTitleW(&HSTRING::from(title));
            let _ = FreeConsole();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::ProcEntry;
    use std::collections::HashMap;
    use windows::Win32::System::Console::ATTACH_PARENT_PROCESS;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DispatchMessageW, GetMessageW, MSG, PostThreadMessageW, WINDOW_EX_STYLE, WM_QUIT,
        WS_OVERLAPPED,
    };
    use windows::core::w;

    fn table(rows: &[(u32, u32, &str)]) -> HashMap<u32, ProcEntry> {
        rows.iter().map(|&(pid, parent, exe)| (pid, ProcEntry { parent, exe: exe.into() })).collect()
    }

    /// The text as key presses, each pressed and released; Enter on its own.
    #[test]
    fn types_text_as_key_presses() {
        let units = |records: &[INPUT_RECORD]| -> Vec<(u16, u16, bool)> {
            records
                .iter()
                .map(|r| {
                    // SAFETY: only key events are made here.
                    let k = unsafe { r.Event.KeyEvent };
                    // SAFETY: as made.
                    (unsafe { k.uChar.UnicodeChar }, k.wVirtualKeyCode, k.bKeyDown.as_bool())
                })
                .collect()
        };
        let a = units(&key_presses("aé🎉"));
        assert_eq!(a.len(), 8, "a, é and the emoji's two halves, each down and up");
        assert_eq!(a[..4], [(0x61, 0, true), (0x61, 0, false), (0xE9, 0, true), (0xE9, 0, false)]);
        assert_eq!((a[4].0, a[6].0), (0xD83C, 0xDF89));
        assert!(key_presses("").is_empty());
        assert_eq!(units(&enter()), [(13, 0x0D, true), (13, 0x0D, false)]);
        assert!(key_presses("x").iter().all(|r| r.EventType == KEY_EVENT as u16));
    }

    /// Types into a real console: a Node program reading it raw, as Claude Code does, and
    /// showing an input line as Claude Code draws it, gets the text, then Enter on its own
    /// (not as part of a paste), once the line shows it; into a line that holds a draft,
    /// nothing. Needs Node; CI runs them apart from the others, and so can you (`cargo test
    /// -p trayward a_console -- --ignored --test-threads=1`): each attaches the test process
    /// to another console for a moment, so they run one at a time. The checks themselves, case
    /// by case, run against a fake ([`Claude`]) with the other tests.
    #[test]
    #[ignore = "attaches the test process to another console; needs Node"]
    fn types_into_a_console() {
        let text = "grüße 🎉 world 中文\nand a second line";
        let (got, typed) = type_into_node("", text);
        assert_eq!(typed, Typed::Sent, "{got:?}");
        assert_eq!(got.last().map(String::as_str), Some("\r"), "Enter on its own: {got:?}");
        // A line break as a backslash and Enter.
        assert_eq!(got[..got.len() - 1].concat(), text.replace('\n', "\\\r"));
        // A draft: the first key, taken back (as `keeps_a_draft_in_a_console`).
        let (got, typed) = type_into_node("half a thought", "hi");
        assert_eq!((typed, got.concat()), (Typed::Draft, "h\u{7f}".to_string()));
    }

    /// Starts Node in a console of its own (no window), showing an input line holding
    /// `draft`, types `text` there as the helper does, and returns what Node read and what
    /// became of the text.
    fn type_into_node(draft: &str, text: &str) -> (Vec<String>, Typed) {
        in_node("line", draft, || type_checked(&console(), text, None), |typed| *typed == Typed::Sent)
    }

    /// Reads and answers a permission dialog in a real console: a Node program shows one as
    /// Claude Code draws it, reading its console raw; it gets the number key alone, and shows
    /// its input line then. An answer for another dialog presses nothing. Needs Node; run as
    /// the others.
    #[test]
    #[ignore = "attaches the test process to another console; needs Node"]
    fn answers_a_dialog_in_a_console() {
        let (got, said) = in_node("dialog", "", || look_line(&console()), |_| false);
        assert!(got.is_empty(), "reading presses nothing: {got:?}");
        let json = said.strip_prefix("dialog ").unwrap_or_else(|| panic!("{said}"));
        let shown: Dialog = serde_json::from_str(json).unwrap();
        assert_eq!(shown.text.last().map(String::as_str), Some("Do you want to proceed?"));
        let no = shown.answers().iter().find(|c| c.label == "No").map(|c| c.number).unwrap();
        let answer = |key: String| Answer { number: no, label: "No".into(), key, text: None, tab: None };
        // Not that dialog any more: nothing pressed.
        let other = answer("0".repeat(64));
        let (got, typed) = in_node("dialog", "", || answer_checked(&console(), &other, None), |_| false);
        assert_eq!((typed, got), (Typed::Changed, Vec::<String>::new()));
        let right = answer(shown.key().unwrap());
        let (got, typed) = in_node("dialog", "", || answer_checked(&console(), &right, None), |t| *t == Typed::Sent);
        assert_eq!(typed, Typed::Sent, "{got:?}");
        assert_eq!(got, [no.to_string()], "the number alone");
    }

    /// Answers a question in a real console: a Node program draws one as Claude Code does, its
    /// last option a field; it gets ↓ to the field (the arrows as a console's keys), the text,
    /// then Enter. Needs Node; run as the others.
    #[test]
    #[ignore = "attaches the test process to another console; needs Node"]
    fn answers_a_question_in_a_console() {
        let (_, said) = in_node("question", "", || look_line(&console()), |_| false);
        let json = said.strip_prefix("dialog ").unwrap_or_else(|| panic!("{said}"));
        let shown: Dialog = serde_json::from_str(json).unwrap();
        let field = shown.answers().iter().find(|c| c.typed).map(|c| (*c).clone()).unwrap();
        let text = Some("mine, grüße 🎉".to_string());
        let answer = Answer { number: field.number, label: field.label, key: shown.key().unwrap(), text, tab: None };
        let (got, typed) = in_node("question", "", || answer_checked(&console(), &answer, None), |t| *t == Typed::Sent);
        assert_eq!(typed, Typed::Sent, "{got:?}");
        let down = "\u{1b}[B";
        assert_eq!(got.concat(), format!("{down}{down}mine, grüße 🎉\r"));
    }

    /// A draft in a real console's input line: the first key goes in and comes out again with
    /// Backspace (a suggestion would have taken it); the draft stays as it was. Needs Node; run
    /// as the others.
    #[test]
    #[ignore = "attaches the test process to another console; needs Node"]
    fn keeps_a_draft_in_a_console() {
        let (got, typed) = in_node("line", "half a thought", || type_checked(&console(), "hi", None), |_| false);
        assert_eq!(typed, Typed::Draft, "{got:?}");
        // Backspace as the console's key: Node (libuv, as Claude Code) reads it as DEL.
        assert_eq!(got.concat(), "h\u{7f}");
    }

    /// Stops a turn in a real console: a Node program shows one running as Claude Code does
    /// (its footer says Esc stops it); it gets Esc alone, and shows the turn stopped. With no
    /// turn running, nothing is pressed. Needs Node; run as the others.
    #[test]
    #[ignore = "attaches the test process to another console; needs Node"]
    fn stops_a_turn_in_a_console() {
        let (got, typed) = in_node("line", "", || stop_checked(&console()), |_| false);
        assert_eq!((typed, got), (Typed::Idle, Vec::<String>::new()));
        // A draft in the line: Esc would act on it, not stop the turn.
        let (got, typed) = in_node("working", "half a thought", || stop_checked(&console()), |_| false);
        assert_eq!((typed, got), (Typed::Draft, Vec::<String>::new()));
        let (got, typed) = in_node("working", "", || stop_checked(&console()), |t| *t == Typed::Sent);
        assert_eq!(typed, Typed::Sent, "{got:?}");
        assert_eq!(got, ["\u{1b}"], "Esc alone");
    }

    /// Starts Node in a console of its own (no window), showing an input line holding `draft`
    /// (or, with none, a permission dialog), runs `work` attached to that console, and returns
    /// what Node read and what `work` said; it waits for Node to end while `wait` says so.
    fn in_node<R>(mode: &str, draft: &str, work: impl FnOnce() -> R, wait: impl Fn(&R) -> bool) -> (Vec<String>, R) {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let node = trayward_core::os::find_program("node").expect("Node");
        let dir =
            std::env::temp_dir().join(format!("trayward-type-{}-{}", std::process::id(), NODES.fetch_add(1, SeqCst)));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("got.txt");
        // The input line between two rules, the cursor behind the sign and the draft, where
        // what's typed shows; or a dialog, which a key closes: the input line then.
        let script = r#"const fs = require("fs"), tty = require("tty");
const input = new tty.ReadStream(fs.openSync("\\\\.\\CONIN$", "r+"));
const out = new tty.WriteStream(fs.openSync("\\\\.\\CONOUT$", "r+"));
const rule = "─".repeat(60), dialog = process.argv[2] === "dialog";
const question = process.argv[2] === "question";
let cursor = 0, field = "";
let working = process.argv[2] === "working";
let typed = process.argv[3] ?? "";
// The input line between two rules, its other lines below it, as Claude Code draws them.
const draw = () => {
  const [first, ...more] = typed.split("\n");
  const rows = more.map((m) => `  ${m}\n`).join("");
  const footer = working ? "  ⏸ manual mode on · esc to interrupt" : "  ? for shortcuts";
  out.write(`\x1b[2J\x1b[H● Done.\n${rule}\n❯ ${first}\n${rows}${rule}\n${footer}`);
};
// A question: two options and the field to type into, the cursor on one of them.
const ask = () => {
  const mark = (n) => (cursor === n ? "❯" : " ");
  const rows = [" Ask · Pick", "", " Which?", "", `  ${mark(0)} 1. One`, `  ${mark(1)} 2. Two`];
  rows.push(`  ${mark(2)} 3. ${field || "Type something else"}`, "", "  ↑/↓ to navigate · esc to cancel");
  out.write(`\x1b[2J\x1b[H● Done.\n${rule}\n${rows.join("\n")}`);
};
if (question) ask();
else if (dialog) {
  out.write(`● Done.\n${rule}\n Bash command\n rm -f probe.txt\n Do you want to proceed?\n`);
  out.write(` ❯ 1. Yes\n   2. Yes, and don't ask again for rm commands\n   3. No\n Esc to cancel · Tab to amend`);
} else draw();
input.setRawMode(true);
input.on("data", (d) => {
  fs.appendFileSync(process.argv[1], JSON.stringify(d.toString()) + "\n");
  if (question) {
    // The arrows move the cursor; on the field, text goes in and Enter sends it.
    for (const part of d.toString().split(/(\x1b\[[AB])/)) {
      if (part === "\x1b[A") cursor = Math.max(0, cursor - 1);
      else if (part === "\x1b[B") cursor = Math.min(2, cursor + 1);
      else if (cursor === 2 && part.endsWith("\r") && field + part.slice(0, -1)) {
        field = "";
        typed = "";
        draw();
        setTimeout(() => process.exit(0), 1500);
        return;
      } else if (cursor === 2) field += part;
    }
    ask();
    return;
  }
  if (dialog) {
    typed = "";
    draw();
    setTimeout(() => process.exit(0), 1500);
    return;
  }
  for (const c of d.toString()) {
    // Esc stops a turn, as in Claude Code.
    if (working && c.charCodeAt(0) === 27) {
      working = false;
      setTimeout(() => process.exit(0), 1500);
      continue;
    }
    // Backspace takes back the last character.
    if (c === "\b" || c === "\x7f") typed = typed.slice(0, -1);
    else if (c !== "\r") typed += c;
    // A backslash before Enter: a new line, as in Claude Code; else Enter sends it.
    else if (typed.endsWith("\\")) typed = typed.slice(0, -1) + "\n";
    else {
      typed = "";
      setTimeout(() => process.exit(0), 1500);
    }
  }
  draw();
});
setTimeout(() => fs.writeFileSync(process.argv[1] + ".ready", ""), 300);"#;
        let mut child = std::process::Command::new(node)
            .args(["-e", script, out.to_str().unwrap(), mode, draft])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let ready = dir.join("got.txt.ready");
        let start = Instant::now();
        while !ready.exists() && start.elapsed() < Duration::from_secs(15) && child.try_wait().unwrap().is_none() {
            std::thread::sleep(Duration::from_millis(50));
        }
        if !ready.exists() {
            let _ = child.kill();
            let mut why = String::new();
            let _ = std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut why);
            panic!("Node didn't start: {why}");
        }
        // SAFETY: attaching to the child's console and back, as the helper does.
        let said = unsafe {
            let _ = FreeConsole();
            AttachConsole(child.id()).unwrap();
            let said = work();
            let _ = FreeConsole();
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            said
        };
        let start = Instant::now();
        while wait(&said) && child.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let got: Vec<String> = std::fs::read_to_string(&out)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str::<String>(l).unwrap())
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        (got, said)
    }

    /// The console the test is attached to.
    fn console() -> Console {
        Console::open().unwrap()
    }

    /// How many Node programs the tests started, for each its own folder.
    static NODES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    use std::sync::atomic::Ordering::SeqCst;

    /// Claude Code in a terminal, as the checks see it: its input line or a permission dialog,
    /// a turn running or not, what each key does there; and what can go wrong meanwhile.
    #[derive(Default)]
    struct Claude {
        /// What the input line holds.
        line: String,
        /// A turn runs: the footer says Esc stops it.
        working: bool,
        /// A permission dialog shows in the input line's place.
        dialog: bool,
        /// A question shows in the input line's place (instead of a permission).
        question: Option<Question>,
        /// The arrows move no cursor.
        stuck_arrows: bool,
        /// The prompt Claude Code suggests, shown in the line while it's empty: a key replaces it.
        suggestion: Option<String>,
        /// What it shows of the editor it's connected to, at the line's start (`[⧉ In a.md]`).
        ide_note: Option<String>,
        /// The keys pressed, as text: a text as typed, `⏎` for Enter, `⎋` for Esc.
        pressed: Vec<String>,
        /// What Enter sent.
        sent: Vec<String>,
        /// A dialog comes up after this many presses (a turn a notification started).
        dialog_after: Option<usize>,
        /// The line shows only the first character of what's typed (keys lost).
        loses_keys: bool,
        /// Enter goes elsewhere (a suggestion list): the line keeps its text.
        eats_enter: bool,
        /// The dialog stays whatever is pressed.
        keeps_dialog: bool,
        /// Esc doesn't stop the turn.
        keeps_working: bool,
        /// The screen can't be read.
        broken: bool,
        /// The screen can't be read once this many keys were pressed.
        blind_after: Option<usize>,
        /// What the keys would take is more than the time it has.
        slow: bool,
        /// Keys can't be pressed once this many were.
        stuck_after: Option<usize>,
        /// Enter after a backslash sends the line, the backslash too, as Enter does elsewhere.
        breaks_send: bool,
        /// What the keys were asked to fit in: runs, and waits.
        asked: std::cell::Cell<Option<(u32, Duration)>>,
    }

    /// A question (AskUserQuestion) as Claude Code 2.1 shows it: its own options, then the
    /// field to type into; one that ticks several ends with Submit.
    #[derive(Clone, Debug, Default)]
    struct Question {
        options: Vec<&'static str>,
        /// It ticks several: boxes, and Submit.
        several: bool,
        /// Which are ticked: its own options, then the field.
        ticked: Vec<bool>,
        /// What's typed into the field.
        field: String,
        /// The row the cursor is on: an option, the field, Submit.
        cursor: usize,
        /// One of several questions: how many (tabs, and Submit after them), and the one shown.
        tabs: usize,
        tab: usize,
    }

    impl Question {
        fn new(options: &[&'static str], several: bool) -> Question {
            Question {
                options: options.to_vec(),
                several,
                ticked: vec![false; options.len() + 1],
                ..Question::default()
            }
        }

        /// The field's row (and, plus one, its number).
        fn field_at(&self) -> usize {
            self.options.len()
        }

        fn rows(&self) -> Vec<String> {
            let mut rows = vec![" Ask · Pick".to_string(), String::new(), " Which?".into(), String::new()];
            if self.tabs > 0 {
                let names: Vec<String> = (1..=self.tabs).map(|n| format!("Q{n}")).collect();
                rows[0] = format!("  Ask  {}   Submit", names.join("   "));
                rows[2] = format!(" Which? ({})", names.get(self.tab).map_or("Submit", String::as_str));
            }
            let mark = |at: usize| if self.cursor == at { "❯" } else { " " };
            let field = if self.field.is_empty() { "Type something else" } else { self.field.as_str() };
            for (at, label) in self.options.iter().copied().chain([field]).enumerate() {
                let tick = match (self.several, self.ticked.get(at)) {
                    (false, _) => "",
                    (true, Some(true)) => "[✔] ",
                    (true, _) => "[ ] ",
                };
                rows.push(format!("  {} {}. {tick}{label}", mark(at), at + 1));
            }
            if self.several {
                rows.push(format!("  {}    Submit", mark(self.field_at() + 1)));
            }
            rows.push(String::new());
            rows.push("  ↑/↓ to navigate · enter to select · esc to cancel".into());
            rows
        }

        /// What `key` does: the answer it gave, if it gave one.
        fn press(&mut self, key: &Key<'_>, c: &Claude) -> Option<String> {
            let field = self.field_at();
            let last = field + usize::from(self.several);
            match key {
                Key::Left if !c.stuck_arrows => self.tab = self.tab.saturating_sub(1),
                Key::Right if !c.stuck_arrows => self.tab = (self.tab + 1).min(self.tabs),
                Key::Up if !c.stuck_arrows => self.cursor = self.cursor.saturating_sub(1),
                Key::Down if !c.stuck_arrows => self.cursor = (self.cursor + 1).min(last),
                Key::Text(t) | Key::Field(t) if self.cursor == field => {
                    let typed: String = if c.loses_keys { t.chars().take(1).collect() } else { (*t).to_string() };
                    self.field.push_str(&typed);
                    if let Some(tick) = self.ticked.get_mut(field) {
                        *tick = true;
                    }
                }
                // On Submit a digit does nothing.
                Key::Text(_) | Key::Field(_) if self.several && self.cursor == last => {}
                Key::Text(t) | Key::Field(t) => {
                    let n = t.parse::<usize>().ok().filter(|n| (1..=field + 1).contains(n))?;
                    if self.several {
                        if let Some(tick) = self.ticked.get_mut(n - 1) {
                            *tick = !*tick;
                        }
                    } else if n - 1 == field {
                        self.cursor = field;
                    } else {
                        return self.options.get(n - 1).map(|o| (*o).to_string());
                    }
                }
                Key::Enter if self.several && self.cursor == field => self.cursor = last,
                Key::Enter if self.several && self.cursor == last => {
                    let mut all: Vec<&str> = self.options.clone();
                    all.push(&self.field);
                    let ticked = all.iter().zip(&self.ticked).filter(|(_, t)| **t).map(|(o, _)| *o);
                    return Some(ticked.collect::<Vec<_>>().join(", "));
                }
                Key::Enter if !self.several && self.cursor == field => {
                    return Some(self.field.clone()).filter(|f| !f.is_empty());
                }
                Key::Enter if !self.several => return self.options.get(self.cursor).map(|o| (*o).to_string()),
                _ => {}
            }
            None
        }
    }

    /// [`Claude`] as a [`Term`]: rows as Claude Code draws them, keys as it takes them.
    struct Fake(std::cell::RefCell<Claude>);

    impl Fake {
        fn new(claude: Claude) -> Fake {
            Fake(std::cell::RefCell::new(claude))
        }

        fn pressed(&self) -> Vec<String> {
            self.0.borrow().pressed.clone()
        }
    }

    impl Term for Fake {
        fn screen(&self) -> std::io::Result<Vec<String>> {
            let c = self.0.borrow();
            if c.broken || c.blind_after.is_some_and(|n| c.pressed.len() >= n) {
                return Err(std::io::Error::other("no screen"));
            }
            let rule = "─".repeat(60);
            let mut rows = vec!["● Done.".to_string(), rule.clone()];
            if let Some(question) = &c.question {
                rows.extend(question.rows());
                return Ok(rows);
            }
            if c.dialog {
                for row in [
                    " Bash command",
                    " rm -f probe.txt",
                    " Do you want to proceed?",
                    " ❯ 1. Yes",
                    "   2. Yes, and don't ask again for rm commands",
                    "   3. No",
                    " Esc to cancel · Tab to amend",
                ] {
                    rows.push(row.into());
                }
                return Ok(rows);
            }
            let shown = match &c.suggestion {
                Some(suggestion) if c.line.is_empty() => suggestion.clone(),
                _ => c.line.clone(),
            };
            let mut lines = shown.split('\n');
            let note = c.ide_note.as_ref().map_or(String::new(), |n| format!("{n} "));
            rows.push(format!("❯ {note}{}", lines.next().unwrap_or_default()));
            rows.extend(lines.map(|l| format!("  {l}")));
            rows.push(rule);
            rows.push(if c.working { "  ⏸ manual mode on · esc to interrupt" } else { "  ? for shortcuts" }.into());
            Ok(rows)
        }

        fn press(&self, keys: &[Key<'_>]) -> std::io::Result<()> {
            let mut c = self.0.borrow_mut();
            if c.stuck_after.is_some_and(|n| c.pressed.len() >= n) {
                return Err(std::io::Error::other("no keys"));
            }
            for key in keys {
                c.pressed.push(match key {
                    Key::Text(t) | Key::Field(t) => (*t).to_string(),
                    Key::Enter => "⏎".into(),
                    Key::Escape => "⎋".into(),
                    Key::Up => "↑".into(),
                    Key::Down => "↓".into(),
                    Key::Left => "←".into(),
                    Key::Right => "→".into(),
                    Key::Backspace => "⌫".into(),
                });
                if let Some(mut question) = c.question.take() {
                    match question.press(key, &c) {
                        Some(answer) if !c.keeps_dialog => c.sent.push(answer),
                        _ => c.question = Some(question),
                    }
                    continue;
                }
                match key {
                    Key::Text(t) if c.dialog => c.dialog = c.keeps_dialog || !t.chars().all(|d| d.is_ascii_digit()),
                    Key::Escape if c.dialog => c.dialog = c.keeps_dialog,
                    Key::Text(t) if c.loses_keys => c.line.extend(t.chars().take(1)),
                    Key::Text(t) => c.line.push_str(t),
                    // A backslash before Enter: a new line, as in Claude Code.
                    Key::Enter if c.line.ends_with('\\') && !c.breaks_send => {
                        c.line.pop();
                        c.line.push('\n');
                    }
                    Key::Enter if !c.eats_enter => {
                        let line = std::mem::take(&mut c.line);
                        c.sent.push(line);
                    }
                    Key::Escape if !c.keeps_working => c.working = false,
                    // A draft's cursor at its end.
                    Key::Backspace => {
                        c.line.pop();
                    }
                    Key::Field(_) | Key::Enter | Key::Escape | Key::Up | Key::Down | Key::Left | Key::Right => {}
                }
                if c.dialog_after == Some(c.pressed.len()) {
                    c.dialog = true;
                }
            }
            Ok(())
        }

        fn in_time(&self, runs: u32, waits: Duration) -> bool {
            let c = self.0.borrow();
            c.asked.set(Some((runs, waits)));
            !c.slow
        }
    }

    /// A text goes only if all of it can be typed in the time there is: else none of it.
    #[test]
    fn types_nothing_that_would_end_half_typed() {
        let fake = Fake::new(Claude { slow: true, ..Claude::default() });
        let typed = type_checked(&fake, "one\ntwo", None);
        assert!(matches!(&typed, Typed::Failed(why) if why.contains("too long")), "{typed:?}");
        assert!(fake.pressed().is_empty());
        // Each line break: its line and Enter, looked at; the last line, Enter and a look.
        let fake = Fake::new(Claude::default());
        assert_eq!(type_checked(&fake, "one\ntwo\nthree", None), Typed::Sent);
        assert_eq!(fake.0.borrow().asked.get(), Some((7, LINE_LOOK * 4 + ENTER_AFTER * 2)));
    }

    #[test]
    fn types_only_into_an_empty_input_line() {
        let fake = Fake::new(Claude::default());
        assert_eq!(type_checked(&fake, "run the tests", None), Typed::Sent);
        assert_eq!(fake.pressed(), ["run the tests", "⏎"], "the text, then Enter on its own");
        assert_eq!(fake.0.borrow().sent, ["run the tests"]);
        // Several lines: each but the last ends in a backslash and Enter, as Claude Code takes
        // a line break typed.
        let fake = Fake::new(Claude::default());
        assert_eq!(type_checked(&fake, "one\ntwo\nthree", None), Typed::Sent);
        assert_eq!(fake.pressed(), ["one\\", "⏎", "two\\", "⏎", "three", "⏎"]);
        assert_eq!(fake.0.borrow().sent, ["one\ntwo\nthree"]);
        // Nothing pressed: a turn running, a dialog in its place, no screen (and why: not taken
        // for something else in the line's place).
        for (claude, typed) in [
            (Claude { working: true, ..Claude::default() }, Typed::Busy),
            (Claude { dialog: true, ..Claude::default() }, Typed::Unseen),
            (Claude { broken: true, ..Claude::default() }, Typed::Failed("no screen".into())),
        ] {
            let fake = Fake::new(claude);
            assert_eq!(type_checked(&fake, "hi", None), typed);
            assert!(fake.pressed().is_empty(), "{typed:?}: {:?}", fake.pressed());
        }
    }

    /// A line that holds something: the prompt Claude Code suggests after a turn (drawn faint,
    /// which a console doesn't tell), which the first key replaces, or a draft, which gets it
    /// back with Backspace, as it was; the note of the editor it's connected to is neither.
    #[test]
    fn types_over_a_suggestion_but_not_into_a_draft() {
        let suggests = || Claude { suggestion: Some("give me another test question".into()), ..Claude::default() };
        let fake = Fake::new(suggests());
        assert_eq!(type_checked(&fake, "run the tests", None), Typed::Sent);
        assert_eq!(fake.pressed(), ["r", "un the tests", "⏎"]);
        assert_eq!(fake.0.borrow().sent, ["run the tests"]);
        // A text of several lines, one of one character.
        let fake = Fake::new(suggests());
        assert_eq!(type_checked(&fake, "o\ntwo", None), Typed::Sent);
        assert_eq!(fake.pressed(), ["o", "\\", "⏎", "two", "⏎"]);
        assert_eq!(fake.0.borrow().sent, ["o\ntwo"]);
        // A draft: the key taken back, the draft as it was, nothing sent.
        let fake = Fake::new(Claude { line: "half a thought".into(), ..Claude::default() });
        assert_eq!(type_checked(&fake, "hi", None), Typed::Draft);
        assert_eq!(fake.pressed(), ["h", "⌫"]);
        assert_eq!(fake.0.borrow().line, "half a thought");
        assert!(fake.0.borrow().sent.is_empty());
        // The editor's note at the line's start: no draft, the text typed after it.
        let fake = Fake::new(Claude { ide_note: Some("[⧉ In review.md]".into()), ..Claude::default() });
        assert_eq!(type_checked(&fake, "hi", None), Typed::Sent);
        assert_eq!(fake.pressed(), ["hi", "⏎"]);
        assert_eq!(fake.0.borrow().sent, ["hi"]);
        // Not in its time: nothing, either way.
        let fake = Fake::new(Claude { slow: true, ..suggests() });
        assert!(matches!(type_checked(&fake, "hi", None), Typed::Failed(_)));
        assert!(fake.pressed().is_empty());
    }

    /// Keys that fail after others went in: what was typed waits in the line, unsent; it isn't
    /// told of as nothing pressed. Before any: why.
    #[test]
    fn keys_that_fail_after_a_text_leave_it_unsent() {
        // The first line's run: nothing went in.
        let fake = Fake::new(Claude { stuck_after: Some(0), ..Claude::default() });
        assert_eq!(type_checked(&fake, "one\ntwo", None), Typed::Failed("no keys".into()));
        assert!(fake.pressed().is_empty());
        // A line break's Enter, the next line, the last Enter.
        for (after, text, pressed) in
            [(1, "one\ntwo", &["one\\"][..]), (2, "one\ntwo", &["one\\", "⏎"][..]), (1, "hi", &["hi"][..])]
        {
            let fake = Fake::new(Claude { stuck_after: Some(after), ..Claude::default() });
            assert_eq!(type_checked(&fake, text, None), Typed::Unsent, "{text:?} after {after}");
            assert_eq!(fake.pressed(), pressed);
            assert!(fake.0.borrow().sent.is_empty());
        }
    }

    /// Enter for a line break that sends the line instead: said so, not taken for a text that
    /// waits typed, and nothing more is typed.
    #[test]
    fn a_line_break_that_sends_is_told_of() {
        let fake = Fake::new(Claude { breaks_send: true, ..Claude::default() });
        let typed = type_checked(&fake, "one\ntwo", None);
        assert!(matches!(&typed, Typed::Failed(why) if why.contains("as a prompt")), "{typed:?}");
        assert_eq!(fake.pressed(), ["one\\", "⏎"]);
        assert_eq!(fake.0.borrow().sent, ["one\\"]);
    }

    /// A console's helper types only what ends in its time, the longest text a phone sends too.
    #[test]
    fn types_into_a_console_only_what_fits_its_time() {
        use trayward_core::web::send::{LINES_MAX, TEXT_MAX};
        let line = "x".repeat(TEXT_MAX / LINES_MAX - 1);
        let longest = vec![line; LINES_MAX].join("\n");
        assert!(longest.chars().count() <= TEXT_MAX);
        let (runs, waits) = typing_cost(&longest);
        // Started a moment ago, it has all but that moment.
        assert!(console_fits(runs, waits, TYPE_TIMEOUT - Duration::from_millis(300)));
        assert!(!console_fits(runs, waits, TYPE_TIMEOUT / 2));
        assert!(!console_fits(u32::MAX, Duration::MAX, TYPE_TIMEOUT));
        let (runs, waits) = typing_cost("hi");
        assert!(console_fits(runs, waits, Duration::from_secs(2)));
        assert!(!console_fits(runs, waits, Duration::from_secs(1)));
    }

    /// A console window scrolled up: as many rows as it shows, ending at the last one written
    /// below the cursor (Claude Code's footer below its input line, where its cursor may be).
    #[test]
    fn reads_a_scrolled_console_down_to_its_last_row() {
        let none = |_: i32| false;
        // The cursor in the window: the window.
        assert_eq!(scrolled_view((10, 39), 30, 9000, none), (10, 39));
        // Scrolled away, the cursor at the end of what's written: the rows up to it.
        assert_eq!(scrolled_view((0, 29), 100, 9000, none), (71, 100));
        // The cursor on the input line: its bottom rule and a footer of six rows below it.
        let written = |y: i32| (101..=107).contains(&y);
        assert_eq!(scrolled_view((0, 29), 100, 9000, written), (78, 107));
        // At the buffer's end, and its start.
        assert_eq!(scrolled_view((0, 29), 8995, 9000, |y| y == 9000), (8971, 9000));
        assert_eq!(scrolled_view((50, 79), 3, 9000, none), (0, 3));
    }

    #[test]
    fn a_dialog_that_comes_up_while_typing_gets_no_enter() {
        // After the text: Enter would pick the dialog's first option (Yes).
        let fake = Fake::new(Claude { dialog_after: Some(1), ..Claude::default() });
        assert_eq!(type_checked(&fake, "hi", None), Typed::Unsent);
        assert_eq!(fake.pressed(), ["hi"]);
        // After a line of several: no Enter for its line break either.
        let fake = Fake::new(Claude { dialog_after: Some(1), ..Claude::default() });
        assert_eq!(type_checked(&fake, "one\ntwo", None), Typed::Unsent);
        assert_eq!(fake.pressed(), ["one\\"]);
        // After a line break's Enter: nothing more.
        let fake = Fake::new(Claude { dialog_after: Some(2), ..Claude::default() });
        assert_eq!(type_checked(&fake, "one\ntwo", None), Typed::Unsent);
        assert_eq!(fake.pressed(), ["one\\", "⏎"]);
    }

    #[test]
    fn sends_only_what_the_line_shows_whole() {
        // Keys lost on the way: the line isn't the text, so it isn't sent.
        let fake = Fake::new(Claude { loses_keys: true, ..Claude::default() });
        assert_eq!(type_checked(&fake, "hello", None), Typed::Unsent);
        assert_eq!(fake.pressed(), ["hello"]);
        let fake = Fake::new(Claude { loses_keys: true, ..Claude::default() });
        assert_eq!(type_checked(&fake, "one\ntwo", None), Typed::Unsent);
        assert_eq!(fake.pressed(), ["one\\"]);
        // Enter went elsewhere: the text waits in the line, unsent.
        let fake = Fake::new(Claude { eats_enter: true, ..Claude::default() });
        assert_eq!(type_checked(&fake, "hello", None), Typed::Unsent);
        assert_eq!(fake.pressed(), ["hello", "⏎"]);
        assert!(fake.0.borrow().sent.is_empty());
    }

    #[test]
    fn nothing_is_pressed_while_someone_uses_the_pc() {
        // Nobody can have rested that long.
        let fake = Fake::new(Claude { dialog: true, working: true, ..Claude::default() });
        let answer = Answer { number: 1, label: "Yes".into(), key: "k".into(), text: None, tab: None };
        assert_eq!(answer_checked(&fake, &answer, Some(Duration::MAX)), Typed::InUse);
        let fake = Fake::new(Claude::default());
        assert_eq!(type_checked(&fake, "hi", Some(Duration::MAX)), Typed::InUse);
        assert!(fake.pressed().is_empty());
    }

    /// The fake's dialog, read as the helper reads it.
    fn shown() -> Dialog {
        let fake = Fake::new(Claude { dialog: true, ..Claude::default() });
        dialog_of(&fake).unwrap().unwrap()
    }

    #[test]
    fn answers_only_the_dialog_the_answer_is_for() {
        let key = shown().key().unwrap();
        let answer = |number: u32, label: &str, key: &str| Answer {
            number,
            label: label.into(),
            key: key.into(),
            text: None,
            tab: None,
        };
        let fake = Fake::new(Claude { dialog: true, ..Claude::default() });
        assert_eq!(answer_checked(&fake, &answer(3, "No", &key), None), Typed::Sent);
        assert_eq!(fake.pressed(), ["3"], "the number alone");
        // Nothing pressed: another dialog's answer, an option that lasts, a label that isn't the
        // option's, an option there isn't.
        for wrong in [
            answer(3, "No", &"0".repeat(64)),
            answer(2, "Yes, and don't ask again for rm commands", &key),
            answer(3, "Yes", &key),
            answer(9, "No", &key),
        ] {
            let fake = Fake::new(Claude { dialog: true, ..Claude::default() });
            assert_eq!(answer_checked(&fake, &wrong, None), Typed::Changed, "{wrong:?}");
            assert!(fake.pressed().is_empty());
        }
        // No dialog (any more), or no screen.
        let fake = Fake::new(Claude::default());
        assert_eq!(answer_checked(&fake, &answer(3, "No", &key), None), Typed::NoDialog);
        let fake = Fake::new(Claude { broken: true, ..Claude::default() });
        assert!(matches!(answer_checked(&fake, &answer(3, "No", &key), None), Typed::Failed(_)));
        assert!(fake.pressed().is_empty());
        // The key pressed, but the dialog stays: not taken.
        let fake = Fake::new(Claude { dialog: true, keeps_dialog: true, ..Claude::default() });
        assert_eq!(answer_checked(&fake, &answer(1, "Yes", &key), None), Typed::Unsent);
        assert_eq!(fake.pressed(), ["1"]);
    }

    /// An answer to option `number` of question `q` as the helper reads it (its label, the
    /// dialog's key), with `text` for its field.
    fn question_answer(q: &Question, number: u32, text: Option<&str>) -> Answer {
        let fake = Fake::new(Claude { question: Some(q.clone()), ..Claude::default() });
        let d = dialog_of(&fake).unwrap().unwrap();
        let label = d.options.iter().find(|c| c.number == number).map(|c| c.label.clone()).unwrap_or_default();
        Answer { number, label, key: d.key().unwrap(), text: text.map(String::from), tab: None }
    }

    #[test]
    fn answers_a_question_by_its_number_its_field_or_submit() {
        // An option: the cursor to it, its number.
        let q = Question::new(&["One", "Two"], false);
        let fake = Fake::new(Claude { question: Some(q.clone()), ..Claude::default() });
        assert_eq!(answer_checked(&fake, &question_answer(&q, 2, None), None), Typed::Sent);
        assert_eq!(fake.pressed(), ["↓", "2"]);
        assert_eq!(fake.0.borrow().sent, ["Two"]);
        // The field: ↓ to it, the text, Enter.
        let fake = Fake::new(Claude { question: Some(q.clone()), ..Claude::default() });
        assert_eq!(answer_checked(&fake, &question_answer(&q, 3, Some("7 of my own")), None), Typed::Sent);
        assert_eq!(fake.pressed(), ["↓", "↓", "7 of my own", "⏎"]);
        assert_eq!(fake.0.borrow().sent, ["7 of my own"]);
        // Ticking several: a number ticks, the field too (its Enter goes on to Submit), and
        // Submit sends them: each answer one step, the dialog read again in between.
        let q = Question::new(&["Apple", "Pear"], true);
        let fake = Fake::new(Claude { question: Some(q.clone()), ..Claude::default() });
        assert_eq!(answer_checked(&fake, &question_answer(&q, 1, None), None), Typed::Sent);
        let ticked = fake.0.borrow().question.clone().unwrap();
        assert_eq!(answer_checked(&fake, &question_answer(&ticked, 3, Some("Kiwi")), None), Typed::Sent);
        let filled = fake.0.borrow().question.clone().unwrap();
        assert_eq!(filled.cursor, 3, "on Submit");
        // Ticked from Submit, where a digit does nothing: the cursor goes up to it first.
        assert_eq!(answer_checked(&fake, &question_answer(&filled, 2, None), None), Typed::Sent);
        let more = fake.0.borrow().question.clone().unwrap();
        assert_eq!(answer_checked(&fake, &question_answer(&more, screen::SUBMIT, None), None), Typed::Sent);
        assert_eq!(fake.pressed(), ["1", "↓", "↓", "Kiwi", "⏎", "↑", "↑", "2", "↓", "↓", "⏎"]);
        assert_eq!(fake.0.borrow().sent, ["Apple, Pear, Kiwi"]);
        // Submit from the first option: ↓ to it.
        let fake = Fake::new(Claude { question: Some(q.clone()), ..Claude::default() });
        assert_eq!(answer_checked(&fake, &question_answer(&q, screen::SUBMIT, None), None), Typed::Sent);
        assert_eq!(fake.pressed(), ["↓", "↓", "↓", "⏎"]);
    }

    /// Several questions at once: any tab gone to, back too: the cursor to the first option, ←
    /// as many as there are tabs (they stop at the first), → to it.
    #[test]
    fn goes_to_any_tab_of_several_questions() {
        let q = Question { tabs: 3, tab: 2, cursor: 2, ..Question::new(&["One", "Two"], false) };
        let fake = Fake::new(Claude { question: Some(q.clone()), ..Claude::default() });
        let d = dialog_of(&fake).unwrap().unwrap();
        let labels: Vec<(&str, bool)> = d.tabs.iter().map(|t| (t.label.as_str(), t.done)).collect();
        assert_eq!(labels, [("Q1", false), ("Q2", false), ("Q3", false), ("Submit", false)]);
        let to = |tab: u32, label: &str| Answer {
            label: label.into(),
            key: d.key().unwrap(),
            tab: Some(tab),
            ..Answer::default()
        };
        assert_eq!(answer_checked(&fake, &to(1, "Q2"), None), Typed::Sent);
        assert_eq!(fake.pressed(), ["↑", "↑", "←", "←", "←", "←", "→"]);
        assert_eq!(fake.0.borrow().question.as_ref().map(|q| q.tab), Some(1));
        // Another tab's label, or another dialog's: nothing pressed.
        let fake = Fake::new(Claude { question: Some(q.clone()), ..Claude::default() });
        assert_eq!(answer_checked(&fake, &to(1, "Q3"), None), Typed::Changed);
        assert_eq!(answer_checked(&fake, &to(9, "Q2"), None), Typed::Changed);
        assert!(fake.pressed().is_empty());
        // No tabs: no tab to go to.
        let one = Question::new(&["One"], false);
        let fake = Fake::new(Claude { question: Some(one), ..Claude::default() });
        let key = dialog_of(&fake).unwrap().unwrap().key().unwrap();
        assert_eq!(answer_checked(&fake, &Answer { key, ..to(0, "Q1") }, None), Typed::Changed);
    }

    /// A text goes into a question's field only as the checks allow, Enter only once it
    /// shows there whole.
    #[test]
    fn types_into_a_questions_field_only_as_checked() {
        let q = Question::new(&["One", "Two"], false);
        let field = |claude: Claude, answer: &Answer| {
            let fake = Fake::new(Claude { question: Some(q.clone()), ..claude });
            let typed = answer_checked(&fake, answer, None);
            let sent = fake.0.borrow().sent.clone();
            (typed, fake.pressed(), sent)
        };
        let mine = question_answer(&q, 3, Some("mine"));
        // A text for an option, none for the field: nothing pressed.
        for wrong in [question_answer(&q, 1, Some("mine")), question_answer(&q, 3, None)] {
            assert_eq!(field(Claude::default(), &wrong), (Typed::Changed, vec![], vec![]), "{wrong:?}");
        }
        // The cursor doesn't get there: no text.
        let stuck = field(Claude { stuck_arrows: true, ..Claude::default() }, &mine);
        assert_eq!(stuck, (Typed::Unsent, vec!["↓".into(), "↓".into()], vec![]));
        // Keys lost: the field doesn't show the text whole, no Enter.
        let lost = field(Claude { loses_keys: true, ..Claude::default() }, &mine);
        assert_eq!(lost, (Typed::Unsent, vec!["↓".into(), "↓".into(), "mine".into()], vec![]));
        // Enter not taken: the text waits there.
        let kept = field(Claude { keeps_dialog: true, ..Claude::default() }, &mine);
        assert_eq!(kept.0, Typed::Unsent);
        assert_eq!(kept.1.last().map(String::as_str), Some("⏎"));
        // Not in its time: nothing.
        let (typed, pressed, _) = field(Claude { slow: true, ..Claude::default() }, &mine);
        assert!(matches!(&typed, Typed::Failed(why) if why.contains("too long")), "{typed:?}");
        assert!(pressed.is_empty());
    }

    #[test]
    fn reads_a_dialog_as_the_helper_writes_it() {
        let said = look_line(&Fake::new(Claude { dialog: true, ..Claude::default() }));
        let json = said.strip_prefix("dialog ").unwrap();
        assert_eq!(serde_json::from_str::<Dialog>(json).unwrap(), shown());
        assert_eq!(look_line(&Fake::new(Claude::default())), "none");
        assert!(look_line(&Fake::new(Claude { broken: true, ..Claude::default() })).starts_with("failed "));
    }

    #[test]
    fn stops_only_a_running_turn() {
        let fake = Fake::new(Claude { working: true, ..Claude::default() });
        assert_eq!(stop_checked(&fake), Typed::Sent);
        assert_eq!(fake.pressed(), ["⎋"], "Esc alone");
        // Nothing pressed: no turn running, a draft Esc would act on, a dialog Esc would
        // refuse, no screen.
        for (claude, typed) in [
            (Claude::default(), Typed::Idle),
            (Claude { working: true, line: "half".into(), ..Claude::default() }, Typed::Draft),
            (Claude { working: true, dialog: true, ..Claude::default() }, Typed::Idle),
            (Claude { broken: true, ..Claude::default() }, Typed::Unseen),
        ] {
            let fake = Fake::new(claude);
            assert_eq!(stop_checked(&fake), typed);
            assert!(fake.pressed().is_empty(), "{typed:?}");
        }
        // Esc pressed, but the turn runs on.
        let fake = Fake::new(Claude { working: true, keeps_working: true, ..Claude::default() });
        assert_eq!(stop_checked(&fake), Typed::Unsent);
        assert_eq!(fake.pressed(), ["⎋"]);
    }

    /// A screen that can't be read after the key says nothing about it: not taken for done.
    #[test]
    fn a_key_is_done_only_as_the_screen_shows_it() {
        let unread = |typed: &Typed| matches!(typed, Typed::Failed(why) if why.contains("after the key"));
        let fake = Fake::new(Claude { working: true, blind_after: Some(1), ..Claude::default() });
        let stopped = stop_checked(&fake);
        assert!(unread(&stopped), "{stopped:?}");
        assert_eq!(fake.pressed(), ["⎋"]);
        let key = shown().key().unwrap();
        let fake = Fake::new(Claude { dialog: true, blind_after: Some(1), ..Claude::default() });
        let answered =
            answer_checked(&fake, &Answer { number: 3, label: "No".into(), key, text: None, tab: None }, None);
        assert!(unread(&answered), "{answered:?}");
        assert_eq!(fake.pressed(), ["3"]);
        // Enter pressed, but whether it sent the text isn't known.
        let fake = Fake::new(Claude { blind_after: Some(2), ..Claude::default() });
        let typed = type_checked(&fake, "hi", None);
        assert!(unread(&typed), "{typed:?}");
        assert_eq!(fake.pressed(), ["hi", "⏎"]);
    }

    /// The helper's words for what became of a text, both ways.
    #[test]
    fn says_what_became_of_a_text() {
        for typed in [
            Typed::Sent,
            Typed::Gone,
            Typed::InUse,
            Typed::Draft,
            Typed::Unseen,
            Typed::Unsent,
            Typed::NoDialog,
            Typed::Changed,
            Typed::Idle,
            Typed::Failed("Access is denied.".into()),
        ] {
            assert_eq!(Typed::parse(&format!("{}\r\n", typed.line())), typed);
            for press in [Press::Text, Press::Answer, Press::Stop] {
                assert_eq!(typed_why(press, &typed).is_none(), typed == Typed::Sent);
            }
        }
        // Nothing written: it ended with its console.
        assert_eq!(Typed::parse(""), Typed::Gone);
        // Stopped because it took too long: not gone, whatever it wrote.
        let out = |complete: bool| trayward_core::os::Output {
            success: complete,
            complete,
            stdout: Vec::new(),
            stderr: Vec::new(),
        };
        assert_eq!(helper_said(&out(true)).map(|said| Typed::parse(&said)), Ok(Typed::Gone));
        assert!(matches!(helper_said(&out(false)), Err(Typed::Failed(why)) if why.contains("too long")));
    }

    /// An answer or a stop isn't told of as text typed.
    #[test]
    fn says_why_in_words_of_what_was_pressed() {
        let why = |press, typed: Typed| typed_why(press, &typed).unwrap_or_default();
        assert_eq!(
            why(Press::Text, Typed::Unsent),
            "Typed, but not sent: the input line didn't show it whole, or the PC was used. It waits there."
        );
        assert_eq!(why(Press::Answer, Typed::Unsent), "The option's key was pressed, but the dialog is still there.");
        assert_eq!(why(Press::Stop, Typed::Unsent), "Esc was pressed, but the turn still runs.");
        assert_eq!(why(Press::Stop, Typed::Draft), "The session's input line holds a text, so nothing was pressed.");
        assert_eq!(why(Press::Stop, Typed::Unseen), "The session's terminal couldn't be read, so nothing was pressed.");
        assert_eq!(why(Press::Answer, Typed::InUse), "The PC was in use a moment ago, so nothing was pressed.");
        assert_eq!(why(Press::Text, Typed::InUse), "The PC was in use a moment ago, so nothing was typed.");
        for press in [Press::Answer, Press::Stop] {
            for typed in [Typed::InUse, Typed::Draft, Typed::Unseen, Typed::Unsent] {
                assert!(!why(press, typed.clone()).contains("typed"), "{press:?} {typed:?}");
            }
        }
    }

    #[test]
    fn tells_a_terminal_inside_vscode() {
        // claude → pwsh → VS Code's terminal host → VS Code → explorer.
        let t = table(&[
            (10, 9, "claude.exe"),
            (9, 8, "pwsh.exe"),
            (8, 7, "Code.exe"),
            (7, 1, "Code.exe"),
            (1, 0, "explorer.exe"),
        ]);
        assert_eq!(vscode_ancestor(&t, 10), Some(7));
        // In Windows Terminal: no VS Code above it.
        let t =
            table(&[(10, 9, "claude.exe"), (9, 8, "pwsh.exe"), (8, 1, "WindowsTerminal.exe"), (1, 0, "explorer.exe")]);
        assert_eq!(vscode_ancestor(&t, 10), None);
        // Cursor, and a parent that's gone.
        let t = table(&[(10, 9, "claude.exe"), (9, 5, "bash.exe"), (5, 4, "Cursor.exe")]);
        assert_eq!(vscode_ancestor(&t, 10), Some(5));
        assert_eq!(vscode_ancestor(&table(&[(10, 99, "claude.exe")]), 10), None);
        // A loop in the table ends.
        assert_eq!(vscode_ancestor(&table(&[(10, 11, "a.exe"), (11, 10, "b.exe")]), 10), None);
    }

    #[test]
    fn finds_the_terminal_by_its_name() {
        let m = Some("Trayward 1a2b3c4d");
        // Its text area, shown.
        let area = "Terminal 7, Trayward 1a2b3c4d Run the command: Toggle Screen Reader Accessibility Mode";
        assert_eq!(terminal_number(area, m), Some(7));
        // Its entry in the list of terminals, also while another is shown.
        assert_eq!(terminal_number("Terminal 12 Trayward 1a2b3c4d", m), Some(12));
        // Another terminal, or not a terminal.
        assert_eq!(terminal_number("Terminal 7, ◐ Fix the cart Run the command: …", m), None);
        assert_eq!(terminal_number("Terminal x, Trayward 1a2b3c4d", m), None);
        assert_eq!(terminal_number("Trayward 1a2b3c4d", m), None);
        assert_eq!(terminal_number("Terminal (Ctrl+ö)", m), None);
        // By its number alone, for the one found before.
        assert_eq!(terminal_number("Terminal 4 bash", None), Some(4));
        assert_eq!(terminal_number("Terminal 4, pwsh Run the command: …", None), Some(4));
        assert_eq!(terminal_number("Terminal 4", None), None);
    }

    #[test]
    fn remembers_where_a_terminal_was() {
        remember(1, HWND(std::ptr::dangling_mut()), 3);
        remember(1, HWND(std::ptr::dangling_mut()), 5);
        let found = FOUND.lock().unwrap().iter().filter(|(p, _, _)| *p == 1).map(|(_, _, n)| *n).collect::<Vec<_>>();
        assert_eq!(found, [5]);
        // A few dozen at most: the oldest goes first.
        for pid in 100..200 {
            remember(pid, HWND(std::ptr::dangling_mut()), 1);
        }
        let found = FOUND.lock().unwrap().clone();
        assert_eq!(found.len(), 64);
        assert!(found.iter().all(|(p, _, _)| *p >= 136), "{found:?}");
        // One never found: not looked for in VS Code's windows.
        assert_eq!(from_memory(NO_PROCESS, 7), None);
        // One found in a window that VS Code (here: no process) doesn't have.
        assert_eq!(from_memory(NO_PROCESS, 150), None);
    }

    /// A pid no process has (Windows' pids are multiples of 4).
    const NO_PROCESS: u32 = u32::MAX - 2;

    /// Ctrl+C and Ctrl+Break are for the programs in the console; closing it isn't.
    #[test]
    fn leaves_ctrl_c_to_the_console() {
        use windows::Win32::System::Console::CTRL_CLOSE_EVENT;
        // SAFETY: the handler only compares its argument.
        unsafe {
            assert_eq!(console_event(CTRL_C_EVENT), TRUE);
            assert_eq!(console_event(CTRL_BREAK_EVENT), TRUE);
            assert_eq!(console_event(CTRL_CLOSE_EVENT), FALSE);
        }
    }

    /// The helper without a process to look at doesn't attach to anything.
    #[test]
    fn the_helper_needs_a_process() {
        assert_eq!(helper(&[]), 2);
        assert_eq!(helper(&["not a pid".into(), "0".into()]), 2);
    }

    /// The helper speaks the app's language, whatever the system's is.
    #[test]
    fn the_helper_gets_the_apps_language() {
        use crate::i18n::Choice;
        for choice in [Choice::System, Choice::English, Choice::German] {
            assert_eq!(lang_choice(lang_word(choice)), Some(choice));
        }
        assert_eq!(lang_choice(""), None);
        assert_eq!(lang_choice("fr"), None);
    }

    /// Windows that aren't there, and VS Code processes that aren't either: nothing.
    #[test]
    fn finds_nothing_where_there_is_nothing() {
        assert_eq!(window_of(0), None);
        assert_eq!(class_name(HWND::default()), "");
        assert_eq!(folder_window(NO_PROCESS, None), None);
        assert_eq!(folder_window(NO_PROCESS, Some("my-app")), None);
        assert_eq!(find_in_vscode(NO_PROCESS, Some("my-app"), "Trayward 0").ok(), Some(None));
    }

    /// The old title comes back only while the marker is still there: a title the
    /// session set meanwhile stays.
    #[test]
    fn puts_the_title_back_only_over_the_marker() {
        let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert!(is_marker(&wide("Trayward 1a2b3c4d"), "Trayward 1a2b3c4d"));
        assert!(!is_marker(&wide("✳ Fix the cart"), "Trayward 1a2b3c4d"));
        assert!(!is_marker(&wide("Trayward 1a2b3c4d9"), "Trayward 1a2b3c4d"));
        assert!(!is_marker(&[], "Trayward 1a2b3c4d"));
    }

    /// While looking, the console's title is the marker; after, the old one again, unless
    /// the session set a title of its own meanwhile.
    #[test]
    fn the_marker_is_the_title_only_while_looking() {
        let title = || {
            let mut buf = vec![0u16; 1024];
            // SAFETY: the buffer's length is passed with it.
            let len = unsafe { GetConsoleTitleW(&mut buf) } as usize;
            String::from_utf16_lossy(buf.get(..len).unwrap_or_default())
        };
        let set = |t: &str| {
            // SAFETY: setting this process's console title.
            unsafe { SetConsoleTitleW(&HSTRING::from(t)) }
        };
        // The test binary has no console of its own (it's a windows-subsystem program, as the
        // app): it uses the one it was started from, if any (cargo's).
        // SAFETY: attaching to the parent's console, freed at the end.
        if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_err() {
            return;
        }
        let before = title();
        // SAFETY: the console attached above.
        let (marker, seen) = unsafe { with_marker(|marker| Ok((marker.to_owned(), title()))) }.unwrap();
        assert_eq!(seen, marker);
        assert_eq!(title(), before);
        // SAFETY: as above.
        assert_eq!(unsafe { with_marker(|_| set("✳ Fix the cart")) }, Some(()));
        assert_eq!(title(), "✳ Fix the cart");
        // A title longer than the first buffer: read whole, and put back whole.
        let long = format!("✳ {}", "a long title ".repeat(200));
        let _ = set(&long);
        // SAFETY: the console attached above.
        assert_eq!(String::from_utf16_lossy(&unsafe { console_title() }), long);
        // SAFETY: as above.
        let _ = unsafe { with_marker(|_| Ok(())) };
        // SAFETY: as above.
        assert_eq!(String::from_utf16_lossy(&unsafe { console_title() }), long);
        let _ = set(&before);
        // SAFETY: the console attached above.
        let _ = unsafe { FreeConsole() };
    }

    /// The helper's answer is read; one that isn't understood (here from a program that
    /// isn't the helper) means the terminal is gone, and a helper that can't start is an error.
    #[test]
    fn asks_the_helper() {
        let other = crate::win::system_program("whoami.exe").unwrap();
        assert_eq!(look(&other, NO_PROCESS, None, Some("my-app")), Ok(Looked::Gone));
        let missing = std::env::temp_dir().join(format!("trayward-no-such-{}.exe", std::process::id()));
        assert!(look(&missing, NO_PROCESS, Some(NO_PROCESS), None).is_err_and(|e| e.contains("terminal")));
    }

    /// A window without the tab: nothing is selected, once the wait is over (or, on a busy
    /// PC, once UI Automation's time limits end the search: an error, as for a hung window).
    #[test]
    fn selects_no_missing_tab() {
        // A window that's never shown, on a thread of its own that answers UI Automation.
        let (sent, made) = std::sync::mpsc::channel();
        let pump = std::thread::spawn(move || {
            // SAFETY: a window of a system class on this thread, and its messages until WM_QUIT.
            unsafe {
                let window = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!("Trayward test"),
                    WS_OVERLAPPED,
                    0,
                    0,
                    100,
                    100,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                sent.send((window.0 as isize, GetCurrentThreadId())).unwrap();
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
        });
        let (window, thread) = made.recv().unwrap();
        assert_ne!(find_and_select(HWND(window as *mut _), "✳ Fix the cart").ok(), Some(true));
        // SAFETY: ending the thread's loop; the window goes with its thread.
        unsafe { PostThreadMessageW(thread, WM_QUIT, Default::default(), Default::default()) }.unwrap();
        pump.join().unwrap();
    }

    /// The helper stops looking in time to put the title back; outside it, never.
    #[test]
    fn the_helper_stops_in_time() {
        let now = Instant::now();
        assert!(!past_deadline(None));
        assert!(!past_deadline(Some(&now)));
        let long_ago = now.checked_sub(HELPER_DEADLINE).unwrap();
        assert!(past_deadline(Some(&long_ago)));
    }

    /// Each UI Automation call has its short time limit.
    #[test]
    fn automation_has_short_limits() {
        // SAFETY: COM on this test's thread, then calls on the object made.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let limits = automation().unwrap().cast::<IUIAutomation2>().unwrap();
            assert_eq!((limits.ConnectionTimeout().unwrap(), limits.TransactionTimeout().unwrap()), (2_000, 3_000));
        }
    }

    #[test]
    fn reads_what_the_helper_wrote() {
        for found in [Looked::Gone, Looked::Nothing, Looked::Window(0x2_0a4c), Looked::Terminal(0x7_01f2, 12)] {
            assert_eq!(Looked::parse(&format!("{}\r\n", found.line())), found);
        }
        // It ended with its console before it could write: the terminal is gone.
        assert_eq!(Looked::parse(""), Looked::Gone);
        assert_eq!(Looked::parse("something else"), Looked::Gone);
        // Cut off, or not a window: nothing found.
        assert_eq!(Looked::parse("window"), Looked::Nothing);
        assert_eq!(Looked::parse("window 0"), Looked::Nothing);
        assert_eq!(Looked::parse("window -4"), Looked::Nothing);
        assert_eq!(Looked::parse("terminal 1234"), Looked::Nothing);
        assert_eq!(Looked::parse("terminal 1234 x"), Looked::Nothing);
    }

    /// Finds the console of a terminal in WSL: a `sleep` started through `wsl.exe` in a
    /// console of its own (hidden), as a terminal would; its title is put back after. Not
    /// that process: refused, nothing marked. Needs a running Ubuntu and PowerShell; run by hand
    /// (`cargo test -p trayward finds_a_wsl_terminals_console -- --ignored`).
    #[test]
    #[ignore = "starts a process in WSL; needs a running Ubuntu"]
    fn finds_a_wsl_terminals_console() {
        let file = format!("/tmp/trayward-test-{}.pid", std::process::id());
        // Started as a terminal would (its own console, not this test's pipes): through
        // PowerShell, which says its process id.
        let start = format!(
            "(Start-Process -FilePath wsl.exe -ArgumentList '-d','Ubuntu','-e','sh','-c','\"echo $$ > {file}; exec sleep 60\"' -WindowStyle Hidden -PassThru).Id"
        );
        let shell = trayward_core::os::find_program("pwsh").expect("PowerShell");
        let started =
            trayward_core::os::run(shell.as_os_str(), &["-NoProfile", "-Command", &start], Duration::from_secs(30));
        let child: u32 = started.unwrap().stdout_text().trim().parse().unwrap();
        let wsl = trayward_core::os::system_program("wsl.exe").unwrap();
        let read = |args: &[&str]| {
            trayward_core::os::run(wsl.as_os_str(), args, Duration::from_secs(10)).unwrap().stdout_text()
        };
        let mut pid = None;
        for _ in 0..50 {
            pid = read(&["-d", "Ubuntu", "-e", "cat", &file]).trim().parse::<u32>().ok();
            if pid.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let pid = pid.expect("the sleep's pid");
        let found = find_wsl_console("Ubuntu", pid, None, "sleep", &read_titles, &write_title);
        let other = find_wsl_console("Ubuntu", pid, None, "claude", &read_titles, &write_title);
        // Keys go to it only while it's the program in front: not once it's stopped (Ctrl+Z).
        let until = Instant::now() + LOCAL_TIME;
        let front = resolve("Ubuntu", pid, None, "sleep", true, until);
        let _ = read(&["-d", "Ubuntu", "-e", "kill", "-STOP", &pid.to_string()]);
        let behind = resolve("Ubuntu", pid, None, "sleep", true, until);
        let looked = resolve("Ubuntu", pid, None, "sleep", false, until);
        // SAFETY: back to this test's own console (reading the titles attached elsewhere).
        let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        let table = crate::win::process_table();
        let _ = read(&["-d", "Ubuntu", "-e", "sh", "-c", &format!("kill {pid}; kill -CONT {pid}; rm -f {file}")]);
        let (win, _) = found.unwrap();
        // The console's process: the wsl.exe started here, or the one it started in its console.
        assert!(win == child || table.get(&win).is_some_and(|e| e.parent == child), "{win} vs {child}");
        assert_eq!(other, Err(Typed::Gone));
        assert!(matches!(front, Ok(Resolved::Tty(_))), "{front:?}");
        assert!(matches!(&behind, Err(Typed::Failed(why)) if why.contains("in front")), "{behind:?}");
        assert!(matches!(looked, Ok(Resolved::Tty(_))), "{looked:?}");
    }

    /// Keys as a run of tmux: texts in parts, one a line, semicolons at a part's end as their
    /// key code.
    #[test]
    fn presses_keys_in_tmux_runs() {
        let words = |keys: &[Key<'_>]| tmux_keys(keys);
        let run = |words: &[&'static str], text: &str| (words.to_vec(), text.to_string());
        assert_eq!(words(&[Key::Text("hi")]), run(&["text"], "hi\n"));
        assert_eq!(words(&[Key::Enter, Key::Escape]), run(&["enter", "escape"], ""));
        assert_eq!(words(&[Key::Text("ls;;")]), run(&["text", "semi", "semi"], "ls\n"));
        assert_eq!(words(&[Key::Text(";")]), run(&["semi"], ""));
        assert_eq!(words(&[Key::Text("a\\;")]), run(&["text", "semi"], "a\\\n"));
        assert_eq!(words(&[Key::Text("")]), run(&[], ""));
        assert_eq!(words(&[Key::Text("a"), Key::Enter, Key::Text("b")]), run(&["text", "enter", "text"], "a\nb\n"));
        // A long text in parts, a moment apart; a part that ends in a semicolon as any other text.
        let long = "grüße 🎉 one two three four five six seven";
        let parts = ["grüße 🎉 one two ", "three four five ", "six seven", ""].join("\n");
        assert_eq!(words(&[Key::Text(long)]), run(&["text", "gap", "text", "gap", "text"], &parts));
        // Into a dialog's field: only a moment between its parts, no look for a dialog.
        assert_eq!(words(&[Key::Field(long)]), run(&["text", "pause", "text", "pause", "text"], &parts));
        let arrows = [Key::Down, Key::Up, Key::Left, Key::Right, Key::Backspace];
        assert_eq!(words(&arrows), run(&["down", "up", "left", "right", "bspace"], ""));
        let semi = format!("{};b", "a".repeat(PART - 1));
        assert_eq!(
            words(&[Key::Text(&semi)]),
            run(&["text", "semi", "gap", "text"], &format!("{}\nb\n", "a".repeat(PART - 1)))
        );
    }

    /// Only a socket path and a pane id of plain characters are taken.
    #[test]
    fn waits_no_longer_than_its_job() {
        // What's left for a command in WSL: its own limit at most, none once it's past.
        assert_eq!(left(Instant::now()), None);
        assert!(left(Instant::now() + Duration::from_secs(3)).is_some_and(|d| d <= Duration::from_secs(3)));
        assert_eq!(left(Instant::now() + Duration::from_secs(60)), Some(WSL_TIMEOUT));
        // A console's helper starts only in time to end by then.
        let soon = Instant::now() + Duration::from_secs(5);
        assert!(matches!(target_of(&Place::Windows(4, Some(1)), soon), Err(Typed::Failed(_))));
        let later = Instant::now() + LOCAL_TIME;
        assert!(matches!(target_of(&Place::Windows(4, Some(1)), later), Ok(Target::Console(4, Some(1)))));
        // A process in WSL whose start time isn't known: not told from one that took its id later.
        let unknown = Place::Wsl("Ubuntu".into(), 4, None);
        assert_eq!(target_of(&unknown, later).err(), Some(Typed::Gone));
        assert_eq!(reachable(&unknown), Some(false));
    }

    /// A terminal in WSL is gone only when the script says so: a WSL that took too long or
    /// didn't run it is a failure, and whether the session can be reached is found out again.
    #[test]
    fn tells_a_failure_in_wsl_from_a_session_gone() {
        let out = |success: bool, complete: bool, stdout: &[u8], stderr: &[u8]| trayward_core::os::Output {
            success,
            complete,
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
        };
        assert_eq!(wsl_said(&out(true, true, b"gone\n", b"")), Ok("gone\n".to_string()));
        assert!(matches!(wsl_said(&out(false, false, b"", b"")), Err(Typed::Failed(why)) if why.contains("too long")));
        // wsl.exe's own error, in UTF-16.
        let utf16: Vec<u8> = "Catastrophic failure\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(wsl_said(&out(false, true, &utf16, b"")), Err(Typed::Failed("Catastrophic failure".into())));
        assert!(matches!(wsl_said(&out(false, true, b"", b"")), Err(Typed::Failed(why)) if why.contains("WSL")));
        assert_eq!(resolved("gone\n"), Err(Typed::Gone));
        assert_eq!(resolved("/dev/pts/3\n"), Ok(Resolved::Tty("/dev/pts/3".into())));
        assert_eq!(
            resolved("tmux /tmp/tmux-1000/default %3"),
            Ok(Resolved::Tmux("/tmp/tmux-1000/default".into(), "%3".into()))
        );
        assert_eq!(resolved("vscode"), Ok(Resolved::VsCode));
        assert!(matches!(resolved("behind"), Err(Typed::Failed(why)) if why.contains("in front")));
        assert!(matches!(resolved(""), Err(Typed::Failed(_))));
        // Reachable for good, or not; after a failure, asked again in a while.
        assert_eq!(reach_of(&Ok(Resolved::Tty("/dev/pts/3".into()))).known, Some(true));
        for gone in [Ok(Resolved::VsCode), Err(Typed::Gone)] {
            let r = reach_of(&gone);
            assert_eq!((r.known, r.again), (Some(false), None));
        }
        let r = reach_of(&Err(Typed::Failed("it took too long".into())));
        assert_eq!((r.known, r.nowhere), (Some(false), false));
        assert!(r.again.is_some_and(|at| at > Instant::now()));
    }

    /// A terminal's console is looked for once at a time: the same lock for the same terminal,
    /// another for another; those no lookup holds go when there are many.
    #[test]
    fn looks_for_a_terminals_console_once_at_a_time() {
        let one = tty_lookup("Ubuntu", "/dev/pts/901");
        assert!(std::sync::Arc::ptr_eq(&one, &tty_lookup("Ubuntu", "/dev/pts/901")));
        assert!(!std::sync::Arc::ptr_eq(&one, &tty_lookup("Ubuntu", "/dev/pts/902")));
        assert!(!std::sync::Arc::ptr_eq(&one, &tty_lookup("Debian", "/dev/pts/901")));
        for n in 0..WSL_KEPT {
            drop(tty_lookup("Test", &format!("/dev/pts/{n}")));
        }
        let all = TTY_LOOKUPS.lock().unwrap();
        assert!(all.len() <= WSL_KEPT, "{}", all.len());
        assert!(all.contains_key(&("Ubuntu".to_string(), "/dev/pts/901".to_string())), "held, so kept");
    }

    /// Typing in a tmux pane starts only if it can end in time: each run starts `wsl.exe`.
    #[test]
    fn types_into_tmux_only_what_fits_its_time() {
        let ms = Duration::from_millis;
        assert!(fits(ms(200), 3, ms(800), ms(2_000)));
        assert!(!fits(ms(200), 3, ms(800), ms(1_500)), "a quarter to spare");
        // Twenty lines at about 300 ms a run: more than a phone's text has.
        assert!(!fits(ms(300), 41, LINE_LOOK * 38 + ENTER_AFTER * 2, TYPE_TIMEOUT));
        assert!(!fits(Duration::MAX, u32::MAX, Duration::MAX, TYPE_TIMEOUT));
        let tmux = Tmux::new("Ubuntu".into(), "/tmp/s".into(), "%1".into(), Instant::now() + ms(1_000));
        assert!(!tmux.in_time(3, ms(800)), "untimed, a run is taken to take {TMUX_RUN:?}");
        *tmux.cost.lock().unwrap() = Some(ms(10));
        assert!(tmux.in_time(3, ms(700)));
    }

    #[test]
    fn takes_only_a_plain_tmux_pane() {
        let pane = |socket: &str, pane: &str| Some((socket.to_string(), pane.to_string()));
        assert_eq!(tmux_target("tmux /tmp/tmux-1000/default %3"), pane("/tmp/tmux-1000/default", "%3"));
        assert_eq!(tmux_target("tmux /tmp/tmux-1000/my_work.1 %12"), pane("/tmp/tmux-1000/my_work.1", "%12"));
        for no in [
            "tmux /tmp/tmux-1000/default 3",
            "tmux /tmp/tmux-1000/default %",
            "tmux /tmp/tmux-1000/default %3x",
            "tmux tmp/default %3",
            "tmux /tmp/../etc/default %3",
            "tmux /tmp/a;b %3",
            "tmux /tmp/a$(id) %3",
            "tmux %3",
            "/dev/pts/3",
            "vscode",
            "",
        ] {
            assert_eq!(tmux_target(no), None, "{no}");
        }
        assert_eq!(pane_rows("a  \r\nb\n"), ["a", "b"]);
    }

    /// Types into, reads, answers and stops a session in a real tmux pane in WSL: a Python
    /// program draws Claude Code's input line (or a dialog, or a turn running) and logs what it
    /// reads, raw. Text with quotes, a `$`, emoji and a semicolon at its end arrives as typed,
    /// a line break as a backslash and Enter, Enter on its own. Needs a running Ubuntu with tmux
    /// and Python; run by hand (`cargo test -p trayward tmux_pane -- --ignored`).
    #[test]
    #[ignore = "starts tmux in WSL; needs a running Ubuntu with tmux and Python"]
    fn works_in_a_tmux_pane() {
        let text = "it's \"$HOME\" 🎉 `x`; a long line goes in parts;\nand a second line;";
        let (got, typed) = in_tmux("line", "", |t| type_checked(t, text, None));
        assert_eq!(typed, Typed::Sent, "{got:?}");
        assert_eq!(got.last().map(String::as_str), Some("\r"), "Enter on its own: {got:?}");
        assert_eq!(got[..got.len() - 1].concat(), text.replace('\n', "\\\r"));
        // In parts, as typed: not at once, as a paste.
        assert!(got.iter().all(|read| read.chars().count() <= PART), "{got:?}");
        // A draft: the first key, taken back with Backspace (DEL in a terminal).
        let (got, typed) = in_tmux("line", "half a thought", |t| type_checked(t, "hi", None));
        assert_eq!((typed, got.concat()), (Typed::Draft, "h\u{7f}".to_string()));
        // A status line that changes by itself below the input line holds nothing up.
        let (got, typed) = in_tmux("ticking", "", |t| type_checked(t, "one\ntwo", None));
        assert_eq!(typed, Typed::Sent, "{got:?}");
        assert_eq!(got.concat(), "one\\\rtwo\r");
        // A dialog: read, and answered with its number alone.
        let (got, shown) = in_tmux("dialog", "", dialog_of);
        assert!(got.is_empty(), "reading presses nothing: {got:?}");
        let shown = shown.unwrap().expect("a dialog");
        let no = shown.answers().iter().find(|c| c.label == "No").map(|c| c.number).unwrap();
        let answer = Answer { number: no, label: "No".into(), key: shown.key().unwrap(), text: None, tab: None };
        let (got, typed) = in_tmux("dialog", "", |t| answer_checked(t, &answer, None));
        assert_eq!((typed, got), (Typed::Sent, vec![no.to_string()]));
        // A turn running: Esc alone.
        let (got, typed) = in_tmux("working", "", stop_checked);
        assert_eq!((typed, got), (Typed::Sent, vec!["\u{1b}".to_string()]));
        // Scrolled back (copy mode): the keys would be tmux's commands, so none is pressed.
        let (got, typed) = in_tmux("line", "", |t| {
            let wsl = trayward_core::os::system_program("wsl.exe").unwrap();
            let args = ["-d", "Ubuntu", "-e", "tmux", "-S", &t.socket, "copy-mode", "-t", &t.pane];
            trayward_core::os::run(wsl.as_os_str(), &args, Duration::from_secs(20)).unwrap();
            type_checked(t, "hi", None)
        });
        assert!(matches!(&typed, Typed::Failed(why) if why.contains("copy mode")), "{typed:?}");
        assert_eq!(got, Vec::<String>::new());
        // A turn running: no text, as a dialog it brings up would take the keys.
        let (got, typed) = in_tmux("working", "", |t| type_checked(t, "hi", None));
        assert_eq!((typed, got), (Typed::Busy, Vec::<String>::new()));
        // The pane changed after it was read (here a key from elsewhere): no keys, none without
        // a read either.
        let (got, said) = in_tmux("line", "", |t| {
            let unread = t.press(&[Key::Text("a")]).unwrap_err().to_string();
            t.screen().unwrap();
            let wsl = trayward_core::os::system_program("wsl.exe").unwrap();
            let args = ["-d", "Ubuntu", "-e", "tmux", "-S", &t.socket, "send-keys", "-t", &t.pane, "x"];
            trayward_core::os::run(wsl.as_os_str(), &args, Duration::from_secs(20)).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            (unread, t.press(&[Key::Text("hi")]).unwrap_err().to_string())
        });
        assert!(said.0.contains("changed") && said.1.contains("changed"), "{said:?}");
        assert_eq!(got, ["x"]);
    }

    /// Starts a Python program in a new tmux session in Ubuntu showing an input line holding
    /// `draft` (`line`; `ticking`: with a status line that changes by itself), a permission
    /// dialog (`dialog`) or a turn running (`working`), runs
    /// `work` on its pane, and returns what the program read (one read a line) and what `work`
    /// said.
    fn in_tmux<R>(mode: &str, draft: &str, work: impl FnOnce(&Tmux) -> R) -> (Vec<String>, R) {
        let wsl = trayward_core::os::system_program("wsl.exe").unwrap();
        let sh = |script: &str, args: &[&str]| {
            let mut all = vec!["-d", "Ubuntu", "-e", "sh", "-c", script, "sh"];
            all.extend_from_slice(args);
            trayward_core::os::run(wsl.as_os_str(), &all, Duration::from_secs(20)).unwrap().stdout_text()
        };
        let name = format!("trayward-test-{}-{}", std::process::id(), NODES.fetch_add(1, SeqCst));
        let log = format!("/tmp/{name}.log");
        let fake = r#"import json, os, select, sys, termios, tty
log, mode, typed = sys.argv[1], sys.argv[2], sys.argv[3]
rule = "─" * 60
working = mode == "working"
tick = 0
def draw():
    first, *more = typed.split("\n")
    footer = "  ⏸ manual mode on · esc to interrupt" if working else "  ? for shortcuts"
    if mode == "ticking":
        footer += f"\r\n  🕒 {tick}"
    rows = "".join(f"  {m}\r\n" for m in more)
    sys.stdout.write(f"\x1b[2J\x1b[H● Done.\r\n{rule}\r\n❯ {first}\r\n{rows}{rule}\r\n{footer}")
    sys.stdout.flush()
if mode == "dialog":
    sys.stdout.write(f"● Done.\r\n{rule}\r\n Bash command\r\n rm -f probe.txt\r\n Do you want to proceed?\r\n")
    sys.stdout.write(" ❯ 1. Yes\r\n   2. Yes, and don't ask again for rm commands\r\n   3. No\r\n Esc to cancel · Tab to amend")
    sys.stdout.flush()
else:
    draw()
tty.setraw(0)
open(log + ".ready", "w").close()
while True:
    # A status line that changes by itself, as a clock in it would.
    if mode == "ticking" and not select.select([0], [], [], 0.05)[0]:
        tick += 1
        draw()
        continue
    data = os.read(0, 4096).decode("utf-8", "replace")
    with open(log, "a") as f:
        f.write(json.dumps(data) + "\n")
    if mode == "dialog":
        typed, mode = "", "line"
        draw()
        continue
    for c in data:
        if working and c == "\x1b":
            working = False
        elif c == "\x7f":
            typed = typed[:-1]
        elif c != "\r":
            typed += c
        elif typed.endswith("\\"):
            typed = typed[:-1] + "\n"
        else:
            typed = ""
    draw()
"#;
        let start = r#"n=$1; l=$2; shift 2
tmux new-session -d -s "$n" -x 100 -y 30 python3 -c "$@" || exit 1
i=0; while [ ! -e "$l.ready" ] && [ $i -lt 50 ]; do sleep 0.1; i=$((i+1)); done
sleep 0.2
tmux display-message -p -t "$n" '#{socket_path} #{pane_id}'"#;
        let said = sh(start, &[&name, &log, fake, &log, mode, draft]);
        let (socket, pane) = said.trim().rsplit_once(' ').map(|(s, p)| (s.to_string(), p.to_string())).unwrap();
        let tmux = Tmux::new("Ubuntu".into(), socket, pane, Instant::now() + Duration::from_secs(60));
        let said = work(&tmux);
        std::thread::sleep(Duration::from_millis(500));
        let read = sh(r#"cat "$2"; tmux kill-session -t "$1"; rm -f "$2" "$2.ready""#, &[&name, &log]);
        let got = read.lines().map(|l| serde_json::from_str::<String>(l).unwrap()).collect();
        (got, said)
    }

    /// The marker reaches a console a moment after it's written: looked for a while, the
    /// console that shows it, the first of several that share it.
    #[test]
    fn waits_for_the_marker_to_reach_the_console() {
        let later = Instant::now() + LOCAL_TIME;
        let reads = std::cell::Cell::new(0);
        // wsl.exe (8) started another (9) in its console: both show it, from the third read;
        // another terminal's (7) never does.
        let titles = |pids: &[u32]| {
            reads.set(reads.get() + 1);
            let title = |p: u32| if p == 7 || reads.get() < 3 { "✳ Fix the cart" } else { "Trayward 1a" };
            pids.iter().map(|&p| (p, title(p).to_string())).collect::<HashMap<_, _>>()
        };
        let t = table(&[(9, 8, "wsl.exe"), (8, 1, "wsl.exe"), (7, 1, "wsl.exe")]);
        assert_eq!(marked_console(&[7, 8, 9], "Trayward 1a", &t, &titles, later), Some(8));
        assert_eq!(reads.get(), 3);
        // Never there: not found, once the wait is over (or the job's time).
        let none = |_: &[u32]| HashMap::new();
        let start = Instant::now();
        assert_eq!(marked_console(&[7], "Trayward 1a", &t, &none, later), None);
        assert!(start.elapsed() >= TAB_WAIT);
        assert_eq!(marked_console(&[7], "Trayward 1a", &t, &none, Instant::now()), None);
    }

    #[test]
    fn tells_a_linux_terminal_and_the_programs_wsl_runs_it_in() {
        assert!(linux_terminal("/dev/pts/18"));
        for no in ["/dev/pts/", "/dev/pts/1a", "/dev/tty1", "/dev/pts/1/../x", "socket:[123]", ""] {
            assert!(!linux_terminal(no), "{no}");
        }
        assert!(wsl_host("wsl.exe", "Ubuntu") && wsl_host("WSL.EXE", "Debian"));
        assert!(wsl_host("ubuntu2204.exe", "Ubuntu-22.04") && wsl_host("bash.exe", "Ubuntu"));
        assert!(!wsl_host("code.exe", "Ubuntu") && !wsl_host("ubuntu.dll", "Ubuntu") && !wsl_host("x.exe", ""));
    }
}
