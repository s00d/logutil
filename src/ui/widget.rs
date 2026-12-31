//! What the screen is drawn from: a frame, a list, a bar, a text. What is in them is not known here.

use super::theme::Theme;
use crate::blocks::list::{List, Sort};
use crate::blocks::table::{Cell, Column};
use crate::text::{cut_end, cut_middle, width, wrap};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

/// Where a list is drawn: this place tells what was clicked.
#[derive(Default, Clone)]
pub struct Place {
    pub area: Rect,
    pub rows: Rect,
    heads: Vec<(u16, u16, Sort)>,
}

impl Place {
    pub fn new(area: Rect, rows: Rect) -> Place {
        Place {
            area,
            rows,
            heads: Vec::new(),
        }
    }

    /// A click. `true`: on a line; a heading changes the sorting.
    pub fn click(&self, list: &mut List, x: u16, y: u16) -> bool {
        if self.rows.contains((x, y).into()) {
            let at = list.offset + (y - self.rows.y) as usize;
            if at < list.len {
                list.go(at);
                return true;
            }
        } else if y + 1 == self.rows.y
            && let Some(&(.., sort)) = self
                .heads
                .iter()
                .find(|(from, to, _)| (*from..*to).contains(&x))
        {
            list.sort = sort;
            list.reset();
        }
        false
    }
}

pub fn clear(buffer: &mut Buffer, area: Rect) {
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            buffer[(x, y)].reset();
        }
    }
}

/// Pieces of text in a row; returns where it ended.
pub fn put(buffer: &mut Buffer, x: u16, y: u16, end: u16, pieces: &[(&str, Style)]) -> u16 {
    let mut at = x;
    for (text, style) in pieces {
        if at < end {
            at = buffer
                .set_stringn(at, y, text, (end - at) as usize, *style)
                .0;
        }
    }
    at
}

pub fn message(buffer: &mut Buffer, area: Rect, theme: &Theme, text: &str) {
    for (line, y) in wrap(text, area.width.saturating_sub(2) as usize)
        .iter()
        .zip(area.y + area.height.saturating_sub(1) / 2..area.bottom())
    {
        let x = area.x + area.width.saturating_sub(width(line) as u16) / 2;
        buffer.set_stringn(x, y, line, area.width as usize, theme.dim);
    }
}

pub struct Frame<'a> {
    pub title: &'a str,
    /// At the right in the frame.
    pub note: &'a str,
    pub focused: bool,
}

const EDGES: [&str; 6] = ["╭", "╮", "╰", "╯", "─", "│"];

/// A frame with a title; returns the space inside.
pub fn frame(buffer: &mut Buffer, area: Rect, theme: &Theme, frame: &Frame) -> Rect {
    if area.width < 2 || area.height < 2 {
        return Rect::ZERO;
    }
    let style = if frame.focused {
        theme.accent
    } else {
        theme.border
    };
    let (left, right, top, bottom) = (area.x, area.right() - 1, area.y, area.bottom() - 1);
    for x in left + 1..right {
        buffer[(x, top)].set_symbol(EDGES[4]).set_style(style);
        buffer[(x, bottom)].set_symbol(EDGES[4]).set_style(style);
    }
    for y in top + 1..bottom {
        buffer[(left, y)].set_symbol(EDGES[5]).set_style(style);
        buffer[(right, y)].set_symbol(EDGES[5]).set_style(style);
    }
    for (x, y, edge) in [
        (left, top, 0),
        (right, top, 1),
        (left, bottom, 2),
        (right, bottom, 3),
    ] {
        buffer[(x, y)].set_symbol(EDGES[edge]).set_style(style);
    }
    let room = area.width.saturating_sub(4) as usize;
    let title = cut_middle(frame.title, room.saturating_sub(2));
    if !title.is_empty() {
        let style = if frame.focused {
            theme.accent.add_modifier(Modifier::BOLD)
        } else {
            theme.text
        };
        buffer.set_stringn(left + 2, top, format!(" {title} "), room, style);
    }
    let used = width(&title) + 2;
    let note = width(frame.note) + 2;
    if note > 2 && used + note < room {
        buffer.set_stringn(
            right - 1 - note as u16,
            top,
            format!(" {} ", frame.note),
            note,
            theme.dim,
        );
    }
    Rect::new(left + 1, top + 1, area.width - 2, area.height - 2)
}

/// A horizontal bar with the precision of an eighth of a character.
pub fn bar(buffer: &mut Buffer, x: u16, y: u16, room: u16, share: f64, style: Style) {
    let eighths = (share.clamp(0.0, 1.0) * room as f64 * 8.0).round() as usize;
    // even a small value is visible
    let eighths = if share > 0.0 { eighths.max(1) } else { 0 };
    for cell in 0..room as usize {
        let filled = eighths.saturating_sub(cell * 8).min(8);
        if filled > 0 {
            buffer[(x + cell as u16, y)]
                .set_symbol(["▏", "▎", "▍", "▌", "▋", "▊", "▉", "█"][filled - 1])
                .set_style(style);
        }
    }
}

/// A text with highlighted parts, cut by width.
pub fn text(
    buffer: &mut Buffer,
    x: u16,
    y: u16,
    room: usize,
    cell: &Cell,
    theme: &Theme,
    base: Style,
) {
    let own = theme.tone(cell.tone);
    let style = base.patch(
        if base.bg.is_some() || base.add_modifier.contains(Modifier::REVERSED) {
            Style { fg: None, ..own }
        } else {
            own
        },
    );
    let shown = if cell.middle {
        cut_middle(&cell.text, room)
    } else {
        cut_end(&cell.text, room)
    };
    if cell.marks.is_empty() {
        buffer.set_stringn(x, y, &shown, room, style);
        return;
    }
    // the visible beginning is highlighted; if the match is further on, the line is shifted to it
    let first = cell.marks[0].0;
    let mut from = 0;
    if width(&cell.text[..cell.marks[0].1.min(cell.text.len())]) > room {
        from = cell.text[..first]
            .char_indices()
            .rev()
            .take(room / 3)
            .last()
            .map_or(first, |(at, _)| at);
    }
    let mut at = x;
    let end = x + room as u16;
    let mut put = |piece: &str, style: Style| {
        if at < end && !piece.is_empty() {
            at = buffer
                .set_stringn(at, y, piece, (end - at) as usize, style)
                .0;
        }
    };
    if from > 0 {
        put("…", style);
    }
    let mut done = from;
    for &(start, stop) in cell.marks.iter().filter(|m| m.0 >= from) {
        if start >= done && stop <= cell.text.len() {
            put(&cell.text[done..start], style);
            put(&cell.text[start..stop], theme.mark);
            done = stop;
        }
    }
    let rest = &cell.text[done.min(cell.text.len())..];
    let cut = width(rest) > (end - at) as usize;
    buffer.set_stringn(at, y, rest, (end - at) as usize, style);
    if cut && end > x {
        buffer.set_stringn(end - 1, y, "…", 1, style);
    }
}

#[allow(clippy::too_many_arguments)]
/// Draws a list inside a frame. `cells` is called only for visible lines.
pub fn draw(
    buffer: &mut Buffer,
    area: Rect,
    theme: &Theme,
    outer: &Frame,
    columns: &[Column],
    empty: &str,
    list: &mut List,
    mut cells: impl FnMut(usize) -> Option<Vec<Cell>>,
) -> Place {
    let inner = frame(buffer, area, theme, outer);
    let headed = columns.iter().any(|c| !c.title.is_empty()) as u16;
    let rows = Rect::new(
        inner.x,
        inner.y + headed,
        inner.width,
        inner.height.saturating_sub(headed),
    );
    let mut place = Place::new(area, rows);
    let page = rows.height as usize;
    let offset = list.scroll(page);
    if rows.is_empty() || list.len == 0 {
        message(buffer, inner, theme, empty);
        return place;
    }
    let shown = fit(columns, inner.width.saturating_sub(2));
    if headed > 0 {
        place.heads = heads(buffer, inner, theme, columns, &shown, Some(list.sort));
    }
    for (at, y) in (offset..list.len).zip(rows.y..rows.bottom()) {
        let chosen = at == list.at;
        let base = match (chosen, outer.focused) {
            (true, true) => theme.selected,
            (true, false) => theme.parked,
            _ => theme.text,
        };
        if chosen {
            buffer.set_style(Rect::new(inner.x, y, inner.width, 1), base);
        }
        if let Some(cells) = cells(at) {
            put_row(
                buffer,
                inner.x + 1,
                y,
                theme,
                columns,
                &shown,
                &cells,
                base,
                chosen,
            );
        }
    }
    scrollbar(
        buffer,
        Rect::new(area.right() - 1, rows.y, 1, rows.height),
        theme,
        offset,
        page,
        list.len,
        outer.focused,
    );
    place
}

/// Headings of columns; returns where each one is, for a mouse click.
fn heads(
    buffer: &mut Buffer,
    inner: Rect,
    theme: &Theme,
    columns: &[Column],
    shown: &[(usize, u16)],
    sort: Option<Sort>,
) -> Vec<(u16, u16, Sort)> {
    let mut places = Vec::new();
    let mut x = inner.x + 1;
    for &(index, size) in shown {
        let column = &columns[index];
        let active = column.sort.is_some() && column.sort == sort;
        let title = format!("{}{}", column.title, if active { " ↓" } else { "" });
        let title = cut_end(&title, size as usize);
        let left = if column.right {
            x + size - width(&title) as u16
        } else {
            x
        };
        buffer.set_stringn(
            left,
            inner.y,
            &title,
            size as usize,
            if active { theme.accent } else { theme.dim },
        );
        places.extend(column.sort.map(|sort| (x, x + size, sort)));
        x += size + 1;
    }
    places
}

#[allow(clippy::too_many_arguments)]
fn put_row(
    buffer: &mut Buffer,
    mut x: u16,
    y: u16,
    theme: &Theme,
    columns: &[Column],
    shown: &[(usize, u16)],
    row: &[Cell],
    base: Style,
    chosen: bool,
) {
    for &(index, size) in shown {
        if let Some(cell) = row.get(index) {
            if let Some(share) = cell.bar {
                let style = theme.tone(cell.tone);
                bar(
                    buffer,
                    x,
                    y,
                    size,
                    share,
                    if chosen {
                        Style {
                            bg: base.bg,
                            ..style
                        }
                    } else {
                        style
                    },
                );
            } else if columns[index].right {
                let own = width(&cell.text).min(size as usize);
                text(buffer, x + size - own as u16, y, own, cell, theme, base);
            } else {
                text(buffer, x, y, size as usize, cell, theme, base);
            }
        }
        x += size + 1;
    }
}

pub fn scrollbar(
    buffer: &mut Buffer,
    area: Rect,
    theme: &Theme,
    offset: usize,
    page: usize,
    len: usize,
    focused: bool,
) {
    if len <= page || area.height < 2 {
        return;
    }
    let height = area.height as usize;
    let thumb = (page * height / len).clamp(1, height - 1);
    let top = (offset * (height - thumb))
        .div_ceil((len - page).max(1))
        .min(height - thumb);
    for y in 0..height {
        if (top..top + thumb).contains(&y) {
            buffer[(area.x, area.y + y as u16)]
                .set_symbol("┃")
                .set_style(if focused { theme.accent } else { theme.dim });
        }
    }
}

/// Which columns fit and how wide they are.
fn fit(columns: &[Column], room: u16) -> Vec<(usize, u16)> {
    // the main column needs at least this much
    let wanted = (room / 3).clamp(8, 20);
    let mut shown: Vec<usize> = (0..columns.len()).collect();
    loop {
        let fixed: u16 = shown
            .iter()
            .map(|&i| columns[i].width + 1)
            .sum::<u16>()
            .saturating_sub(1);
        let fills = shown.iter().filter(|&&i| columns[i].width == 0).count() as u16;
        let need: u16 = shown
            .iter()
            .filter(|&&i| columns[i].width == 0)
            .map(|&i| wanted.max(columns[i].least))
            .sum();
        if fixed + need > room
            && let Some((at, _)) = shown
                .iter()
                .enumerate()
                .filter(|(_, i)| columns[**i].priority > 0)
                .max_by_key(|(_, i)| columns[**i].priority)
        {
            shown.remove(at);
            continue;
        }
        let free = room.saturating_sub(fixed);
        let mut left = room;
        return shown
            .into_iter()
            .map(|i| {
                let size = if columns[i].width == 0 {
                    free / fills
                } else {
                    columns[i].width
                }
                .min(left);
                left = left.saturating_sub(size + 1);
                (i, size)
            })
            .filter(|(_, size)| *size > 0)
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::table::Field;

    #[test]
    fn columns_disappear_by_priority() {
        let column =
            |title: &str, width, priority| Column::new(Field::Name, title, width, priority);
        let columns = [
            column("url", 0, 0),
            column("count", 10, 0),
            column("bar", 12, 3),
            column("time", 14, 2),
        ];
        let names = |room| {
            fit(&columns, room)
                .iter()
                .map(|(i, _)| columns[*i].title.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(100), ["url", "count", "bar", "time"]);
        assert_eq!(names(50), ["url", "count", "time"]);
        assert_eq!(names(30), ["url", "count"]);
        for room in 0..200 {
            assert!(fit(&columns, room).iter().map(|(_, w)| w + 1).sum::<u16>() <= room + 1);
        }
    }
}
