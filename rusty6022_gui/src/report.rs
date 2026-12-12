//! An error that ends the program, told where its user can see it: on
//! Windows the program has no console, and what it prints goes nowhere.
//! A panic of the thread that has the device does not end it: that one is
//! written here and told by the window. On Windows a crash in native
//! code is written here as well, see `native`.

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
/// 1970: the civil calendar of Howard Hinnant's `civil_from_days`. It is
/// written without a `String`, for `native::filter`.
struct Utc(u64);

impl std::fmt::Display for Utc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let days = (self.0 / 86_400) as i64;
        let time = self.0 % 86_400;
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
        write!(
            f,
            "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
            time / 3600,
            time / 60 % 60,
            time % 60
        )
    }
}

/// Seconds since 1970.
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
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
        write!(
            file,
            "{}\n{}{text}\n{details}\n\n",
            Utc(now()),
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

/// A crash that is no panic, as an access violation in a graphics
/// driver: the panic hook never runs, and without this the program is
/// gone with nothing told. Intel's Vulkan driver did so, see `rank` in
/// `main.rs`.
#[cfg(windows)]
mod native {
    use super::Utc;
    use std::ffi::c_void;
    use std::fmt::Write;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};

    /// `EXCEPTION_RECORD` of Windows.
    #[repr(C)]
    struct Record {
        code: u32,
        flags: u32,
        record: *const Record,
        address: *const c_void,
        parameters: u32,
        information: [usize; 15],
    }

    /// `EXCEPTION_POINTERS` of Windows.
    #[repr(C)]
    struct Pointers {
        record: *const Record,
        context: *const c_void,
    }

    type Filter = unsafe extern "system" fn(*const Pointers) -> i32;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetUnhandledExceptionFilter(filter: Option<Filter>) -> Option<Filter>;
        fn GetModuleHandleExW(flags: u32, address: *const u16, module: *mut *mut c_void) -> i32;
        fn GetModuleFileNameW(module: *mut c_void, name: *mut u16, size: u32) -> u32;
        fn CreateDirectoryW(path: *const u16, security: *const c_void) -> i32;
        fn CreateFileW(
            path: *const u16,
            access: u32,
            share: u32,
            security: *const c_void,
            disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn WriteFile(
            file: *mut c_void,
            bytes: *const u8,
            length: u32,
            written: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
    const EXCEPTION_ACCESS_VIOLATION: u32 = 0xC000_0005;
    const GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT: u32 = 2;
    const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 4;
    const FILE_APPEND_DATA: u32 = 4;
    const FILE_SHARE_READ: u32 = 1;
    const OPEN_ALWAYS: u32 = 4;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
    const MAX_PATH: usize = 260;

    /// What the filter needs and is not to make itself: the heap may be
    /// what is broken, or locked by the thread that crashed.
    struct Kept {
        /// The folder of the log and the log, as Windows takes them.
        dir: Vec<u16>,
        path: Vec<u16>,
        versions: String,
    }

    static KEPT: OnceLock<Kept> = OnceLock::new();
    /// The filter that was there before, the C runtime's.
    static PREVIOUS: OnceLock<Option<Filter>> = OnceLock::new();
    /// What the window is drawn with, once that is known.
    pub static RENDERER: Mutex<String> = Mutex::new(String::new());

    /// Text of a fixed length, on the stack. What does not fit is left
    /// out.
    struct Text {
        bytes: [u8; 2048],
        length: usize,
    }

    impl Write for Text {
        fn write_str(&mut self, text: &str) -> std::fmt::Result {
            let room = self.bytes.len() - self.length;
            let length = text.len().min(room);
            self.bytes[self.length..self.length + length]
                .copy_from_slice(&text.as_bytes()[..length]);
            self.length += length;
            Ok(())
        }
    }

    /// What `error.log` gets of a crash. Writing to `Text` never fails.
    fn describe(kept: &Kept, record: &Record) -> Text {
        let mut text = Text {
            bytes: [0; 2048],
            length: 0,
        };
        let address = record.address as usize;
        let _ = write!(
            text,
            "{}\n{}The program crashed in native code: exception 0x{:08X} at address \
             0x{address:X}",
            Utc(super::now()),
            kept.versions,
            record.code
        );
        let mut module = std::ptr::null_mut();
        let found = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                record.address.cast(),
                &mut module,
            )
        } != 0;
        if found {
            let mut name = [0u16; MAX_PATH];
            let length =
                unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), MAX_PATH as u32) } as usize;
            let _ = text.write_str(", in module ");
            for letter in char::decode_utf16(name[..length.min(MAX_PATH)].iter().copied()) {
                let _ = text.write_char(letter.unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            // The offset is what Event Viewer tells as well.
            let _ = write!(
                text,
                " at offset 0x{:X}",
                address.wrapping_sub(module as usize)
            );
        } else {
            let _ = text.write_str(", outside of any module");
        }
        let _ = text.write_str(".\n");
        // Of an access violation Windows tells what was tried and where.
        if record.code == EXCEPTION_ACCESS_VIOLATION && record.parameters >= 2 {
            let tried = match record.information[0] {
                0 => "reading",
                1 => "writing",
                8 => "executing",
                _ => "accessing",
            };
            let _ = writeln!(
                text,
                "Access violation {tried} address 0x{:X}.",
                record.information[1]
            );
        }
        let _ = match RENDERER.try_lock() {
            Ok(renderer) if !renderer.is_empty() => writeln!(text, "Renderer: {renderer}"),
            _ => text.write_str("Renderer: not selected yet\n"),
        };
        let _ = text.write_str(
            "If the module belongs to the graphics driver, the graphics driver crashed. \
             Start \"Rusty6022 (OpenGL renderer)\" or \"Rusty6022 (software renderer)\" \
             from the Start menu, or start rusty6022 with --renderer glow or \
             --fallback-adapter.\n\n",
        );
        text
    }

    /// Added to the log, as `write_log` does, with the calls of Windows
    /// alone.
    fn append(kept: &Kept, text: &Text) {
        unsafe {
            // It fails where the folder is there already.
            CreateDirectoryW(kept.dir.as_ptr(), std::ptr::null());
            let file = CreateFileW(
                kept.path.as_ptr(),
                FILE_APPEND_DATA,
                FILE_SHARE_READ,
                std::ptr::null(),
                OPEN_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            );
            // `INVALID_HANDLE_VALUE`.
            if file as isize == -1 {
                return;
            }
            let mut written = 0;
            WriteFile(
                file,
                text.bytes.as_ptr(),
                text.length as u32,
                &mut written,
                std::ptr::null_mut(),
            );
            CloseHandle(file);
        }
    }

    /// Called by Windows for an exception nothing handled, before the
    /// process ends. A panic does not come here: it is caught where its
    /// thread began.
    unsafe extern "system" fn filter(pointers: *const Pointers) -> i32 {
        // A second thread may crash while the first is told of.
        static TOLD: AtomicBool = AtomicBool::new(false);
        let record = unsafe {
            pointers
                .as_ref()
                .and_then(|pointers| pointers.record.as_ref())
        };
        if let (Some(kept), Some(record)) = (KEPT.get(), record)
            && !TOLD.swap(true, Ordering::SeqCst)
        {
            append(kept, &describe(kept, record));
        }
        // Not handled here: Windows Error Reporting and the event log
        // are to get the crash as before.
        match PREVIOUS.get() {
            Some(Some(previous)) => unsafe { previous(pointers) },
            _ => EXCEPTION_CONTINUE_SEARCH,
        }
    }

    pub fn install() {
        use std::os::windows::ffi::OsStrExt;

        let Some(path) = super::log_path() else {
            return;
        };
        let wide = |path: &std::path::Path| -> Vec<u16> {
            path.as_os_str().encode_wide().chain([0]).collect()
        };
        let kept = Kept {
            dir: path.parent().map(wide).unwrap_or_else(|| vec![0]),
            path: wide(&path),
            versions: crate::app::versions(),
        };
        if KEPT.set(kept).is_ok() {
            let previous = unsafe { SetUnhandledExceptionFilter(Some(filter)) };
            let _ = PREVIOUS.set(previous);
        }
    }
}

/// On Windows, has a crash in native code written to the log, with the
/// module it is in. No box is shown: the process is in no state for one.
pub fn install_crash_filter() {
    #[cfg(windows)]
    native::install();
}

/// What the window is drawn with, the adapter of wgpu or glow, for the
/// crash filter to tell.
pub fn drawn_with(renderer: &str) {
    #[cfg(windows)]
    if let Ok(mut kept) = native::RENDERER.lock() {
        renderer.clone_into(&mut kept);
    }
    #[cfg(not(windows))]
    let _ = renderer;
}

/// Tries the crash filter, with `--crash-test`: a write to an address
/// that is no memory of the program.
#[cfg(windows)]
pub fn crash_test() {
    unsafe {
        std::ptr::without_provenance_mut::<u8>(8).write_volatile(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(Utc(0).to_string(), "1970-01-01 00:00:00 UTC");
        assert_eq!(Utc(951_782_400).to_string(), "2000-02-29 00:00:00 UTC");
        assert_eq!(Utc(1_796_563_845).to_string(), "2026-12-06 13:30:45 UTC");
        assert_eq!(Utc(4_107_542_399).to_string(), "2100-02-28 23:59:59 UTC");
    }
}
