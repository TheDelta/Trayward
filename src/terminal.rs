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
//! An agent that keeps writing its title (Codex, whose title has a spinner) takes the
//! marker away before the terminal shows it. Its terminal is found by that title then,
//! without the spinner ([`stem`]), if it's the only one with it.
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
//! moment and the screen shows Claude Code's input line empty, and presses Enter only when the
//! line then shows the text whole and the PC still wasn't used: the core's checks
//! (`trayward_core::terminal`), the same for a tmux pane in WSL; else the text isn't sent, and
//! it says why ([`Typed`]).

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use trayward_core::terminal::tmux::{self, Resolved, Shell, TTY_SCRIPT, Tmux, resolved};
use trayward_core::terminal::{
    DIALOG, Key, PART, PART_GAP, Pc, Term, TypingCost, answer_checked, dialog_of, look_line, stop_checked, type_checked,
};
pub use trayward_core::terminal::{Press, TYPE_TIMEOUT, Typed};
use trayward_core::web::router::Answer;
use trayward_core::web::screen::{self, Dialog};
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
/// trayward-terminal <pid> <its start time or 0> <VS Code's pid or 0> <the folder's window name or "">`.
/// Trayward's own, not for anything else to call: it can change with any version.
pub const ARG: &str = "trayward-terminal";
/// How long the helper gets: it waits for a tab's new name, and going through all
/// of VS Code's windows takes seconds.
const LOOK_TIMEOUT: Duration = Duration::from_secs(20);
/// The helper's own limit, well before it's stopped: it gives up looking in time to
/// put the console's title back, also when UI Automation's own limits run out on the way.
const HELPER_DEADLINE: Duration = Duration::from_secs(10);

/// The helper's first argument (after [`ARG`]) to type: `trayward.exe trayward-terminal
/// type <pid> <its start time or 0>`, with the text in [`TEXT_VAR`].
const TYPE: &str = "type";
/// The helper's environment variable with the text it types.
const TEXT_VAR: &str = "TRAYWARD_TYPE_TEXT";
/// The helper's first argument to read the dialog a session shows: `look <pid> <its start
/// time or 0>`; it writes [`DIALOG`] and the dialog as JSON, or why not.
const LOOK: &str = "look";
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
/// The PC as Windows says: how long since its keyboard or mouse was last used.
struct WinPc;

impl Pc for WinPc {
    fn idle(&self) -> Option<Duration> {
        crate::win::last_input().map(|_| Duration::from_millis(crate::win::idle_ms()))
    }
}

/// A WSL distribution, which a tmux pane's scripts run in (`wsl.exe -d <it> -e sh -c …`); what
/// goes in the environment reaches it through `WSLENV`, as it is.
pub struct Wsl(pub String);

impl Shell for Wsl {
    fn run(
        &self,
        script: &str,
        args: &[&str],
        env: &[(&str, &str)],
        time: Duration,
    ) -> Result<trayward_core::os::Output, String> {
        let wsl = trayward_core::os::system_program("wsl.exe").ok_or("wsl.exe")?;
        let mut all = vec!["-d", self.0.as_str(), "-e", "sh", "-c", script, "sh"];
        all.extend_from_slice(args);
        let names: Vec<String> = env.iter().map(|(name, _)| format!("{name}/u")).collect();
        let wslenv = match std::env::var("WSLENV") {
            Ok(had) if !had.is_empty() => std::iter::once(had).chain(names).collect::<Vec<_>>().join(":"),
            _ => names.join(":"),
        };
        let mut env = env.to_vec();
        if !env.is_empty() {
            env.push(("WSLENV", &wslenv));
        }
        trayward_core::os::run_env(wsl.as_os_str(), &all, &env, time)
    }
}

/// Why a text wasn't sent, a dialog not answered or a turn not stopped (`press`), for the
/// user (none: it was): the core's words, but for a terminal Windows can't reach.
pub fn typed_why(press: Press, typed: &Typed) -> Option<String> {
    match typed {
        Typed::Unreachable => Some(
            crate::i18n::t(
                "Its terminal is in VS Code's WSL window, which Trayward can't type into or read. Started in tmux there, it can.",
            )
            .to_string(),
        ),
        _ => trayward_core::terminal::typed_why(press, typed),
    }
}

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
            Some(p) if VSCODE_EXES.iter().any(|x| p.name.eq_ignore_ascii_case(x)) => found = Some(at),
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
    /// Windows doesn't let Trayward attach to it: it may run as administrator.
    Refused,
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
            Looked::Refused => "refused".into(),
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
            Some("refused") => Looked::Refused,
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

/// The helper: attaches to the console of process `pid` (if it's still the one that started
/// then), finds its window (and tab or terminal), and writes what it found. `args` are the ones after [`ARG`].
/// Returns the exit code.
pub fn helper(args: &[String]) -> i32 {
    use std::io::Write;
    use std::os::windows::io::AsHandle;
    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    if let Some(mode) = args.first().filter(|a| [TYPE, LOOK, ANSWER, ANSWER_HERE, STOP].contains(&a.as_str())) {
        return console_helper(mode, args.get(1), args.get(2));
    }
    if let Some(mode) = args.first().filter(|a| [TITLES, SET_TITLE].contains(&a.as_str())) {
        return title_helper(mode == SET_TITLE, args.get(1..).unwrap_or_default());
    }
    let _ = HELPER_START.set(Instant::now());
    let Some(pid) = args.first().and_then(|a| a.parse::<u32>().ok()) else { return 2 };
    let started = args.get(1).and_then(|a| a.parse::<u64>().ok()).filter(|&s| s != 0);
    let code = args.get(2).and_then(|a| a.parse::<u32>().ok()).filter(|&c| c != 0);
    let folder = args.get(3).map(String::as_str).filter(|f| !f.is_empty());
    // Where to write, taken before attaching: a console brings its own output along.
    let out = std::io::stdout().as_handle().try_clone_to_owned().map(std::fs::File::from);
    // SAFETY: attaching to and detaching from another process's console; this
    // process does nothing else.
    let found = unsafe {
        let _ = FreeConsole();
        if !trayward_core::os::process_alive(pid, started) {
            // Ended, and its id may be another program's by now.
            Looked::Gone
        } else if let Err(e) = AttachConsole(pid) {
            if e.code() == ERROR_ACCESS_DENIED.to_hresult() { Looked::Refused } else { Looked::Gone }
        } else {
            // After attaching: a handler set before is dropped by it.
            let _ = SetConsoleCtrlHandler(Some(console_event), true);
            let found = match code {
                // In VS Code: its window that shows this terminal.
                Some(code) => with_marker(|marker, title| find_in_vscode(code, folder, marker, title))
                    .flatten()
                    .map_or(Looked::Nothing, |(window, number)| Looked::Terminal(window.0 as isize, number)),
                None => match console_window() {
                    Some((window, tabs)) => {
                        if tabs {
                            with_marker(|marker, title| find_and_select(window, marker, title));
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
            TYPE => type_checked(&console, &std::env::var(TEXT_VAR).unwrap_or_default(), Some(&WinPc)).line(),
            LOOK => look_line(&console),
            STOP => stop_checked(&console).line(),
            _ => match serde_json::from_str::<Answer>(&std::env::var(ANSWER_VAR).unwrap_or_default()) {
                Ok(answer) => answer_checked(&console, &answer, (mode == ANSWER).then_some(&WinPc as &dyn Pc)).line(),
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

    fn in_time(&self, cost: TypingCost) -> bool {
        console_fits(cost.runs, cost.waits, self.until.saturating_duration_since(Instant::now()))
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

/// Where a session's keys go: the console of a process on Windows (and that one's start
/// time), or a tmux pane in WSL.
pub enum Target {
    Console(u32, Option<u64>),
    Tmux(Tmux<Wsl>),
}

/// Types `text` and Enter into `target`, if it may (see `type_checked`): what became of it.
/// On a thread of its own.
pub fn type_to(target: &Target, text: &str) -> Typed {
    match target {
        Target::Console(pid, started) => type_into(*pid, *started, text),
        Target::Tmux(tmux) => type_checked(tmux, text, Some(&WinPc)),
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
        Target::Tmux(tmux) => answer_checked(tmux, answer, (!here).then_some(&WinPc as &dyn Pc)),
    }
}

/// Stops the turn `target`'s session works on (see `stop_checked`). On a thread of its own.
pub fn stop_at(target: &Target) -> Typed {
    match target {
        Target::Console(pid, started) => stop_into(*pid, *started),
        Target::Tmux(tmux) => stop_checked(tmux),
    }
}

/// For a phone's job (`trayward_core::terminal::jobs`).
impl trayward_core::terminal::jobs::Target for Target {
    fn send(&self, text: &str) -> Typed {
        type_to(self, text)
    }

    fn answer(&self, answer: &Answer) -> Typed {
        answer_to(self, answer, false)
    }

    fn stop(&self) -> Typed {
        stop_at(self)
    }

    fn look(&self) -> Result<Dialog, Typed> {
        look_at(self)
    }
}

/// Why the terminal couldn't be looked at, for the user.
fn look_failed(e: impl std::fmt::Display) -> String {
    crate::i18n::f("Couldn't look at the terminal: {0}", &[&e.to_string()])
}

/// Starts the helper (`exe`: Trayward itself) for the console of process `pid` (that started
/// at `started`) and reads what it found.
fn look(
    exe: &std::path::Path,
    (pid, started): (u32, Option<u64>),
    code: Option<u32>,
    folder: Option<&str>,
) -> Result<Looked, String> {
    let (pid, started, code) = (pid.to_string(), started.unwrap_or(0).to_string(), code.unwrap_or(0).to_string());
    let args = [ARG, pid.as_str(), started.as_str(), code.as_str(), folder.unwrap_or("")];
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

/// What VS Code calls the window of the folder `cwd`: its name, or the start of the user's own
/// title (`template` gives it, by the editor's program). None outside VS Code (`editor`).
fn editor_window(editor: Option<&str>, cwd: &str, template: impl Fn(&str) -> Option<String>) -> Option<String> {
    let editor = editor.filter(|_| !cwd.is_empty())?;
    Some(crate::vscode::window_name(std::path::Path::new(cwd), template(editor).as_deref()))
}

/// Why there's nothing to look for after what the helper `found`, if so. (`in_editor`: the window
/// may still be found by its folder.)
fn hopeless(found: &Looked, in_editor: bool) -> Option<&'static str> {
    match found {
        Looked::Gone => Some(crate::i18n::t("The terminal of this session is gone: the session has ended.")),
        Looked::Refused if !in_editor => Some(crate::i18n::t(
            "Windows doesn't let Trayward look at this session's terminal. Does it run as administrator?",
        )),
        _ => None,
    }
}

/// Brings the terminal of the Claude process `pid` (that started at `started`) to the front, on its tab.
/// `cwd` is the session's folder (in VS Code, its window is looked at first).
pub fn switch_to(pid: u32, started: Option<u64>, cwd: &str) -> Result<(), String> {
    let table = crate::win::process_table();
    let vscode = vscode_ancestor(&table, pid);
    let editor = vscode.and_then(|p| table.get(&p)).map(|e| e.name.as_str());
    let folder = editor_window(editor, cwd, crate::vscode::user_window_title);
    let exe = std::env::current_exe().map_err(look_failed)?;
    let found = look(&exe, (pid, started), vscode, folder.as_deref())?;
    if let Some(why) = hopeless(&found, vscode.is_some()) {
        return Err(why.to_string());
    }
    let window = match found {
        Looked::Gone | Looked::Refused | Looked::Nothing => None,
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
/// (the terminal shows it as its name; it gets the old one too), then puts the old one back. `None`
/// if the title couldn't be set.
///
/// # Safety
/// The process must be attached to the console.
unsafe fn with_marker<T>(find: impl FnOnce(&str, &str) -> windows::core::Result<T>) -> Option<T> {
    // SAFETY: the caller attached the console.
    let mut old = unsafe { console_title() };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let marker = format!("Trayward {:08x}", nanos ^ std::process::id());
    // SAFETY: setting the attached console's title, put back below.
    if unsafe { SetConsoleTitleW(&HSTRING::from(marker.as_str())) }.is_err() {
        return None;
    }
    let found = find(&marker, &String::from_utf16_lossy(&old)).ok();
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

/// A terminal's title without what moves at its start (a spinner, a state's sign).
fn stem(title: &str) -> &str {
    title.trim_start_matches(|c: char| !c.is_alphanumeric()).trim_end()
}

/// Whether `shown`, what a terminal is named and what may follow it, is the title `stem`.
fn shows(shown: &str, stem: &str) -> bool {
    // Too short to tell one terminal from another.
    if stem.chars().count() < 3 {
        return false;
    }
    let rest = self::stem(shown).strip_prefix(stem);
    rest.is_some_and(|r| r.chars().next().is_none_or(|c| c == ' ' || c == ','))
}

/// A terminal in VS Code: its window, its number, and its element `E` (with the window's root).
type FoundTerminal<E> = (HWND, u32, E);

/// Adds `new` to the terminals found. A terminal's text area (`area`) and its entry in the list
/// are one: the text area, if it has one.
fn add_terminal<E>(found: &mut Vec<FoundTerminal<E>>, new: FoundTerminal<E>, area: bool) {
    match found.iter_mut().find(|t| t.0 == new.0 && t.1 == new.1) {
        Some(known) if area => *known = new,
        Some(_) => {}
        None => found.push(new),
    }
}

/// Waits for VS Code (process `code`) to name a terminal after `marker`: in
/// one of its windows, the terminal's text area is named
/// `Terminal 3, <title> …`. Else the only one that has the session's own `title`.
/// Focuses that terminal and returns its window.
fn find_in_vscode(
    code: u32,
    folder: Option<&str>,
    marker: &str,
    title: &str,
) -> windows::core::Result<Option<(HWND, u32)>> {
    // SAFETY: COM on this thread (the caller's own thread), and UI Automation
    // calls on valid interfaces.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let automation = automation()?;
        let (cache, terminals) = terminal_query(&automation)?;
        // The window named after the session's folder most likely has the
        // terminal: only it at first (VS Code takes a moment to show the new
        // name), then all of them once (going through all takes seconds).
        // Without such a window (a session in a worktree's folder): all of them, as long.
        let all = crate::win::windows_of(code);
        let likely: Vec<_> = all
            .iter()
            .filter(|(_, title)| folder.is_some_and(|f| crate::vscode::title_is(title, f)))
            .cloned()
            .collect();
        let start = Instant::now();
        let own = stem(title);
        let mut last = false;
        while !last {
            last = start.elapsed() >= LIKELY_FIRST;
            let every = last || likely.is_empty();
            let windows = if every { &all } else { &likely };
            // Those with the session's own title, one entry for each terminal.
            let mut same: Vec<FoundTerminal<(IUIAutomationElement, IUIAutomationElement)>> = Vec::new();
            for (window, _) in windows.iter().cloned() {
                if past_deadline(HELPER_START.get()) {
                    return Ok(None);
                }
                let window = window.get();
                let Ok(root) = automation.ElementFromHandle(window) else { continue };
                let Ok(found) = root.FindAllBuildCache(TreeScope_Descendants, &terminals, &cache) else { continue };
                for i in 0..found.Length().unwrap_or(0) {
                    let Ok(e) = found.GetElement(i) else { continue };
                    let Ok(name) = e.CachedName().map(|n| n.display().to_string()) else { continue };
                    let Some(number) = terminal_number(&name, Some(marker)) else {
                        if let Some((number, _)) = terminal_name(&name).filter(|(_, t)| shows(t, own)) {
                            let area = e.CachedControlType().is_ok_and(|t| t == UIA_EditControlTypeId);
                            add_terminal(&mut same, (window, number, (root.clone(), e)), area);
                        }
                        continue;
                    };
                    bring_to_front(window);
                    show_terminal(&automation, &root, &e, number);
                    return Ok(Some((window, number)));
                }
            }
            // The marker had its time to show.
            if every && start.elapsed() >= MARKER_SHOWS {
                if let [(window, number, (root, e))] = same.as_slice() {
                    bring_to_front(*window);
                    show_terminal(&automation, root, e, *number);
                    return Ok(Some((*window, *number)));
                }
            }
            if !last {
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
        while start.elapsed() < Duration::from_millis(800) && !past_deadline(HELPER_START.get()) {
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
/// How long the marker has to show before a terminal counts by the session's own title.
const MARKER_SHOWS: Duration = Duration::from_millis(500);

/// The number of the terminal VS Code names `name`: its text area
/// (`Terminal 3, <title> Run the command: …`) or its entry in the list of
/// terminals (`Terminal 3 <title>`). With `marker`, only if the title starts with it.
fn terminal_number(name: &str, marker: Option<&str>) -> Option<u32> {
    let (number, title) = terminal_name(name)?;
    marker.is_none_or(|m| title.starts_with(m)).then_some(number)
}

/// The number and the title in what VS Code names a terminal ([`terminal_number`]), with what
/// follows the title.
fn terminal_name(name: &str) -> Option<(u32, &str)> {
    let rest = name.strip_prefix("Terminal ")?;
    let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    let number = rest.strip_suffix(after)?.parse().ok()?;
    let title = after.strip_prefix(", ").or_else(|| after.strip_prefix(' '))?;
    Some((number, title))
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

/// Waits for the tab named `name` in `window` and selects it; else the only one that has the
/// session's own `title`.
fn find_and_select(window: HWND, name: &str, title: &str) -> windows::core::Result<bool> {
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
            let select = |e: &IUIAutomationElement| {
                let item: IUIAutomationSelectionItemPattern =
                    e.GetCurrentPattern(UIA_SelectionItemPatternId)?.cast()?;
                item.Select()
            };
            let mut same = Vec::new();
            for i in 0..found.Length()? {
                let e = found.GetElement(i)?;
                let shown = e.CachedName()?;
                if shown == name {
                    select(&e)?;
                    return Ok(true);
                }
                if shows(&shown.display().to_string(), stem(title)) {
                    same.push(e);
                }
            }
            if let ([e], true) = (same.as_slice(), start.elapsed() >= MARKER_SHOWS) {
                select(e)?;
                return Ok(true);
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
        Resolved::Tmux(socket, pane) => Ok(Target::Tmux(Tmux::tmux(Wsl(distro.clone()), socket, pane, until))),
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
                .find_map(|tty| console_for_tty(&tmux.shell().0, tty, &titles, &set_title, tmux.until()).ok());
            found.map(|(win, started)| (win, Some(started))).ok_or_else(not_found)
        }
    }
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
    // An answer that isn't the script's: said as on Windows' other ways of not finding it.
    resolved(&wsl_sh(distro, TTY_SCRIPT, &[&pid, &started, comm, keys], until)?)
        .map_err(|e| if e == tmux::not_found() { not_shown() } else { e })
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
            let tmux = Tmux::tmux(Wsl(distro.to_string()), socket, pane, until);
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
    if !tmux::is_pty(tty) {
        return Err(NoConsole::Failed(Typed::Gone));
    }
    // The consoles it may be in: those of the programs WSL starts a terminal's shell through.
    let table = crate::win::process_table();
    let candidates: Vec<u32> = table.iter().filter(|(_, e)| wsl_host(&e.name, distro)).map(|(p, _)| *p).collect();
    if candidates.is_empty() {
        return Err(NoConsole::Nowhere);
    }
    let before = titles(&candidates);
    let mut bytes = [0u8; 8];
    trayward_core::os::random(&mut bytes).map_err(|e| NoConsole::Failed(Typed::Failed(e)))?;
    let marker = format!("Trayward {}", trayward_core::os::hex(&bytes));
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
        rows.iter().map(|&(pid, parent, exe)| (pid, ProcEntry { parent, name: exe.into() })).collect()
    }

    /// The text as key presses, each pressed and released; Enter on its own.
    /// A terminal's text area and its entry in the list count once, whichever comes first.
    #[test]
    fn a_terminal_found_twice_is_one() {
        let (one, other) = (HWND(0x10 as *mut _), HWND(0x20 as *mut _));
        let mut found = Vec::new();
        add_terminal(&mut found, (one, 5, "entry"), false);
        add_terminal(&mut found, (one, 5, "area"), true);
        assert_eq!(found, [(one, 5, "area")]);
        add_terminal(&mut found, (one, 5, "entry"), false);
        assert_eq!(found, [(one, 5, "area")]);
        // The same number in another window, another number in the same one: others.
        add_terminal(&mut found, (other, 5, "area"), true);
        add_terminal(&mut found, (one, 6, "entry"), false);
        assert_eq!(found.len(), 3);
    }

    /// A title that moves (a spinner) is the same terminal's all along; another's isn't.
    #[test]
    fn knows_a_terminal_by_its_own_title() {
        let own = stem("\u{2827} Fix the login | web-shop");
        assert_eq!(own, "Fix the login | web-shop");
        let shown = |name: &str| terminal_name(name).filter(|(_, t)| shows(t, own)).map(|(n, _)| n);
        assert_eq!(shown("Terminal 5, \u{2826} Fix the login | web-shop Run the command: Toggle"), Some(5));
        assert_eq!(shown("Terminal 5 \u{2819} Fix the login | web-shop, split 2 of 3"), Some(5));
        assert_eq!(shown("Terminal 5 Fix the login | web-shop"), Some(5));
        assert_eq!(shown("Terminal 6, Fix the login | web-shop-2 Run the command: Toggle"), None);
        assert_eq!(shown("Terminal 6, pwsh"), None);
        // Nothing to go by.
        assert!(!shows("", stem("")) && !shows("\u{2827} ", stem("\u{2826} ")) && !shows("ab", "ab"));
    }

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
        // A minute: on a busy CI machine the first Node took more than 15 seconds to start.
        let start = Instant::now();
        while !ready.exists() && start.elapsed() < Duration::from_secs(60) && child.try_wait().unwrap().is_none() {
            std::thread::sleep(Duration::from_millis(50));
        }
        if !ready.exists() {
            let _ = child.kill();
            let mut why = String::new();
            let _ = std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut why);
            panic!("Node didn't start in {} s: {why}", start.elapsed().as_secs());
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

    /// A console's helper types only what ends in its time, the longest text a phone sends too.
    #[test]
    fn types_into_a_console_only_what_fits_its_time() {
        use trayward_core::web::send::{LINES_MAX, TEXT_MAX};
        let line = "x".repeat(TEXT_MAX / LINES_MAX - 1);
        let longest = vec![line; LINES_MAX].join("\n");
        assert!(longest.chars().count() <= TEXT_MAX);
        let TypingCost { runs, waits, .. } = trayward_core::terminal::typing_cost(&longest);
        // Started a moment ago, it has all but that moment.
        assert!(console_fits(runs, waits, TYPE_TIMEOUT - Duration::from_millis(300)));
        assert!(!console_fits(runs, waits, TYPE_TIMEOUT / 2));
        assert!(!console_fits(u32::MAX, Duration::MAX, TYPE_TIMEOUT));
        let TypingCost { runs, waits, .. } = trayward_core::terminal::typing_cost("hi");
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
        assert_eq!(find_in_vscode(NO_PROCESS, Some("my-app"), "Trayward 0", "✳ Fix the cart").ok(), Some(None));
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
        let (marker, seen) = unsafe { with_marker(|marker, _| Ok((marker.to_owned(), title()))) }.unwrap();
        assert_eq!(seen, marker);
        assert_eq!(title(), before);
        // SAFETY: as above.
        assert_eq!(unsafe { with_marker(|_, _| set("✳ Fix the cart")) }, Some(()));
        assert_eq!(title(), "✳ Fix the cart");
        // A title longer than the first buffer: read whole, and put back whole.
        let long = format!("✳ {}", "a long title ".repeat(200));
        let _ = set(&long);
        // SAFETY: the console attached above.
        assert_eq!(String::from_utf16_lossy(&unsafe { console_title() }), long);
        // SAFETY: as above.
        let _ = unsafe { with_marker(|_, _| Ok(())) };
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
        assert_eq!(look(&other, (NO_PROCESS, None), None, Some("my-app")), Ok(Looked::Gone));
        let missing = std::env::temp_dir().join(format!("trayward-no-such-{}.exe", std::process::id()));
        assert!(look(&missing, (NO_PROCESS, Some(1)), Some(NO_PROCESS), None).is_err_and(|e| e.contains("terminal")));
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
        assert_ne!(find_and_select(HWND(window as *mut _), "✳ Fix the cart", "").ok(), Some(true));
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
    fn says_why_a_terminal_cant_be_shown() {
        assert!(hopeless(&Looked::Gone, true).is_some_and(|why| why.contains("ended")));
        assert!(hopeless(&Looked::Refused, false).is_some_and(|why| why.contains("administrator")));
        // VS Code's window may be found by its folder all the same.
        assert_eq!(hopeless(&Looked::Refused, true), None);
        assert_eq!(hopeless(&Looked::Nothing, false), None);
        assert_eq!(hopeless(&Looked::Window(7), false), None);
    }

    /// The window's title is the one set in the editor the session runs in.
    #[test]
    fn names_the_editors_window_of_a_folder() {
        let template = |editor: &str| (editor == "Cursor.exe").then(|| "🧩 ${rootName}".to_string());
        let name = |editor, cwd| editor_window(editor, cwd, template);
        assert_eq!(name(Some("Code.exe"), "C:/work/my-app").as_deref(), Some("my-app"));
        assert_eq!(name(Some("Cursor.exe"), "C:/work/my-app").as_deref(), Some("🧩 my-app"));
        assert_eq!((name(None, "C:/work/my-app"), name(Some("Code.exe"), "")), (None, None));
    }

    #[test]
    fn reads_what_the_helper_wrote() {
        for found in
            [Looked::Gone, Looked::Refused, Looked::Nothing, Looked::Window(0x2_0a4c), Looked::Terminal(0x7_01f2, 12)]
        {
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

    /// A text reaches a script in WSL through the environment as it is, and the arguments as
    /// given. Needs a running Ubuntu.
    #[test]
    #[ignore = "runs a script in WSL; needs a running Ubuntu"]
    fn wsl_takes_a_text_through_the_environment() {
        let text = "it's \"$HOME\" 🎉 `x`; a;b";
        let script = r#"printf '%s|%s' "$TRAYWARD_TMUX_TEXT" "$1""#;
        let out = Wsl("Ubuntu".into()).run(script, &["arg one"], &[("TRAYWARD_TMUX_TEXT", text)], LOCAL_TIME).unwrap();
        assert_eq!(out.stdout_text(), format!("{text}|arg one"));
    }

    #[test]
    fn tells_a_linux_terminal_and_the_programs_wsl_runs_it_in() {
        assert!(tmux::is_pty("/dev/pts/18"));
        for no in ["/dev/pts/", "/dev/pts/1a", "/dev/tty1", "/dev/pts/1/../x", "socket:[123]", ""] {
            assert!(!tmux::is_pty(no), "{no}");
        }
        assert!(wsl_host("wsl.exe", "Ubuntu") && wsl_host("WSL.EXE", "Debian"));
        assert!(wsl_host("ubuntu2204.exe", "Ubuntu-22.04") && wsl_host("bash.exe", "Ubuntu"));
        assert!(!wsl_host("code.exe", "Ubuntu") && !wsl_host("ubuntu.dll", "Ubuntu") && !wsl_host("x.exe", ""));
    }
}
