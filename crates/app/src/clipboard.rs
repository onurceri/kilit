//! Takes a pasted key out of the clipboard once it is saved.

use rune::{Key, KeyEvent};
use std::cell::Cell;

/// Fewer characters at once were typed rather than pasted. No key is shorter.
const PASTE: usize = 8;

/// Notices pastes into the field of the key.
#[derive(Default)]
pub struct Watch {
    length: Cell<usize>,
    shortcut: Cell<bool>,
    pasted: Cell<Option<Pasted>>,
}

/// With the state of the clipboard if the key surely came from there. A password manager
/// can also fill in the field by itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pasted(Option<u64>);

impl Watch {
    pub fn key(&self, event: &KeyEvent) {
        if event.mods.cmd && matches!(&event.key, Key::Text(c) if c.eq_ignore_ascii_case("v")) {
            self.shortcut.set(true);
        }
    }

    /// With the length of the text, whenever it is drawn.
    pub fn see(&self, length: usize) {
        if length >= self.length.replace(length) + PASTE {
            let sure = self.shortcut.take();
            self.pasted.set(Some(Pasted(if sure { revision() } else { None })));
        }
    }

    #[cfg(test)]
    pub fn pasted(&self) -> Option<Pasted> {
        self.pasted.get()
    }

    pub fn take(&self) -> Option<Pasted> {
        self.length.set(0);
        self.shortcut.set(false);
        self.pasted.take()
    }
}

/// For the human, when only they can tell where the key came from.
pub const HINT: &str =
    "Saved. If you copied the key, copy something else now, so that it does not stay in the clipboard.";

/// Goes up with every copy.
fn revision() -> Option<u64> {
    if cfg!(test) { Some(7) } else { rune::clipboard::revision() }
}

/// Clears the clipboard unless something else was copied since. Blocks. False if it may still
/// hold the key.
pub fn forget(pasted: Pasted, key: &str) -> bool {
    let still = match pasted.0 {
        Some(then) => revision() == Some(then),
        // Then only what it holds can tell, and macOS shows a warning when a program reads it.
        None if cfg!(target_os = "macos") => return false,
        None => rune::clipboard::clipboard_read_format("text/plain").is_some_and(|held| {
            let held = zeroize::Zeroizing::new(held);
            held.trim_ascii() == key.as_bytes()
        }),
    };
    if still {
        let _ = rune::clipboard::clipboard_write_formats(rune::clipboard::ClipboardOffer::new().text(""));
    }
    true
}
