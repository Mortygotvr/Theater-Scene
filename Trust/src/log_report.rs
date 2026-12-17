//! "📝 Log to Desktop" (OBS's Theater Scene menu, the Studio's bar): one text file to send when
//! something doesn't work. The last of Theater Scene's and Theater Puppet's
//! logs and OBS's own log of now (its version, the graphics card, shader
//! errors), without your Windows user name or web addresses' pages and keys.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "Theater Log.txt";

/// How much of each log's end is kept
const SCENE_BYTES: u64 = 3_000_000;
const PUPPET_BYTES: u64 = 300_000;
const OBS_BYTES: usize = 400_000;
/// How many of the lines written every few seconds are kept (the last ones)
const ROUTINE_KEPT: usize = 12;
const ROUTINE: [&str; 2] = ["[Trust Render]", "[Trust DL]"];

/// Makes the file, in the background, then opens its folder with it selected
/// (OBS's logs folder when it can't be made).
pub fn save_and_show() {
    std::thread::spawn(|| {
        let (msg, show) = match save_to_desktop() {
            Ok(file) => (format!("📝 \"{FILE_NAME}\" is on your Desktop, ready to send"), file),
            Err(e) => (format!("⚠️ The log wasn't saved to the Desktop ({e}): send trust_debug.log"), logs_dir().join("trust_debug.log")),
        };
        crate::obs_source::trust_log(&format!("[Log] {msg}"));
        crate::studio_app::show_trigger_status(msg);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", show.display().to_string().replace('/', "\\"))).spawn();
        }
        #[cfg(not(target_os = "windows"))]
        let _ = show;
    });
}

fn logs_dir() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join("obs-studio").join("logs")
}

/// Writes the file to the Desktop (over the one from before).
pub fn save_to_desktop() -> Result<PathBuf, String> {
    let desktop = desktop_dir().ok_or("Windows didn't say where the Desktop is")?;
    let logs = logs_dir();
    let file = desktop.join(FILE_NAME);
    std::fs::write(&file, report(&logs)).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(file)
}

fn report(logs: &Path) -> String {
    let mut out = format!("Theater Scene {}\n", env!("CARGO_PKG_VERSION"));
    let mut part = |title: &str, text: Result<String, String>| {
        out.push_str(&format!("\n\n===== {title} =====\n"));
        out.push_str(&text.unwrap_or_else(|e| format!("({e})")));
    };
    part("Theater Scene (trust_debug.log)", tail(&logs.join("trust_debug.log"), SCENE_BYTES).map(|t| without_routine(&t)));
    part("Theater Puppet (theater_puppet.log)", tail(&logs.join("theater_puppet.log"), PUPPET_BYTES));
    part("OBS", newest_obs_log(logs).ok_or("no OBS log found".to_string()).and_then(|f| std::fs::read(f).map_err(|e| e.to_string())).map(|b| ends(&String::from_utf8_lossy(&b), OBS_BYTES)));
    // (with a BOM and Windows line ends: any editor shows it right)
    format!("\u{feff}{}", private(&out).replace("\r\n", "\n").replace('\n', "\r\n"))
}

/// The last `bytes` of a log, from a whole line
fn tail(path: &Path, bytes: u64) -> Result<String, String> {
    let read = || -> std::io::Result<String> {
        let mut f = std::fs::File::open(path)?;
        let from = f.metadata()?.len().saturating_sub(bytes);
        f.seek(SeekFrom::Start(from))?;
        let mut buf = Vec::new();
        f.take(bytes).read_to_end(&mut buf)?;
        let text = String::from_utf8_lossy(&buf).into_owned();
        Ok(if from > 0 { text.split_once('\n').map(|(_, rest)| rest.to_string()).unwrap_or_default() } else { text })
    };
    read().map_err(|e| e.to_string())
}

/// All but the last few of the lines written every few seconds go
fn without_routine(text: &str) -> String {
    let routine = |l: &&str| ROUTINE.iter().any(|r| l.contains(r));
    let mut drop = text.lines().filter(routine).count().saturating_sub(ROUTINE_KEPT);
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        if drop > 0 && routine(&line) {
            drop -= 1;
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// A long text's start and end (OBS's log says the PC first, errors last)
fn ends(text: &str, most: usize) -> String {
    if text.len() <= most {
        return text.to_string();
    }
    let (mut a, mut b) = (most / 2, text.len() - most / 2);
    while !text.is_char_boundary(a) {
        a -= 1;
    }
    while !text.is_char_boundary(b) {
        b += 1;
    }
    format!("{}\n(… cut …)\n{}", &text[..a], &text[b..])
}

/// OBS names its logs by date and time: the last by name is now's
fn newest_obs_log(logs: &Path) -> Option<PathBuf> {
    std::fs::read_dir(logs)
        .ok()?
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.ends_with(".txt") && name.len() >= 19 && name.as_bytes()[..4].iter().all(u8::is_ascii_digit)
        })
        .max_by_key(|e| e.file_name())
        .map(|e| e.path())
}

/// Without the user's folder name, and web addresses cut to their site
fn private(text: &str) -> String {
    let user = std::env::var("USERPROFILE").ok().and_then(|p| p.rsplit(['\\', '/']).next().map(str::to_string));
    let text = sites_only(text);
    match user.filter(|u| !u.is_empty()) {
        Some(user) => without_user(&text, &user),
        None => text,
    }
}

fn without_user(text: &str, user: &str) -> String {
    let mut text = text.to_string();
    for sep in ["\\", "/", "\\\\"] {
        for users in ["Users", "users"] {
            text = text.replace(&format!("{users}{sep}{user}"), &format!("{users}{sep}(you)"));
        }
    }
    text
}

fn sites_only(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        out.push_str(before);
        let end = after.find(|c: char| c.is_whitespace() || "\"'<>)".contains(c)).unwrap_or(after.len());
        let address = &after[..end];
        let site = &address[..address.find(['/', '?', '#']).unwrap_or(address.len())];
        // (name:password@site)
        out.push_str(site.rsplit('@').next().unwrap_or(site));
        if site.len() < address.len() {
            out.push_str("/…");
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// The Desktop, wherever it is (OneDrive moves it)
#[cfg(target_os = "windows")]
fn desktop_dir() -> Option<PathBuf> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStringExt;
    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetKnownFolderPath(id: *const Guid, flags: u32, token: *mut c_void, path: *mut *mut u16) -> i32;
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoTaskMemFree(p: *mut c_void);
    }
    const DESKTOP: Guid = Guid(0xB4BFCC3A, 0xDB2C, 0x424C, [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41]);
    let mut p: *mut u16 = std::ptr::null_mut();
    let found = unsafe { SHGetKnownFolderPath(&DESKTOP, 0, std::ptr::null_mut(), &mut p) };
    let dir = (found == 0 && !p.is_null()).then(|| {
        let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
        PathBuf::from(std::ffi::OsString::from_wide(unsafe { std::slice::from_raw_parts(p, len) }))
    });
    unsafe { CoTaskMemFree(p as *mut c_void) };
    dir
}

#[cfg(not(target_os = "windows"))]
fn desktop_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Desktop"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_keeps_what_matters_and_nothing_private() {
        let dir = std::env::temp_dir().join(format!("theater_log_report_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut scene = "1: [Trust Render] 300 frames\n".repeat(50);
        scene.push_str("2: [Liquid] Drawn\n3: wss://me:pw@site.com/chat?token=SECRET end\n");
        std::fs::write(dir.join("trust_debug.log"), scene).unwrap();
        std::fs::write(dir.join("2026-01-01 10-00-00.txt"), "old").unwrap();
        std::fs::write(dir.join("2026-01-02 10-00-00.txt"), "now's log").unwrap();
        let r = report(&dir);
        assert!(r.contains("[Liquid] Drawn") && r.contains("now's log") && !r.contains("old"));
        assert!(r.contains("wss://site.com/… end") && !r.contains("SECRET") && !r.contains("pw@"), "{r}");
        assert_eq!(r.matches("[Trust Render]").count(), ROUTINE_KEPT);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(without_user(r"C:\Users\Zed\a C:/Users/Zed/b", "Zed"), r"C:\Users\(you)\a C:/Users/(you)/b");
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn the_desktop_is_found() {
        assert!(desktop_dir().is_some_and(|d| d.is_dir()));
    }

    /// This PC's own logs, to look at: LOG_REPORT_OUT, a file
    #[test]
    #[ignore]
    fn report_of_this_pc() {
        let logs = PathBuf::from(std::env::var_os("APPDATA").unwrap()).join("obs-studio").join("logs");
        std::fs::write(std::env::var_os("LOG_REPORT_OUT").unwrap(), report(&logs)).unwrap();
    }
}
