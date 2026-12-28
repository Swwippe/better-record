//! Which game is being played, for the Discord profile.
//!
//! Only programs known to be games are named: never a window title, which
//! could hold a web page or a message.

/// Programs named by their file, lower case and without `.exe`.
const KNOWN: &[(&str, &str)] = &[
    ("gta5", "GTA V"),
    ("gta5_enhanced", "GTA V"),
    ("rdr2", "Red Dead Redemption 2"),
    ("fortniteclient-win64-shipping", "Fortnite"),
    ("valorant-win64-shipping", "VALORANT"),
    ("league of legends", "League of Legends"),
    ("rocketleague", "Rocket League"),
    ("cod", "Call of Duty"),
    ("robloxplayerbeta", "Roblox"),
    ("javaw", "Minecraft"),
    ("minecraft.windows", "Minecraft"),
    ("cs2", "Counter-Strike 2"),
    ("r5apex", "Apex Legends"),
    ("r5apex_dx12", "Apex Legends"),
    ("overwatch", "Overwatch 2"),
    ("eldenring", "Elden Ring"),
];

/// The game's name from where its program is, if it is one.
pub(crate) fn name_from_path(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split(['\\', '/']).collect();
    let file = parts.last()?.to_ascii_lowercase();
    let file = file.strip_suffix(".exe").unwrap_or(&file);
    if file.starts_with("fivem") {
        return Some("FiveM".into());
    }
    if let Some((_, name)) = KNOWN.iter().find(|(known, _)| *known == file) {
        return Some((*name).into());
    }
    if ["launcher", "crash", "setup", "install"]
        .iter()
        .any(|w| file.contains(w))
    {
        return None;
    }
    // Stores keep each game in a folder of its name.
    let after = |folders: &[&str]| {
        parts
            .windows(folders.len() + 2)
            .find(|w| w.iter().zip(folders).all(|(a, b)| a.eq_ignore_ascii_case(b)))
            .map(|w| w[folders.len()].to_owned())
    };
    let name = after(&["steamapps", "common"])
        .or_else(|| after(&["epic games"]))
        .or_else(|| after(&["riot games"]))?;
    let tool = ["wallpaper_engine", "steamworks shared", "launcher", "riot client"];
    (!tool.contains(&name.to_ascii_lowercase().as_str())).then_some(name)
}

/// The process of the window in front, and its program's path.
#[cfg(windows)]
pub(crate) fn in_front() -> Option<(u32, String)> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetForegroundWindow() -> isize;
        fn GetWindowThreadProcessId(window: isize, process: *mut u32) -> u32;
    }
    let mut process = 0;
    // SAFETY: takes nothing and only reads which window is in front.
    let window = unsafe { GetForegroundWindow() };
    // SAFETY: `process` is filled; a window that is gone leaves it 0.
    unsafe { GetWindowThreadProcessId(window, &raw mut process) };
    program(process).map(|path| (process, path))
}

/// The program a running process was started from; `None` once it has ended.
#[cfg(windows)]
pub(crate) fn program(process: u32) -> Option<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, process: u32) -> isize;
        fn GetExitCodeProcess(handle: isize, code: *mut u32) -> i32;
        fn QueryFullProcessImageNameW(handle: isize, flags: u32, name: *mut u16, size: *mut u32) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }
    /// Enough to ask a process's name, even a protected one.
    const QUERY_LIMITED: u32 = 0x1000;
    const STILL_RUNNING: u32 = 259;
    // SAFETY: a failure is answered with 0.
    let handle = unsafe { OpenProcess(QUERY_LIMITED, 0, process) };
    if handle == 0 {
        return None;
    }
    let mut code = 0;
    let mut text = [0_u16; 1024];
    let mut length = 1024;
    // SAFETY: `handle` is open and `code` is filled.
    let alive = unsafe { GetExitCodeProcess(handle, &raw mut code) } != 0 && code == STILL_RUNNING;
    // SAFETY: `text` has the room `length` says.
    let named = unsafe { QueryFullProcessImageNameW(handle, 0, text.as_mut_ptr(), &raw mut length) } != 0;
    // SAFETY: opened above and not used again.
    unsafe { CloseHandle(handle) };
    let length = usize::try_from(length).unwrap_or(0).min(text.len());
    (alive && named).then(|| String::from_utf16_lossy(&text[..length]))
}

#[cfg(not(windows))]
pub(crate) fn in_front() -> Option<(u32, String)> {
    None
}

#[cfg(not(windows))]
pub(crate) fn program(_process: u32) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::name_from_path;

    #[test]
    fn games_are_named_and_other_programs_are_not() {
        let name = |p| name_from_path(p);
        assert_eq!(
            name(r"D:\Steam\steamapps\common\Arc Raiders\bin\game.exe").as_deref(),
            Some("Arc Raiders")
        );
        assert_eq!(
            name(r"C:\Users\a\FiveM\FiveM_b3095_GTAProcess.exe").as_deref(),
            Some("FiveM")
        );
        assert_eq!(name(r"C:\Games\GTA5.exe").as_deref(), Some("GTA V"));
        assert_eq!(name(r"C:\Program Files\Google\Chrome\chrome.exe"), None);
        assert_eq!(
            name(r"C:\Program Files\Epic Games\Launcher\x\EpicGamesLauncher.exe"),
            None
        );
    }
}
