//! An error that ends the program, told where its user can see it: on
//! Windows the program has no console, and what it prints goes nowhere.
//! A panic of the thread that has the device does not end it: that one is
//! written here and told by the window.

use std::io::Write;
use std::path::PathBuf;

/// Where the logs of the user's programs go.
pub fn log_path() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let dir = if cfg!(windows) {
        PathBuf::from(var("LOCALAPPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(var("HOME")?).join("Library/Logs")
    } else {
        match var("XDG_STATE_HOME") {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(var("HOME")?).join(".local/state"),
        }
    };
    Some(dir.join("rusty6022").join("error.log"))
}

/// Year, month, day, hour, minute and second, in UTC, of seconds since
/// 1970: the civil calendar of Howard Hinnant's `civil_from_days`.
fn utc(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let time = seconds % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let m = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * m + 2) / 5 + 1;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

/// Added to the log, which is never cut: it is small, and what went
/// before may be of the same fault.
fn write_log(text: &str, details: &str) -> Option<PathBuf> {
    let path = log_path()?;
    let write = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_secs());
        write!(
            file,
            "{}\n{}{text}\n{details}\n\n",
            utc(now),
            crate::app::versions()
        )
    };
    write().ok().map(|()| path)
}

#[cfg(windows)]
fn show(text: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(
            window: *mut std::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            kind: u32,
        ) -> i32;
    }
    const MB_ICONERROR: u32 = 0x10;
    // Or it may open behind the windows of others, the program having
    // none of its own yet.
    const MB_SETFOREGROUND: u32 = 0x1_0000;
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (text, caption) = (wide(text), wide("Rusty6022"));
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

/// Elsewhere the program is started from a terminal, or its error is in
/// the log of the system.
#[cfg(not(windows))]
fn show(_text: &str) {}

/// Writes `text` and `details` to the log, and shows `text` with where
/// the log is.
pub fn fatal(text: &str, details: &str) {
    let log = match write_log(text, details) {
        Some(path) => format!("This is written in {}.", path.display()),
        None => "It could not be written in a log.".to_owned(),
    };
    show(&format!(
        "Rusty6022 stopped:\n\n{text}\n\n{log} Please attach it to a bug report."
    ));
}

/// After the hook of the standard library, which prints the panic where
/// there is a console to print to, the panic goes to `fatal`. That of the
/// worker goes to the log alone: the window is still there and tells of
/// it, see `device::failed`, and a box that says the program stopped
/// would be wrong, and would keep the thread from ending until it is
/// closed.
pub fn install_panic_hook() {
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        print(info);
        let message = info.payload_as_str().unwrap_or("a panic of no message");
        let place = info
            .location()
            .map_or_else(String::new, |place| format!(" at {place}"));
        let thread = std::thread::current();
        let thread = thread.name().unwrap_or("a thread of no name");
        let backtrace = std::backtrace::Backtrace::force_capture();
        let text = format!("{message}\n\nin {thread}{place}");
        if thread == crate::device::THREAD {
            write_log(&text, &backtrace.to_string());
        } else {
            fatal(&text, &backtrace.to_string());
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(utc(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(utc(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(utc(1_796_563_845), "2026-12-06 13:30:45 UTC");
        assert_eq!(utc(4_107_542_399), "2100-02-28 23:59:59 UTC");
    }
}
