// SPDX-License-Identifier: MIT

//! Key presses and pastes turned into the bytes a program on a pty reads.

use gtk::gdk::{self, Key, ModifierType};

const ESCAPE: u8 = 0x1b;

/// The bytes a key press sends, or `None` when the key means nothing to the
/// program reading the terminal.
pub(super) fn encode(event: &gdk::KeyEvent, screen: &vt100::Screen) -> Option<Vec<u8>> {
    let key = event.keyval();
    let state = event.modifier_state();
    let control = state.contains(ModifierType::CONTROL_MASK);
    let alt = state.contains(ModifierType::ALT_MASK);
    if let Some(sequence) = special(key, screen) {
        return Some(prefixed(sequence, alt));
    }
    if control {
        return control_byte(key).map(|byte| vec![byte]);
    }
    let mut buffer = [0u8; 4];
    let character = key.to_unicode()?.encode_utf8(&mut buffer);
    Some(prefixed(character.as_bytes(), alt))
}

/// A paste, with the line endings a terminal expects and the brackets a program
/// asked for so it can tell a paste from typing.
pub(super) fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\n");
    let mut bytes = Vec::with_capacity(text.len() + 12);
    if bracketed {
        bytes.extend_from_slice(b"\x1b[200~");
    }
    for character in text.chars() {
        let mut buffer = [0u8; 4];
        match character {
            '\n' => bytes.push(b'\r'),
            character => bytes.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes()),
        }
    }
    if bracketed {
        bytes.extend_from_slice(b"\x1b[201~");
    }
    bytes
}

/// The keys whose bytes a program reads by name rather than by letter. An
/// application that put the terminal in cursor-key mode reads `SS3` forms, and
/// the arrow keys follow whichever mode the program set.
fn special(key: Key, screen: &vt100::Screen) -> Option<&'static [u8]> {
    let application = screen.application_cursor();
    let sequence: &'static [u8] = match key {
        Key::Up if application => b"\x1bOA",
        Key::Up => b"\x1b[A",
        Key::Down if application => b"\x1bOB",
        Key::Down => b"\x1b[B",
        Key::Right if application => b"\x1bOC",
        Key::Right => b"\x1b[C",
        Key::Left if application => b"\x1bOD",
        Key::Left => b"\x1b[D",
        Key::Home if application => b"\x1bOH",
        Key::Home => b"\x1b[H",
        Key::End if application => b"\x1bOF",
        Key::End => b"\x1b[F",
        Key::Insert => b"\x1b[2~",
        Key::Delete => b"\x1b[3~",
        Key::Page_Up => b"\x1b[5~",
        Key::Page_Down => b"\x1b[6~",
        Key::F1 => b"\x1bOP",
        Key::F2 => b"\x1bOQ",
        Key::F3 => b"\x1bOR",
        Key::F4 => b"\x1bOS",
        Key::F5 => b"\x1b[15~",
        Key::F6 => b"\x1b[17~",
        Key::F7 => b"\x1b[18~",
        Key::F8 => b"\x1b[19~",
        Key::F9 => b"\x1b[20~",
        Key::F10 => b"\x1b[21~",
        Key::F11 => b"\x1b[23~",
        Key::F12 => b"\x1b[24~",
        Key::ISO_Left_Tab => b"\x1b[Z",
        Key::Tab => b"\t",
        Key::Return | Key::KP_Enter | Key::ISO_Enter => b"\r",
        Key::BackSpace => b"\x7f",
        Key::Escape => b"\x1b",
        _ => return None,
    };
    Some(sequence)
}

/// `Ctrl` plus a key, as the control characters a terminal sends.
fn control_byte(key: Key) -> Option<u8> {
    let character = key.to_unicode()?;
    Some(match character {
        ' ' | '@' => 0,
        'a'..='z' => (character as u8) - b'a' + 1,
        'A'..='Z' => (character as u8) - b'A' + 1,
        '[' => 27,
        '\\' => 28,
        ']' => 29,
        '^' => 30,
        '_' => 31,
        '?' => 127,
        _ => return None,
    })
}

/// The bytes of a sequence, with the escape `Alt` sends in front of it.
fn prefixed(sequence: &[u8], alt: bool) -> Vec<u8> {
    if !alt {
        return sequence.to_vec();
    }
    let mut bytes = Vec::with_capacity(sequence.len() + 1);
    bytes.push(ESCAPE);
    bytes.extend_from_slice(sequence);
    bytes
}
