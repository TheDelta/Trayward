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
use trayward_core::web::screen::{self, Dialog, Line};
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

/// When the helper started (see [`HELPER_DEADLINE`]).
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
            "unreachable" => Typed::Unreachable,
            other => Typed::Failed(other.strip_prefix("failed ").unwrap_or(other).to_string()),
        }
    }
}

/// The helper that works in a session's console: attaches to the console of process `pid`
/// (if it's still the one that started then, `started`: else the pid is another's by now)
/// and, by `mode`, types the text of [`TEXT_VAR`] and Enter if it may ([`type_checked`]),
/// reads the dialog it shows ([`look_checked`]) or answers it with the answer of
/// [`ANSWER_VAR`] ([`answer_checked`]); it writes what became of it.
fn console_helper(mode: &str, pid: Option<&String>, started: Option<&String>) -> i32 {
    use std::io::Write;
    use std::os::windows::io::AsHandle;
    let Some(pid) = pid.and_then(|a| a.parse::<u32>().ok()) else { return 2 };
    let started = started.and_then(|a| a.parse::<u64>().ok()).filter(|&s| s != 0);
    let out = std::io::stdout().as_handle().try_clone_to_owned().map(std::fs::File::from);
    let said = in_console(pid, started, || match mode {
        // SAFETY: (each) run while attached to the console, as they need.
        TYPE => unsafe { type_checked(&std::env::var(TEXT_VAR).unwrap_or_default(), Some(AT_PC)) }.line(),
        // SAFETY: as above.
        LOOK => unsafe { look_checked() },
        // SAFETY: as above.
        STOP => unsafe { stop_checked() }.line(),
        _ => match serde_json::from_str::<Answer>(&std::env::var(ANSWER_VAR).unwrap_or_default()) {
            // SAFETY: as above.
            Ok(answer) => unsafe { answer_checked(&answer, (mode == ANSWER).then_some(AT_PC)) }.line(),
            Err(e) => Typed::Failed(e.to_string()).line(),
        },
    });
    if let Ok(mut out) = out {
        let _ = writeln!(out, "{said}");
    }
    0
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

/// Stops the turn the attached console's session works on: Esc, if it shows a turn running
/// (its footer says Esc stops it, and no dialog is in its input line's place, which Esc would
/// refuse); then it looks whether the turn stopped. Not held back while the PC is in use:
/// stopping takes nothing away that's typed there.
///
/// # Safety
/// The process must be attached to the console.
unsafe fn stop_checked() -> Typed {
    let console = match Console::open() {
        Ok(console) => console,
        Err(e) => return Typed::Failed(e.to_string()),
    };
    let Ok(rows) = console.screen() else { return Typed::Unseen };
    if !screen::working(&rows) {
        return Typed::Idle;
    }
    // A draft in the line: Esc would close its suggestions, or switch vim's mode, instead.
    if matches!(screen::input_line(&rows), Line::Holds(_)) {
        return Typed::Draft;
    }
    const VK_ESCAPE: u16 = 0x1B;
    if let Err(e) = console.write(&[key(0x1B, VK_ESCAPE, true), key(0x1B, VK_ESCAPE, false)]) {
        return Typed::Failed(e.to_string());
    }
    for _ in 0..ANSWER_LOOKS {
        std::thread::sleep(ANSWER_LOOK_GAP);
        if !console.screen().is_ok_and(|rows| screen::working(&rows)) {
            return Typed::Sent;
        }
    }
    Typed::Unsent
}

/// Reads the dialog the attached console shows: `dialog <JSON>`, or `none` when there's
/// none a phone can answer.
///
/// # Safety
/// The process must be attached to the console.
unsafe fn look_checked() -> String {
    let rows = match Console::open().and_then(|c| c.screen()) {
        Ok(rows) => rows,
        Err(e) => return Typed::Failed(e.to_string()).line(),
    };
    match screen::dialog(&rows).map(|d| serde_json::to_string(&d)) {
        Some(Ok(json)) => format!("{DIALOG} {json}"),
        Some(Err(e)) => Typed::Failed(e.to_string()).line(),
        None => Typed::NoDialog.line(),
    }
}

/// Answers the dialog the attached console shows with `answer`'s number key, if it may:
/// nobody used the PC for `at_pc` (none: not asked, for a test), the dialog is the one the
/// answer is for (its key), and the option is one a phone may pick, with that label. Then
/// it looks whether the dialog went: still there, the key wasn't taken (`Unsent`).
///
/// # Safety
/// The process must be attached to the console.
unsafe fn answer_checked(answer: &Answer, at_pc: Option<Duration>) -> Typed {
    if at_pc.is_some_and(|wait| u128::from(crate::win::idle_ms()) < wait.as_millis()) {
        return Typed::InUse;
    }
    let console = match Console::open() {
        Ok(console) => console,
        Err(e) => return Typed::Failed(e.to_string()),
    };
    let shown = match console.screen() {
        Ok(rows) => screen::dialog(&rows),
        Err(e) => return Typed::Failed(e.to_string()),
    };
    let Some(shown) = shown else { return Typed::NoDialog };
    let picks = shown.answers().iter().any(|c| c.number == answer.number && c.label == answer.label);
    let digit = char::from_digit(answer.number, 10).filter(|_| picks);
    let (Some(digit), true) = (digit, shown.key().as_deref() == Some(answer.key.as_str())) else {
        return Typed::Changed;
    };
    if let Err(e) = console.write(&key_presses(&digit.to_string())) {
        return Typed::Failed(e.to_string());
    }
    // Gone, the key was taken; Claude Code may take a moment to show it, so look a few times.
    for _ in 0..ANSWER_LOOKS {
        std::thread::sleep(ANSWER_LOOK_GAP);
        let still = console.screen().ok().and_then(|rows| screen::dialog(&rows)).and_then(|d| d.key());
        if still.as_deref() != Some(answer.key.as_str()) {
            return Typed::Sent;
        }
    }
    Typed::Unsent
}

/// Types `text` into the attached console and presses Enter, if it may: nobody used the PC
/// for `at_pc` (none: not asked, for a test), the screen shows Claude Code's input line
/// empty; Enter only when the line then shows the text whole and the PC wasn't used.
///
/// # Safety
/// The process must be attached to the console.
unsafe fn type_checked(text: &str, at_pc: Option<Duration>) -> Typed {
    if at_pc.is_some_and(|wait| u128::from(crate::win::idle_ms()) < wait.as_millis()) {
        return Typed::InUse;
    }
    let console = match Console::open() {
        Ok(console) => console,
        Err(e) => return Typed::Failed(e.to_string()),
    };
    // A dialog on the screen takes the keys (a digit picks an option), whatever else shows.
    let rows = console.screen().ok().filter(|rows| screen::dialog(rows).is_none());
    match rows.map(|rows| screen::input_line(&rows)) {
        Some(Line::Empty) => {}
        Some(Line::Holds(_)) => return Typed::Draft,
        Some(Line::Unseen) | None => return Typed::Unseen,
    }
    let before = crate::win::last_input();
    let used = || at_pc.is_some() && crate::win::last_input() != before;
    // Line by line. A line break as Claude Code takes one typed: a backslash, then Enter;
    // that Enter checked as the last one is (no dialog came up, the line shows what was typed,
    // the PC wasn't used), and afterwards the line must still hold it: broken, not sent.
    let mut typed = String::new();
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            if let Err(e) = console.type_line("\\") {
                return Typed::Failed(e.to_string());
            }
            std::thread::sleep(LINE_LOOK);
            let shows = |rows: &[String], text: &str| screen::dialog(rows).is_none() && screen::shows(rows, text);
            if !console.screen().is_ok_and(|rows| shows(&rows, &format!("{typed}\\"))) || used() {
                return Typed::Unsent;
            }
            if let Err(e) = console.write(&enter()) {
                return Typed::Failed(e.to_string());
            }
            std::thread::sleep(LINE_LOOK);
            if !console.screen().is_ok_and(|rows| shows(&rows, &typed)) {
                return Typed::Unsent;
            }
            typed.push('\n');
        }
        if let Err(e) = console.type_line(line) {
            return Typed::Failed(e.to_string());
        }
        typed.push_str(line);
    }
    std::thread::sleep(ENTER_AFTER);
    // Still no dialog: one that came up meanwhile would take Enter as its first option.
    let shown = console.screen().is_ok_and(|rows| screen::dialog(&rows).is_none() && screen::shows(&rows, text));
    if !shown || used() {
        return Typed::Unsent;
    }
    if let Err(e) = console.write(&enter()) {
        return Typed::Failed(e.to_string());
    }
    // Sent, the line is empty again (or the session shows something else now). The text
    // still there: Enter went elsewhere (a suggestion list took it), it waits unsent.
    std::thread::sleep(ENTER_AFTER);
    match console.screen().map(|rows| screen::input_line(&rows)) {
        Ok(Line::Holds(_)) => Typed::Unsent,
        _ => Typed::Sent,
    }
}

/// The attached console's input and screen.
struct Console {
    input: std::fs::File,
    output: std::fs::File,
}

impl Console {
    /// The console this process is attached to, whatever its own stdin and stdout are.
    fn open() -> std::io::Result<Console> {
        let open = |name: &str| std::fs::OpenOptions::new().read(true).write(true).open(name);
        Ok(Console { input: open("CONIN$")?, output: open("CONOUT$")? })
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

    /// Types `line` (no line break in it), in parts ([`PART`]).
    fn type_line(&self, line: &str) -> std::io::Result<()> {
        let chars: Vec<char> = line.chars().collect();
        for (n, part) in chars.chunks(PART).enumerate() {
            if n > 0 {
                std::thread::sleep(PART_GAP);
            }
            self.write(&key_presses(&part.iter().collect::<String>()))?;
        }
        Ok(())
    }

    /// What the console shows now: its visible rows, top to bottom. Where the user scrolled a
    /// console window up, away from its cursor, the rows as high as its window that end at the
    /// cursor's (and the few below it) instead: what Claude Code shows now, not an old screen.
    fn screen(&self) -> std::io::Result<Vec<String>> {
        let handle = Console::handle(&self.output);
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        // SAFETY: the console's screen handle, open while `self` lives; a valid out-pointer.
        unsafe { GetConsoleScreenBufferInfo(handle, &mut info) }.map_err(std::io::Error::other)?;
        let view = info.srWindow;
        let width = usize::try_from(i32::from(view.Right) - i32::from(view.Left) + 1).unwrap_or(0);
        let (cursor, last) = (i32::from(info.dwCursorPosition.Y), i32::from(info.dwSize.Y) - 1);
        let (mut top, mut bottom) = (i32::from(view.Top), i32::from(view.Bottom));
        if cursor < top || cursor > bottom {
            let height = bottom - top;
            bottom = (cursor + screen::FOOTER_MAX as i32).min(last);
            top = (bottom - height).max(0);
        }
        let mut rows = Vec::new();
        let mut cells = vec![0u16; width];
        for y in top..=bottom {
            let y = i16::try_from(y).unwrap_or(i16::MAX);
            let mut read = 0u32;
            // SAFETY: as above; `cells` is written within its length.
            unsafe { ReadConsoleOutputCharacterW(handle, &mut cells, COORD { X: view.Left, Y: y }, &mut read) }
                .map_err(std::io::Error::other)?;
            let row = String::from_utf16_lossy(cells.get(..read as usize).unwrap_or_default());
            rows.push(row.trim_end().to_string());
        }
        Ok(rows)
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
    let out = trayward_core::os::run_env(exe.as_os_str(), &[ARG, mode, &pid, &started], env, TYPE_TIMEOUT)
        .map_err(|e| Typed::Failed(e.to_string()))?;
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

/// Why a text wasn't sent, for the user (none: it was).
pub fn typed_why(typed: &Typed) -> Option<String> {
    let t = |text| Some(crate::i18n::t(text).to_string());
    match typed {
        Typed::Sent => None,
        Typed::Gone => t("The terminal of this session is gone: the session has ended."),
        Typed::InUse => t("The PC was in use a moment ago, so nothing was typed."),
        Typed::Draft => t("The session's input line holds a text already, so nothing was typed."),
        Typed::Unseen => t(
            "Claude Code's input line wasn't showing in the session's terminal (a question or menu in its place?), so nothing was typed.",
        ),
        Typed::Unsent => {
            t("Typed, but not sent: the input line didn't show it whole, or the PC was used. It waits there.")
        }
        Typed::NoDialog => t("The session shows no dialog that can be answered from a phone."),
        Typed::Changed => t("The session's dialog isn't the one the phone answered any more, so nothing was pressed."),
        Typed::Idle => t("The session showed no turn running, so nothing was pressed."),
        Typed::Unreachable => t("Its terminal is in VS Code's WSL window, which Trayward can't type into or read."),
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

/// Inside the distribution: whether process `$1` is still the one (its name `$3`, and its
/// start time `$2` in clock ticks, if known), then `vscode` if it runs under VS Code's server
/// (a terminal of VS Code's WSL window, which is no console on Windows), else its terminal
/// (the first of its standard files that is one).
const TTY_SCRIPT: &str = r#"p=$1; s=$2; c=$3
[ "$(cat /proc/$p/comm 2>/dev/null)" = "$c" ] || exit 3
t=$(sed 's/.*) //' /proc/$p/stat | cut -d' ' -f20)
[ -z "$s" ] || [ "$t" = "$s" ] || exit 4
q=$p
for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16; do
  q=$(sed 's/.*) //' /proc/$q/stat 2>/dev/null | cut -d' ' -f2)
  [ -n "$q" ] && [ "$q" -gt 1 ] || break
  case "$(tr '\0' ' ' < /proc/$q/cmdline 2>/dev/null)" in *.vscode-server/*) echo vscode; exit 0;; esac
done
for f in 0 1 2; do
  case "$(readlink /proc/$p/fd/$f)" in /dev/pts/*) readlink /proc/$p/fd/$f; exit 0;; esac
done
exit 5"#;
/// Inside the distribution: terminal `$1`'s title to `$2` (OSC 0, which shows nothing).
const MARK_SCRIPT: &str = r#"printf '\033]0;%s\007' "$2" > "$1""#;

/// The consoles found for sessions in WSL, by distribution and Linux process: the Windows
/// process attached to it, and that one's start time.
static WSL_CONSOLES: Mutex<Option<HashMap<WslProcess, (u32, u64)>>> = Mutex::new(None);

/// A process in WSL: its distribution, its process id there.
type WslProcess = (String, u32);

/// Whether sessions in WSL can be reached, by distribution and Linux process: their
/// terminal is a console on Windows (yes), one of VS Code's WSL window (no), or it's being
/// found out (none).
static WSL_REACH: std::sync::LazyLock<Mutex<HashMap<WslProcess, Option<bool>>>> =
    std::sync::LazyLock::new(Mutex::default);

fn reach() -> std::sync::MutexGuard<'static, HashMap<WslProcess, Option<bool>>> {
    WSL_REACH.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `place`'s terminal can be typed into and read: a session on Windows can; one in
/// WSL if it isn't in VS Code's WSL window. Not known yet: none, and it's found out on a
/// thread of its own (once per session process), for the next time it's asked.
pub fn reachable(place: &Place) -> Option<bool> {
    let Place::Wsl(distro, pid, started) = place else { return Some(true) };
    let key = (distro.clone(), *pid);
    if let Some(known) = reach().get(&key) {
        return *known;
    }
    reach().insert(key.clone(), None);
    let (distro, pid, started) = (distro.clone(), *pid, *started);
    std::thread::spawn(move || {
        let found = trayward_core::os::system_program("wsl.exe").and_then(|wsl| {
            let (p, s) = (pid.to_string(), started.map(|s| s.to_string()).unwrap_or_default());
            let args = ["-d", &distro, "-e", "sh", "-c", TTY_SCRIPT, "sh", &p, &s, "claude"];
            trayward_core::os::run(wsl.as_os_str(), &args, WSL_TIMEOUT).ok()
        });
        let tty = found.map(|out| out.stdout_text().trim().to_string()).unwrap_or_default();
        reach().insert(key, Some(linux_terminal(&tty)));
    });
    None
}

/// Where a session's Claude Code runs, as Trayward reaches its terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// On Windows: its process, and that one's start time.
    Windows(u32, Option<u64>),
    /// In WSL: the distribution, its Linux process and that one's start time (clock ticks).
    Wsl(String, u32, Option<u64>),
}

/// The console `place`'s terminal is, on Windows: a process attached to it, and that one's
/// start time. A WSL session's is found once ([`find_wsl_console`]) and kept while that
/// process lives. On a thread of its own: finding one runs `wsl.exe` and the helper.
pub fn console_of(place: &Place) -> Result<(u32, Option<u64>), Typed> {
    let (distro, pid, started) = match place {
        Place::Windows(pid, started) => return Ok((*pid, *started)),
        Place::Wsl(distro, pid, started) => (distro, *pid, *started),
    };
    let key = (distro.clone(), pid);
    let kept = WSL_CONSOLES.lock().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(|m| m.get(&key).copied());
    if let Some((win, win_started)) = kept.filter(|&(win, s)| crate::win::process_start_time(win) == Some(s)) {
        return Ok((win, Some(win_started)));
    }
    let found = find_wsl_console(distro, pid, started, "claude", &titles, &set_title);
    if found == Err(Typed::Unreachable) {
        reach().insert(key.clone(), Some(false));
    }
    let (win, win_started) = found?;
    WSL_CONSOLES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(key, (win, win_started));
    Ok((win, Some(win_started)))
}

/// Finds the console of the terminal process `pid` (named `comm`, started at `started`) runs
/// in, in WSL distribution `distro`: see the section's comment. `titles` reads consoles' titles
/// and `set_title` sets one's ([`titles`], [`set_title`]: through the helper).
fn find_wsl_console(
    distro: &str,
    pid: u32,
    started: Option<u64>,
    comm: &str,
    titles: &dyn Fn(&[u32]) -> HashMap<u32, String>,
    set_title: &dyn Fn(u32, &str),
) -> Result<(u32, u64), Typed> {
    let not_found = || Typed::Failed(crate::i18n::t("its terminal on Windows wasn't found").to_string());
    let wsl = trayward_core::os::system_program("wsl.exe").ok_or_else(not_found)?;
    let run = |script: &str, args: &[&str]| -> Result<String, Typed> {
        let mut all = vec!["-d", distro, "-e", "sh", "-c", script, "sh"];
        all.extend_from_slice(args);
        let out = trayward_core::os::run(wsl.as_os_str(), &all, WSL_TIMEOUT).map_err(Typed::Failed)?;
        Ok(out.stdout_text())
    };
    let (pid, started) = (pid.to_string(), started.map(|s| s.to_string()).unwrap_or_default());
    // Still that process (else it's gone), and its terminal.
    let tty = run(TTY_SCRIPT, &[&pid, &started, comm])?;
    let tty = tty.trim();
    if tty == "vscode" {
        return Err(Typed::Unreachable);
    }
    if !linux_terminal(tty) {
        return Err(Typed::Gone);
    }
    // The consoles it may be in: those of the programs WSL starts a terminal's shell through.
    let table = crate::win::process_table();
    let candidates: Vec<u32> = table.iter().filter(|(_, e)| wsl_host(&e.exe, distro)).map(|(p, _)| *p).collect();
    if candidates.is_empty() {
        return Err(not_found());
    }
    let before = titles(&candidates);
    let mut bytes = [0u8; 8];
    trayward_core::os::random(&mut bytes).map_err(Typed::Failed)?;
    let marker = format!("Trayward {}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>());
    run(MARK_SCRIPT, &[tty, &marker])?;
    let marked: Vec<u32> = titles(&candidates).into_iter().filter(|(_, t)| *t == marker).map(|(p, _)| p).collect();
    // Several processes share a console (wsl.exe starts itself again in it): the first that
    // isn't another's child among them.
    let topmost = marked.iter().copied().find(|p| table.get(p).is_none_or(|e| !marked.contains(&e.parent)));
    let win = topmost.or_else(|| marked.first().copied()).ok_or_else(not_found)?;
    // Its title back: Claude Code sets its own again as it goes.
    if let Some(old) = before.get(&win) {
        set_title(win, old);
    }
    let win_started = crate::win::process_start_time(win).ok_or_else(not_found)?;
    Ok((win, win_started))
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
    /// nothing. Needs Node; run by hand (`cargo test -p trayward a_console -- --ignored
    /// --test-threads=1`): each attaches the test process to another console for a moment,
    /// so they run one at a time.
    #[test]
    #[ignore = "attaches the test process to another console; needs Node"]
    fn types_into_a_console() {
        let text = "grüße 🎉 world 中文\nand a second line";
        let (got, typed) = type_into_node("", text);
        assert_eq!(typed, Typed::Sent, "{got:?}");
        assert_eq!(got.last().map(String::as_str), Some("\r"), "Enter on its own: {got:?}");
        // A line break as a backslash and Enter.
        assert_eq!(got[..got.len() - 1].concat(), text.replace('\n', "\\\r"));
        let (got, typed) = type_into_node("half a thought", "hi");
        assert_eq!((typed, got), (Typed::Draft, Vec::new()));
    }

    /// Starts Node in a console of its own (no window), showing an input line holding
    /// `draft`, types `text` there as the helper does, and returns what Node read and what
    /// became of the text.
    fn type_into_node(draft: &str, text: &str) -> (Vec<String>, Typed) {
        // SAFETY: run while attached, as it needs.
        in_node("line", draft, || unsafe { type_checked(text, None) }, |typed| *typed == Typed::Sent)
    }

    /// Reads and answers a permission dialog in a real console: a Node program shows one as
    /// Claude Code draws it, reading its console raw; it gets the number key alone, and shows
    /// its input line then. An answer for another dialog presses nothing. Needs Node; run by
    /// hand (`cargo test -p trayward a_console -- --ignored --test-threads=1`).
    #[test]
    #[ignore = "attaches the test process to another console; needs Node"]
    fn answers_a_dialog_in_a_console() {
        // SAFETY: run while attached, as it needs.
        let (got, said) = in_node("dialog", "", || unsafe { look_checked() }, |_| false);
        assert!(got.is_empty(), "reading presses nothing: {got:?}");
        let json = said.strip_prefix("dialog ").unwrap_or_else(|| panic!("{said}"));
        let shown: Dialog = serde_json::from_str(json).unwrap();
        assert_eq!(shown.text.last().map(String::as_str), Some("Do you want to proceed?"));
        let no = shown.answers().iter().find(|c| c.label == "No").map(|c| c.number).unwrap();
        let answer = |key: String| Answer { number: no, label: "No".into(), key };
        // Not that dialog any more: nothing pressed.
        let other = answer("0".repeat(64));
        // SAFETY: as above.
        let (got, typed) = in_node("dialog", "", || unsafe { answer_checked(&other, None) }, |_| false);
        assert_eq!((typed, got), (Typed::Changed, Vec::<String>::new()));
        let right = answer(shown.key().unwrap());
        // SAFETY: as above.
        let (got, typed) = in_node("dialog", "", || unsafe { answer_checked(&right, None) }, |t| *t == Typed::Sent);
        assert_eq!(typed, Typed::Sent, "{got:?}");
        assert_eq!(got, [no.to_string()], "the number alone");
    }

    /// Stops a turn in a real console: a Node program shows one running as Claude Code does
    /// (its footer says Esc stops it); it gets Esc alone, and shows the turn stopped. With no
    /// turn running, nothing is pressed. Needs Node; run by hand as the others.
    #[test]
    #[ignore = "attaches the test process to another console; needs Node"]
    fn stops_a_turn_in_a_console() {
        // SAFETY: run while attached, as it needs.
        let (got, typed) = in_node("line", "", || unsafe { stop_checked() }, |_| false);
        assert_eq!((typed, got), (Typed::Idle, Vec::<String>::new()));
        // A draft in the line: Esc would act on it, not stop the turn.
        // SAFETY: as above.
        let (got, typed) = in_node("working", "half a thought", || unsafe { stop_checked() }, |_| false);
        assert_eq!((typed, got), (Typed::Draft, Vec::<String>::new()));
        // SAFETY: as above.
        let (got, typed) = in_node("working", "", || unsafe { stop_checked() }, |t| *t == Typed::Sent);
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
let working = process.argv[2] === "working";
let typed = process.argv[3] ?? "";
// The input line between two rules, its other lines below it, as Claude Code draws them.
const draw = () => {
  const [first, ...more] = typed.split("\n");
  const rows = more.map((m) => `  ${m}\n`).join("");
  const footer = working ? "  ⏸ manual mode on · esc to interrupt" : "  ? for shortcuts";
  out.write(`\x1b[2J\x1b[H● Done.\n${rule}\n❯ ${first}\n${rows}${rule}\n${footer}`);
};
if (dialog) {
  out.write(`● Done.\n${rule}\n Bash command\n rm -f probe.txt\n Do you want to proceed?\n`);
  out.write(` ❯ 1. Yes\n   2. Yes, and don't ask again for rm commands\n   3. No\n Esc to cancel · Tab to amend`);
} else draw();
input.setRawMode(true);
input.on("data", (d) => {
  fs.appendFileSync(process.argv[1], JSON.stringify(d.toString()) + "\n");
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
    if (c !== "\r") typed += c;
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

    /// How many Node programs the tests started, for each its own folder.
    static NODES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    use std::sync::atomic::Ordering::SeqCst;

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
            assert_eq!(typed_why(&typed).is_none(), typed == Typed::Sent);
        }
        // Nothing written: it ended with its console.
        assert_eq!(Typed::parse(""), Typed::Gone);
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
        // SAFETY: back to this test's own console (reading the titles attached elsewhere).
        let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        let table = crate::win::process_table();
        let _ = read(&["-d", "Ubuntu", "-e", "sh", "-c", &format!("kill {pid}; rm -f {file}")]);
        let (win, _) = found.unwrap();
        // The console's process: the wsl.exe started here, or the one it started in its console.
        assert!(win == child || table.get(&win).is_some_and(|e| e.parent == child), "{win} vs {child}");
        assert_eq!(other, Err(Typed::Gone));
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
