// SPDX-License-Identifier: MIT

//! The screen an embedded terminal renders. `vt100` owns the grid, the
//! scrollback and the escape-sequence parser; this holds the parser and answers
//! the queries a program makes about the terminal itself.

use std::num::NonZeroU16;

/// Lines kept above the screen for the wheel and the scrollbar.
pub(super) const SCROLLBACK_LINES: usize = 4_000;

pub(super) struct Emulator {
    parser: vt100::Parser,
    rows: u16,
    cols: u16,
}

impl Emulator {
    pub(super) fn new(rows: u16, cols: u16) -> Self {
        let (rows, cols) = (rows.max(1), cols.max(1));
        Self {
            parser: vt100::Parser::new(size(rows), size(cols), SCROLLBACK_LINES),
            rows,
            cols,
        }
    }

    pub(super) fn feed(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
    }

    pub(super) fn resize(&mut self, rows: u16, cols: u16) {
        let (rows, cols) = (rows.max(1), cols.max(1));
        if (rows, cols) == (self.rows, self.cols) {
            return;
        }
        (self.rows, self.cols) = (rows, cols);
        self.parser.set_size(size(rows), size(cols));
    }

    pub(super) fn screen(&self) -> &vt100::Screen {
        self.parser.screen()
    }

    pub(super) fn screen_mut(&mut self) -> &mut vt100::Screen {
        self.parser.screen_mut()
    }

    /// Answers the queries a program sends about the terminal, which `vt100`
    /// parses but does not reply to. `colors` is asked only when a chunk wants
    /// the default colors, so ordinary output never pays for the lookup.
    pub(super) fn replies(
        &self,
        bytes: &[u8],
        colors: impl Fn() -> ([u8; 3], [u8; 3]),
    ) -> Vec<Vec<u8>> {
        if !bytes.contains(&ESCAPE) {
            return Vec::new();
        }
        let mut replies = Vec::new();
        for (query, reply) in [
            (&b"\x1b[6n"[..], Reply::Cursor),
            (&b"\x1b[5n"[..], Reply::Fixed(b"\x1b[0n")),
            (&b"\x1b[>c"[..], Reply::Fixed(b"\x1b[>0;276;0c")),
            (&b"\x1b[c"[..], Reply::Fixed(b"\x1b[?1;2c")),
            (&b"\x1b]10;?"[..], Reply::Color(FOREGROUND_QUERY)),
            (&b"\x1b]11;?"[..], Reply::Color(BACKGROUND_QUERY)),
        ] {
            if !bytes.windows(query.len()).any(|window| window == query) {
                continue;
            }
            match reply {
                Reply::Cursor => {
                    let (row, col) = self.screen().cursor_position();
                    replies.push(format!("\x1b[{};{}R", row + 1, col + 1).into_bytes());
                }
                Reply::Fixed(sequence) => replies.push(sequence.to_vec()),
                Reply::Color(index) => {
                    let (foreground, background) = colors();
                    let [red, green, blue] = if index == FOREGROUND_QUERY {
                        foreground
                    } else {
                        background
                    };
                    let channel = |value: u8| format!("{value:02x}{value:02x}");
                    replies.push(
                        format!(
                            "\x1b]{index};rgb:{}/{}/{}\x1b\\",
                            channel(red),
                            channel(green),
                            channel(blue)
                        )
                        .into_bytes(),
                    );
                }
            }
        }
        replies
    }
}

/// The byte every query starts with.
const ESCAPE: u8 = 0x1b;
/// The OSC indices of the two color queries.
const FOREGROUND_QUERY: u8 = 10;
const BACKGROUND_QUERY: u8 = 11;

enum Reply {
    Cursor,
    Fixed(&'static [u8]),
    /// The OSC index of the color the query asks for.
    Color(u8),
}

fn size(value: u16) -> NonZeroU16 {
    NonZeroU16::new(value).unwrap_or(NonZeroU16::MIN)
}
