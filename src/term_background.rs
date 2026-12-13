// vlat - A colorful, pretty and over-engineered yet easy to use ping monitoring utility.
// Copyright (C) 2026  Jason D. Rivard <code@jrivard.org>
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

//! Finding out the terminal's background color, by asking it.

use std::io::IsTerminal;

use crate::ui::output_colors::Background;

/// The terminal's background: what it answers, else what `COLORFGBG` says.
///
/// Call this before anything reads the keyboard: the answer arrives as input.
pub fn detect() -> Background {
    if !std::io::stdout().is_terminal() {
        return Background::Unknown;
    }
    if let Some(rgb) = query() {
        return Background::of_color(rgb);
    }
    std::env::var("COLORFGBG").map_or(Background::Unknown, |v| Background::from_colorfgbg(&v))
}

/// How long to wait for a terminal that answers nothing at all.  Long enough
/// for a slow ssh link: an answer that came later would be taken for typing.
#[cfg(unix)]
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

/// Asks for the background color (OSC 11), then for the terminal's type (DA1).
/// Practically every terminal answers the second, in order, so its answer
/// alone means there won't be one to the first.
#[cfg(unix)]
fn query() -> Option<(u8, u8, u8)> {
    use std::io::Write;

    // The plain Linux console and dumb terminals could print the question.
    let term = std::env::var("TERM").unwrap_or_default();
    if matches!(term.as_str(), "" | "dumb" | "linux") || !std::io::stdin().is_terminal() {
        return None;
    }
    // Raw, so the answer is neither echoed nor held back for a newline.
    crossterm::terminal::enable_raw_mode().ok()?;
    let mut out = std::io::stdout();
    let asked = out
        .write_all(b"\x1b]11;?\x1b\\\x1b[c")
        .and_then(|()| out.flush());
    let reply = if asked.is_ok() {
        read_reply()
    } else {
        Vec::new()
    };
    let _ = crossterm::terminal::disable_raw_mode();
    parse_color(&reply)
}

#[cfg(not(unix))]
fn query() -> Option<(u8, u8, u8)> {
    None
}

/// Reads stdin until the DA1 answer has arrived, or `TIMEOUT`.
#[cfg(unix)]
fn read_reply() -> Vec<u8> {
    let deadline = std::time::Instant::now() + TIMEOUT;
    let mut reply = Vec::new();
    while !has_device_attributes(&reply) {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            break;
        }
        let mut fd = libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd; it lives through the call.
        let ready = unsafe { libc::poll(&mut fd, 1, left.as_millis() as libc::c_int + 1) };
        if ready == 0 {
            break;
        }
        if ready < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        let mut buf = [0u8; 256];
        // SAFETY: `buf` is valid for writes of its length.  Not `io::stdin()`,
        // which would buffer, and so swallow, keys typed after the answer.
        let n = unsafe { libc::read(libc::STDIN_FILENO, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            break;
        }
        reply.extend_from_slice(&buf[..n as usize]);
    }
    reply
}

/// Whether `reply` holds a whole DA1 answer: `ESC [ ? 6 4 ; 1 c` or the like.
#[cfg(any(unix, test))]
fn has_device_attributes(reply: &[u8]) -> bool {
    reply.windows(3).enumerate().any(|(i, w)| {
        w == b"\x1b[?"
            && reply[i + 3..]
                .iter()
                .find(|b| !matches!(b, b'0'..=b'9' | b';'))
                == Some(&b'c')
    })
}

/// The color in an OSC 11 answer: `ESC ] 11 ; rgb:RRRR/GGGG/BBBB`, with one to
/// four hex digits each.
#[cfg(any(unix, test))]
fn parse_color(reply: &[u8]) -> Option<(u8, u8, u8)> {
    let reply = String::from_utf8_lossy(reply);
    let (_, answer) = reply.split_once("\x1b]11;")?;
    let end = answer.find(['\x07', '\x1b'])?;
    let (_, channels) = answer[..end].split_once(':')?;
    let mut channels = channels.split('/').map(|hex| {
        let max = match hex.len() {
            n @ 1..=4 => (1u32 << (4 * n)) - 1,
            _ => return None,
        };
        let v = u32::from_str_radix(hex, 16).ok()?;
        Some(((v * 255 + max / 2) / max) as u8)
    });
    Some((channels.next()??, channels.next()??, channels.next()??))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_from_the_answer() {
        let white = Some((255, 255, 255));
        assert_eq!(
            parse_color(b"\x1b]11;rgb:ffff/ffff/ffff\x1b\\\x1b[?62c"),
            white
        );
        assert_eq!(parse_color(b"q\x1b]11;rgb:ff/ff/ff\x07"), white);
        assert_eq!(
            parse_color(b"\x1b]11;rgba:0000/2b2b/3636/ffff\x07"),
            Some((0, 43, 54))
        );
        for bad in [
            &b""[..],
            b"\x1b[?62;4c",
            b"\x1b]11;rgb:ffff/ffff",
            b"\x1b]11;rgb:ffff/ffff\x07",
            b"\x1b]11;rgb:zz/00/00\x07",
        ] {
            assert_eq!(parse_color(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn answer_ends_with_the_device_attributes() {
        assert!(has_device_attributes(b"\x1b[?62;4c"));
        assert!(has_device_attributes(b"\x1b]11;rgb:0/0/0\x07\x1b[?6c"));
        assert!(!has_device_attributes(b"\x1b[?62;4"));
        assert!(!has_device_attributes(b"\x1b]11;rgb:cc/cc/cc\x07"));
    }
}
