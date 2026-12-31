//! The command that continues a session in its folder, to paste into a shell: PowerShell on
//! Windows, a POSIX shell in WSL and on Linux.

/// The command that continues session `id` in its folder `cwd`: for PowerShell, or for a
/// POSIX shell (`posix`: a WSL session's, or any on Linux).
pub fn command(id: &str, cwd: &str, posix: bool) -> String {
    // PowerShell's `cd` reads `[ ]` as wildcards, quoted or not: such a folder by its
    // literal path. (Quoted, a POSIX shell doesn't.)
    let cd = if !posix && cwd.contains(['[', ']']) { "cd -LiteralPath" } else { "cd" };
    let word = |text: &str| shell_word(text, posix);
    let (agent, id) = if let Some(id) = id.strip_prefix(crate::copilot::ID_PREFIX) {
        ("copilot --resume", id)
    } else if let Some(id) = id.strip_prefix(crate::codex_stats::ID_PREFIX) {
        ("codex resume", id)
    } else {
        ("claude --resume", id)
    };
    format!("{cd} {}; {agent} {}", word(cwd), word(id))
}

/// `text` as one word of a command to paste into a shell: in single quotes, where a shell
/// expands nothing (in double quotes, a folder called `$(…)` would run). A quote in it is
/// written the shell's way: doubled for PowerShell, closed and escaped for a POSIX shell
/// (`posix`). A word of plain characters stays as it is.
pub fn shell_word(text: &str, posix: bool) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./".contains(c) || (!posix && (c == ':' || c == '\\'));
    if !text.is_empty() && text.chars().all(plain) {
        return text.to_string();
    }
    let mut out = String::from("'");
    for c in text.chars() {
        match c {
            '\'' if posix => out.push_str(r"'\''"),
            // PowerShell reads the typographic quotes as quotes too.
            '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' if !posix => {
                out.push(c);
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_a_folder_for_the_shell_it_is_pasted_into() {
        assert_eq!(shell_word(r"C:\dev\app", false), r"C:\dev\app");
        assert_eq!(shell_word("/home/me/app", true), "/home/me/app");
        // Nothing in it is expanded or run.
        assert_eq!(shell_word(r"C:\dev\my app $(calc)", false), r"'C:\dev\my app $(calc)'");
        assert_eq!(shell_word("/home/me/$(reboot) `x`", true), "'/home/me/$(reboot) `x`'");
        assert_eq!(shell_word(r"C:\dev\it's", false), r"'C:\dev\it''s'");
        assert_eq!(shell_word("/home/me/it's", true), r"'/home/me/it'\''s'");
        assert_eq!(shell_word(r"C:\dev\a;b", false), r"'C:\dev\a;b'");
        assert_eq!(shell_word("", false), "''");
    }

    #[test]
    fn resumes_in_a_folder_with_brackets() {
        let windows = command("s1", r"C:\dev\app [old]", false);
        assert_eq!(windows, r"cd -LiteralPath 'C:\dev\app [old]'; claude --resume s1");
        assert_eq!(command("s1", r"C:\dev\shop", false), r"cd C:\dev\shop; claude --resume s1");
        assert_eq!(command("s1", "/home/me/app [old]", true), "cd '/home/me/app [old]'; claude --resume s1");
        assert_eq!(command("copilot:abc", r"C:\x [1]", false), r"cd -LiteralPath 'C:\x [1]'; copilot --resume abc");
        assert_eq!(command("codex:abc", "/home/me/app", true), "cd /home/me/app; codex resume abc");
    }
}
