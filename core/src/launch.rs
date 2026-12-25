//! Opening a result with another program: its folder in a terminal, the
//! file or folder in an editor. Every opening is planned first ([`Launch`]:
//! program, arguments, working folder), so a test or a dry run can check
//! exactly what would run without anything appearing on screen.

use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};

/// What to run, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    /// working folder of the new process
    pub cwd: Option<PathBuf>,
    /// Windows: hand `program` (a shortcut or an app) to the shell, which
    /// resolves `.lnk` targets, instead of starting it as a process
    pub shell_open: bool,
    /// Windows: give a console program its own window
    pub new_console: bool,
    /// Windows, with `shell_open`: the shell's verb, "open" unless asked
    /// otherwise; "edit" falls back to "open" for a type that has no edit,
    /// and "" is the type's own default, what a double click does
    pub verb: &'static str,
}

impl std::fmt::Display for Launch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if !matches!(self.verb, "open" | "") {
            write!(f, "{} ", self.verb)?;
        }
        write!(f, "{}", self.program)?;
        for a in &self.args {
            write!(f, " {a:?}")?;
        }
        if let Some(c) = &self.cwd {
            write!(f, " (in {})", c.display())?;
        }
        Ok(())
    }
}

impl Launch {
    fn new(program: impl Into<String>, args: &[&str]) -> Self {
        Launch {
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            cwd: None,
            shell_open: false,
            new_console: false,
            verb: "open",
        }
    }
}

/// The folder a terminal should open in: the path itself for a folder, its
/// parent for a file.
pub fn folder_of(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent().map(Path::to_path_buf).unwrap_or_else(|| path.to_path_buf())
    }
}

/// A terminal in `dir`: Windows Terminal when installed, else PowerShell in
/// a window of its own; Terminal.app on a Mac; on Linux the first terminal
/// found on PATH, starting with the distribution's default.
pub fn terminal_at(dir: &Path) -> Result<Launch> {
    let d = dir.to_string_lossy().to_string();
    #[cfg(target_os = "windows")]
    {
        let mut l = if which("wt.exe").is_some() {
            Launch::new("wt.exe", &["-d", &d])
        } else {
            let mut p = Launch::new("powershell.exe", &["-NoExit"]);
            p.new_console = true;
            p
        };
        l.cwd = Some(dir.to_path_buf());
        Ok(l)
    }
    #[cfg(target_os = "macos")]
    {
        Ok(Launch::new("open", &["-a", "Terminal", &d]))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let wd = format!("--working-directory={d}");
        let candidates: [(&str, Vec<&str>); 7] = [
            ("x-terminal-emulator", vec![]),
            ("gnome-terminal", vec![wd.as_str()]),
            ("konsole", vec!["--workdir", d.as_str()]),
            ("xfce4-terminal", vec![wd.as_str()]),
            ("kitty", vec!["--directory", d.as_str()]),
            ("alacritty", vec!["--working-directory", d.as_str()]),
            ("xterm", vec![]),
        ];
        let (prog, args) = candidates
            .into_iter()
            .find(|(p, _)| which(p).is_some())
            .ok_or_else(|| anyhow!("no terminal found on PATH"))?;
        let mut l = Launch::new(prog, &args);
        l.cwd = Some(dir.to_path_buf());
        Ok(l)
    }
}

/// An installed editor (an app target from the app list: a Start Menu
/// shortcut, an `.app` bundle, a `.desktop` file) opening `path`.
pub fn editor_with(app_target: &str, path: &Path) -> Result<Launch> {
    let p = path.to_string_lossy().to_string();
    #[cfg(target_os = "windows")]
    {
        let mut l = Launch::new(app_target, &[&p]);
        l.shell_open = true;
        Ok(l)
    }
    #[cfg(target_os = "macos")]
    {
        Ok(Launch::new("open", &["-a", app_target, &p]))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let exec = crate::apps::desktop_exec(Path::new(app_target))
            .ok_or_else(|| anyhow!("{app_target} has no Exec line"))?;
        // the file goes where the entry asks for one (%f %F %u %U), else last
        let mut placed = false;
        let mut tokens: Vec<String> = Vec::new();
        for t in exec.split_whitespace() {
            match t {
                "%f" | "%F" | "%u" | "%U" if !placed => {
                    tokens.push(p.clone());
                    placed = true;
                }
                t if t.starts_with('%') => {}
                t => tokens.push(t.trim_matches('"').to_string()),
            }
        }
        if !placed {
            tokens.push(p);
        }
        let (prog, args) = tokens.split_first().ok_or_else(|| anyhow!("empty Exec line"))?;
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        Ok(Launch::new(prog.as_str(), &args))
    }
}

/// The system's own way to edit `path` (no app picked for its type): the
/// shell's "edit" verb on Windows (Paint for a PNG, Notepad for a .txt),
/// else what opens the file. macOS and Linux have no separate edit action.
pub fn default_edit(path: &Path) -> Launch {
    let p = path.to_string_lossy().to_string();
    #[cfg(target_os = "windows")]
    {
        let mut l = Launch::new(p, &[]);
        l.shell_open = true;
        l.verb = "edit";
        l
    }
    #[cfg(target_os = "macos")]
    {
        Launch::new("open", &[&p])
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Launch::new("xdg-open", &[&p])
    }
}

/// An app from the app list, opened by the Windows shell as a double click
/// would: it resolves a shortcut (with its arguments and folder) and a Store
/// app. The target is handed over whole, never read as a command line.
pub fn app_with_shell(target: &str) -> Launch {
    // the app list joins Start Menu paths with "/", which the shell's parser
    // does not take; a Store app's name is no path
    let target = if target.starts_with("shell:") { target.to_string() } else { target.replace('/', "\\") };
    let mut l = Launch::new(&target, &[]);
    l.shell_open = true;
    l.verb = "";
    l
}

/// Where a PowerShell script finds the path it works on.
const PATH_VAR: &str = "MAGPIE_PATH";

/// A fixed PowerShell script working on `path`, without a console window.
/// The path travels in the environment, so no character in it is read as
/// PowerShell; a script must take it from `$env:MAGPIE_PATH`.
fn powershell_on(script: &'static str, path: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new("powershell");
    cmd.args(["-NoProfile", "-Command", script]).env(PATH_VAR, path);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Windows: put the file itself on the clipboard.
pub fn copy_file_command(path: &str) -> std::process::Command {
    powershell_on("Set-Clipboard -LiteralPath $env:MAGPIE_PATH", path)
}

/// Windows: start a program elevated.
pub fn run_as_admin_command(target: &str) -> std::process::Command {
    powershell_on("Start-Process -Verb RunAs -FilePath $env:MAGPIE_PATH", target)
}

/// Start what one of the functions above planned.
pub fn run(l: &Launch) -> Result<()> {
    #[cfg(target_os = "windows")]
    if l.shell_open {
        use windows::core::{HSTRING, PCWSTR};
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        // one path per argument; Windows paths cannot contain a quote
        let params = l.args.iter().map(|a| format!("\"{a}\"")).collect::<Vec<_>>().join(" ");
        let exec = |verb: &str| unsafe {
            let name = HSTRING::from(verb);
            let verb = if verb.is_empty() { PCWSTR::null() } else { PCWSTR(name.as_ptr()) };
            ShellExecuteW(None, verb, &HSTRING::from(l.program.as_str()), &HSTRING::from(params.as_str()), None, SW_SHOWNORMAL).0 as isize
        };
        let mut r = exec(l.verb);
        // SE_ERR_NOASSOC (31): nothing is registered for that verb, as with
        // "edit" on most types; opening is the next best thing
        if r == 31 && l.verb != "open" {
            r = exec("open");
        }
        // ShellExecute returns a value above 32 on success
        return if r > 32 { Ok(()) } else { Err(anyhow!("could not open {} (code {r})", l.program)) };
    }
    let mut cmd = std::process::Command::new(&l.program);
    cmd.args(&l.args);
    if let Some(c) = &l.cwd {
        cmd.current_dir(c);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        if l.new_console {
            cmd.creation_flags(0x0000_0010); // CREATE_NEW_CONSOLE
        }
    }
    cmd.spawn().map(|_| ()).map_err(|e| anyhow!("could not start {}: {e}", l.program))
}

/// A program on PATH (on Windows, with PATHEXT extensions tried).
pub fn which(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    #[cfg(target_os = "windows")]
    let exts: Vec<String> = if Path::new(program).extension().is_some() {
        vec![String::new()]
    } else {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT".into())
            .split(';')
            .map(|e| e.to_string())
            .collect()
    };
    #[cfg(not(target_os = "windows"))]
    let exts = vec![String::new()];
    for dir in std::env::split_paths(&path) {
        for e in &exts {
            let candidate = dir.join(format!("{program}{e}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_opens_its_folder_a_folder_itself() {
        let dir = std::env::temp_dir().join(format!("magpie-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a b & c.txt");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(folder_of(&file), dir);
        assert_eq!(folder_of(&dir), dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn terminals_open_in_the_folder() {
        let dir = std::env::temp_dir();
        match terminal_at(&dir) {
            Ok(l) => {
                let shown = l.to_string();
                let d = dir.to_string_lossy().to_string();
                assert!(l.cwd.as_deref() == Some(dir.as_path()) || l.args.iter().any(|a| a.contains(&d)), "{shown}");
                #[cfg(target_os = "windows")]
                assert!(l.program == "wt.exe" || (l.program == "powershell.exe" && l.new_console), "{shown}");
                #[cfg(target_os = "macos")]
                assert_eq!(l.args[..2], ["-a".to_string(), "Terminal".to_string()]);
            }
            // a headless Linux box may have no terminal at all
            Err(e) => {
                let headless_linux_ok = cfg!(all(unix, not(target_os = "macos")));
                assert!(headless_linux_ok, "{e}");
            }
        }
    }

    /// Names Windows allows whose characters mean something to a shell.
    const ODD_NAMES: [&str; 6] = [
        r"C:\apps\it's.txt",
        "C:\\apps\\it\u{2018}s\u{2019} \u{201a}\u{201b}.txt",
        "C:\\apps\\\u{201c}a\u{201d}\u{201e}.txt",
        r"C:\apps\a&b.lnk",
        r"C:\apps\100%PATH%.lnk",
        r"C:\apps\a;b $(c) `d.txt",
    ];

    #[test]
    fn powershell_gets_the_path_as_data() {
        let make: [fn(&str) -> std::process::Command; 2] = [copy_file_command, run_as_admin_command];
        for command in make {
            let args = |c: &std::process::Command| c.get_args().map(|a| a.to_os_string()).collect::<Vec<_>>();
            let plain = args(&command("plain"));
            assert!(plain.last().unwrap().to_string_lossy().contains(&format!("$env:{PATH_VAR}")));
            for name in ODD_NAMES {
                let cmd = command(name);
                assert_eq!(cmd.get_program(), "powershell");
                assert_eq!(args(&cmd), plain, "the script changed with {name}");
                assert_eq!(cmd.get_envs().collect::<Vec<_>>(), [(PATH_VAR.as_ref(), Some(name.as_ref()))]);
            }
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_real_powershell_reads_the_path_unchanged() {
        for name in ODD_NAMES {
            // as UTF-16 numbers: the console code page cannot carry every name
            let out = powershell_on("[int[]][char[]]$env:MAGPIE_PATH -join ','", name).output().unwrap();
            let want = name.encode_utf16().map(|u| u.to_string()).collect::<Vec<_>>().join(",");
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), want, "{}", String::from_utf8_lossy(&out.stderr));
        }
    }

    #[test]
    fn an_app_is_opened_by_the_shell_not_by_cmd() {
        for target in ODD_NAMES.into_iter().chain([r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"]) {
            let l = app_with_shell(target);
            assert!(l.shell_open);
            assert_eq!(l.program, target);
            assert!(l.args.is_empty());
            assert_eq!(l.verb, "", "the default action, as with a double click");
        }
        assert_eq!(app_with_shell(r"C:\Data\Microsoft/Windows/a.lnk").program, r"C:\Data\Microsoft\Windows\a.lnk");
    }

    /// The whole way, as the app list does it: a shortcut with arguments and
    /// a start folder, an awkward name, and "/" in its path.
    #[cfg(target_os = "windows")]
    #[test]
    fn a_shortcut_starts_with_its_arguments_and_folder() {
        let dir = std::env::temp_dir().join(format!("magpie-shortcut-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let name = "it's & 100%PATH% app.lnk";
        let make = "$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:MAGPIE_PATH); \
                    $s.TargetPath = $env:ComSpec; $s.Arguments = '/c echo started> out.txt'; \
                    $s.WorkingDirectory = (Split-Path $env:MAGPIE_PATH); $s.WindowStyle = 7; $s.Save()";
        let plain = dir.join("plain.lnk");
        let made = powershell_on(make, &plain.to_string_lossy()).output().unwrap();
        assert!(plain.exists(), "{}", String::from_utf8_lossy(&made.stderr));
        std::fs::rename(&plain, dir.join(name)).unwrap();
        crate::apps::launch_app(&format!("{}/{name}", dir.display())).unwrap();
        let started = (0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(100));
            std::fs::read_to_string(dir.join("out.txt")).is_ok_and(|s| s.trim() == "started")
        });
        assert!(started, "the shortcut did not run in its folder");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_system_edit_action() {
        let path = Path::new(if cfg!(windows) { r"C:\work\a b.png" } else { "/work/a b.png" });
        let l = default_edit(path);
        #[cfg(target_os = "windows")]
        {
            assert!(l.shell_open);
            assert_eq!((l.verb, l.program.as_str()), ("edit", r"C:\work\a b.png"));
            assert!(l.args.is_empty());
            assert_eq!(l.to_string(), r"edit C:\work\a b.png");
        }
        #[cfg(target_os = "macos")]
        assert_eq!((l.program.as_str(), l.args.clone()), ("open", vec!["/work/a b.png".to_string()]));
        #[cfg(all(unix, not(target_os = "macos")))]
        assert_eq!((l.program.as_str(), l.args.clone()), ("xdg-open", vec!["/work/a b.png".to_string()]));
    }

    #[test]
    fn editors_get_the_path_as_one_argument() {
        let path = Path::new(if cfg!(windows) { r"C:\work\a b & c.txt" } else { "/work/a b & c.txt" });
        #[cfg(target_os = "windows")]
        {
            let l = editor_with(r"C:\Start Menu\Visual Studio Code.lnk", path).unwrap();
            assert!(l.shell_open);
            assert_eq!(l.args, vec![path.to_string_lossy().to_string()]);
        }
        #[cfg(target_os = "macos")]
        {
            let l = editor_with("/Applications/Cursor.app", path).unwrap();
            assert_eq!(l.args, vec!["-a", "/Applications/Cursor.app", "/work/a b & c.txt"]);
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let dir = std::env::temp_dir().join(format!("magpie-desktop-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let entry = dir.join("code.desktop");
            std::fs::write(&entry, "[Desktop Entry]\nName=Visual Studio Code\nExec=/usr/share/code/code --unity-launch %F\n").unwrap();
            let l = editor_with(entry.to_str().unwrap(), path).unwrap();
            assert_eq!(l.program, "/usr/share/code/code");
            assert_eq!(l.args, vec!["--unity-launch", "/work/a b & c.txt"]);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
