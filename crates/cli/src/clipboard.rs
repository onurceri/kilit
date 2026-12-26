//! Takes a pasted key out of the clipboard once it is saved.

/// What `forget` needs to tell whether the clipboard still holds what was pasted.
pub struct Pasted(#[cfg_attr(not(target_os = "macos"), allow(dead_code))] isize);

impl Pasted {
    /// Call it right after a paste. Nothing if this program cannot reach the clipboard,
    /// which over SSH is on another computer.
    pub fn now() -> Option<Self> {
        let remote = ["SSH_CONNECTION", "SSH_TTY"].iter().any(|v| std::env::var_os(v).is_some());
        if remote { None } else { system::mark().map(Self) }
    }
}

/// Clears the clipboard if it still holds the key. Returns what the human should know.
pub fn forgotten(pasted: Option<Pasted>, key: &str) -> &'static str {
    match pasted {
        Some(pasted) if system::forget(&pasted, key) => " It is no longer in the clipboard.",
        _ => " If you copied the key, copy something else now, so that it does not stay in the clipboard.",
    }
}

/// Only whether it changed matters here. Reading the clipboard would show a warning of the
/// system, and it could hold something that is not our business.
#[cfg(target_os = "macos")]
mod system {
    use super::Pasted;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{msg_send, rc::Retained};

    /// Loads AppKit only now, because it would slow down every other command.
    fn class() -> Option<&'static AnyClass> {
        const APPKIT: &std::ffi::CStr = c"/System/Library/Frameworks/AppKit.framework/AppKit";
        // SAFETY: a library of the system that is made to be loaded at any time.
        unsafe { libc::dlopen(APPKIT.as_ptr(), libc::RTLD_LAZY) };
        AnyClass::get(c"NSPasteboard")
    }

    fn general() -> Option<Retained<AnyObject>> {
        // SAFETY: this method takes nothing and returns an object, or nil.
        unsafe { msg_send![class()?, generalPasteboard] }
    }

    fn count(board: &AnyObject) -> isize {
        // SAFETY: it returns an NSInteger.
        unsafe { msg_send![board, changeCount] }
    }

    pub fn mark() -> Option<isize> {
        general().map(|b| count(&b))
    }

    pub fn forget(pasted: &Pasted, _: &str) -> bool {
        general().is_some_and(|b| clear(&b, pasted.0))
    }

    fn clear(board: &AnyObject, pasted: isize) -> bool {
        if count(board) == pasted {
            // SAFETY: it takes nothing and returns an NSInteger.
            let _: isize = unsafe { msg_send![board, clearContents] };
        }
        // Otherwise something else was copied meanwhile, which stays.
        true
    }

    /// On a clipboard of its own, not on the one that everybody uses.
    #[test]
    fn clears_only_what_was_pasted() {
        // SAFETY: it takes nothing and returns an object.
        let board: Retained<AnyObject> = unsafe { msg_send![class().unwrap(), pasteboardWithUniqueName] };
        let before = count(&board);
        assert!(clear(&board, before) && count(&board) != before);
        let after = count(&board);
        assert!(clear(&board, before) && count(&board) == after, "something newer stays");
        // SAFETY: it takes and returns nothing.
        let _: () = unsafe { msg_send![&board, releaseGlobally] };
    }
}

/// With the tools that a desktop has, if it has them.
#[cfg(not(target_os = "macos"))]
mod system {
    use super::*;
    use std::env::var_os;
    use std::process::{Command, Stdio};
    use zeroize::Zeroizing;

    /// How to read and how to clear.
    type Tool = (&'static [&'static str], &'static [&'static str]);
    const WAYLAND: Tool = (&["wl-paste", "--no-newline"], &["wl-copy", "--clear"]);
    const X11: [Tool; 2] = [
        (&["xclip", "-o", "-selection", "clipboard"], &["xclip", "-i", "-selection", "clipboard", "/dev/null"]),
        (&["xsel", "-o", "-b"], &["xsel", "-c", "-b"]),
    ];

    fn tools() -> Vec<Tool> {
        let wayland = var_os("WAYLAND_DISPLAY").map(|_| WAYLAND);
        let x11 = var_os("DISPLAY").map(|_| X11);
        wayland.into_iter().chain(x11.into_iter().flatten()).collect()
    }

    fn run(command: &[&str], out: Stdio) -> Option<Zeroizing<Vec<u8>>> {
        let mut c = Command::new(command[0]);
        let c = c.args(&command[1..]).stdin(Stdio::null()).stdout(out).stderr(Stdio::null());
        let out = c.spawn().ok()?.wait_with_output().ok()?;
        out.status.success().then_some(Zeroizing::new(out.stdout))
    }

    pub fn mark() -> Option<isize> {
        (!tools().is_empty()).then_some(0)
    }

    pub fn forget(_: &Pasted, key: &str) -> bool {
        tools().iter().any(|(read, clear)| {
            let cleared = || run(clear, Stdio::null()).is_some(); // xclip stays, and would keep a pipe open
            run(read, Stdio::piped()).is_some_and(|held| held.trim_ascii() != key.trim().as_bytes() || cleared())
        })
    }
}
