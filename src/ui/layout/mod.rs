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

use ratatui::text::{Line, Span};

mod window_label;
pub use window_label::*;
mod overlays;
pub use overlays::*;
mod history_rows;
mod single;
pub use single::*;
mod list;
pub use list::*;
mod fullscreen;
pub use fullscreen::*;

/// Truncate a `Line`'s spans so the total visible character count ≤ `max_cols`.
pub fn truncate_line(line: Line<'static>, max_cols: usize) -> Line<'static> {
    if max_cols == 0 {
        return Line::from("");
    }
    let mut remaining = max_cols;
    let mut out: Vec<Span<'static>> = Vec::new();
    for span in line.spans {
        if remaining == 0 {
            break;
        }
        let len = span.content.chars().count();
        if len <= remaining {
            remaining -= len;
            out.push(span);
        } else {
            let s: String = span.content.chars().take(remaining).collect();
            out.push(Span::styled(s, span.style));
            remaining = 0;
        }
    }
    Line::from(out)
}
