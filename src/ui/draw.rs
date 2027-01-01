//! Drawing the screen by the description of the tab: where each block stands and what it looks like. Only `app`
//! changes the state.

use super::app::{App, Choosing, Hit, Stage, Typing, Window, top_page};
use super::input::KEYS;
use super::theme::Theme;
use super::widget::{self, Frame, Place, put};
use crate::blocks::answers::Answers;
use crate::blocks::facts;
use crate::blocks::page::{Page, most_an_hour};
use crate::blocks::series::{Series, day_name};
use crate::blocks::table::{Cell, Cells, columns};
use crate::blocks::{Layout, Show};
use crate::data::condition::show;
use crate::data::row::Kind;
use crate::format::time::Zone;
use crate::text::{clean, cut_end, cut_middle, moment, number, short, size, span, width};
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Clear, Widget};

/// The indent before the first hour of the heatmap: the frame and the date.
const GRID_LEFT: u16 = 17;
/// Labels to the left of the chart.
const AXIS: u16 = 7;
/// A longer line is not visible on the screen.
const SEEN: usize = 16 << 10;
const BOLD: Modifier = Modifier::BOLD;

pub fn screen(app: &mut App, buffer: &mut Buffer) {
    let area = buffer.area;
    app.hits.clear();
    // a wrong setting is visible all the time: otherwise it is unclear why the user's format is missing
    let wrong = app
        .warning
        .clone()
        .or_else(|| app.answers.config.problems.first().cloned());
    let filter = !app.filter.is_empty();
    let line = |shown: bool| Constraint::Length(shown as u16);
    // on a very low screen the main thing stays: the table
    let tall = |rows: u16| line(area.height >= rows);
    let [head, tabs, warn, above, body, info, mut foot] = ratatui::layout::Layout::vertical([
        tall(8),
        tall(6),
        line(wrong.is_some() && area.height >= 12),
        line(filter && area.height >= 10),
        Constraint::Fill(1),
        tall(9),
        tall(7),
    ])
    .areas(area);
    app.resize(body);
    // how many lines the table has is known after counting, and its height depends on it
    let places = arrange(app, body);
    app.prepare();
    let places = if fits(app) {
        arrange(app, body)
    } else {
        places
    };

    header(app, buffer, head);
    tab_line(app, buffer, tabs);
    if let Some(text) = wrong.filter(|_| !warn.is_empty()) {
        let room = warn.width.saturating_sub(2) as usize;
        buffer.set_stringn(
            warn.x + 1,
            warn.y,
            cut_end(&clean(text.as_bytes()), room),
            room,
            app.theme.bad.add_modifier(BOLD),
        );
    }
    if !above.is_empty() {
        filter_line(app, buffer, above);
    }
    match app.windows.last_mut() {
        Some(Window::Record(record)) => {
            let kind = match app.answers.store.data.row(record.index).kind {
                Kind::Request => "Request",
                Kind::Message => "Record",
                Kind::Unparsed => "Unrecognised line",
            };
            let title = format!(
                "{kind} {} of {}",
                number(record.index as u64 + 1),
                number(app.answers.store.data.len() as u64)
            );
            let place = record.draw(buffer, body, &app.theme, &title, "");
            app.hits.push((place, Hit::Record));
        }
        _ => {
            for (at, area) in places {
                block(app, buffer, at, area);
            }
        }
    }
    if let Some((_, chooser)) = &mut app.chooser {
        app.hits.clear();
        chooser.draw(
            buffer,
            body,
            &app.theme,
            if app.answers.is_busy() {
                "counting…"
            } else {
                ""
            },
        );
    }
    // on a low screen there is no line of details: the filter being typed and a message take the last one
    let urgent = app.toast.is_some() || app.typing == Some(Typing::Filter);
    let info = if info.is_empty() && urgent {
        let area = buffer.area;
        let last = Rect::new(area.x, area.bottom() - 1, area.width, 1);
        Clear.render(last, buffer);
        foot = Rect::ZERO;
        last
    } else {
        info
    };
    info_line(app, buffer, info);
    footer(app, buffer, foot);
}

// ---- what stands where ----

/// There are blocks whose height depends on the number of lines.
fn fits(app: &App) -> bool {
    app.page()
        .tab
        .blocks
        .values()
        .any(|block| block.height == "fit")
}

/// Places of the blocks of the page; the others need no counting.
fn arrange(app: &mut App, body: Rect) -> Vec<(usize, Rect)> {
    app.room = (body.width, body.height);
    let (page, shown) = (app.page(), app.blocks());
    // the chosen block may be missing: the screen has become narrower or there is no such field
    let first = shown
        .iter()
        .copied()
        .find(|at| page.tab.blocks[*at].is_active());
    if let Some(first) = first.filter(|_| !shown.contains(&page.focus)) {
        app.page_mut().set_focus(first);
    }
    let page = app.page();
    let (blocks, layout) = (&page.tab.blocks, &page.tab.layout);
    // on a low screen charts give their space to tables, and then tables to each other; what the window is about
    // stays visible to the last
    let is = |at: &usize, show| blocks[*at].show() == show;
    let only = |keep: &dyn Fn(&usize) -> bool| Plan {
        page,
        shown: shown.iter().copied().filter(keep).collect(),
    };
    let plans = [
        only(&|_| true),
        only(&|at| !is(at, Show::Chart) && !is(at, Show::Numbers)),
        only(&|at| is(at, Show::Summary) || *at == page.focus),
    ];
    let plan = plans
        .into_iter()
        .find(|plan| plan.least(layout, body.width, true).1 <= body.height)
        .unwrap_or_else(|| only(&|at| *at == page.focus));
    let mut places = Vec::new();
    plan.split(layout, body, true, &mut places);
    app.set_visible(places.iter().map(|(at, _)| *at).collect());
    let page = app.page_mut();
    let chart = places
        .iter()
        .find(|(at, _)| page.tab.blocks[*at].show() == Show::Chart)
        .map_or(body.width, |(_, area)| area.width);
    page.width = chart.saturating_sub(2 + AXIS) as usize;
    places
}

struct Plan<'a> {
    page: &'a Page,
    shown: Vec<usize>,
}

impl Plan<'_> {
    fn at(&self, name: &str) -> Option<usize> {
        self.page
            .tab
            .blocks
            .get_index_of(name)
            .filter(|at| self.shown.contains(at))
    }

    fn parts<'l>(&self, parts: &'l [Layout]) -> Vec<&'l Layout> {
        parts
            .iter()
            .filter(|part| part.names().iter().any(|name| self.at(name).is_some()))
            .collect()
    }

    /// Neighbours in a row are cramped: they stand one under another.
    fn is_tight(&self, parts: &[&Layout], width: u16) -> bool {
        parts.len() > 1
            && parts
                .iter()
                .map(|part| self.least(part, width, true).0)
                .sum::<u16>()
                > width
    }

    /// Less space than this is not enough: width and height. `width`: how much width there is.
    fn least(&self, layout: &Layout, width: u16, down: bool) -> (u16, u16) {
        match layout {
            Layout::Block(name) => {
                self.at(name)
                    .map_or((0, 0), |at| match self.page.tab.blocks[at].show() {
                        Show::Chart => (20, 7),
                        Show::Heatmap => (GRID_LEFT + 26, 5),
                        Show::Numbers => (20, 4),
                        Show::Summary | Show::Table | Show::Records => (33, 5),
                    })
            }
            Layout::Group(parts) => {
                let parts = self.parts(parts);
                let stacked = down || self.is_tight(&parts, width);
                parts
                    .iter()
                    .map(|part| self.least(part, width, !down))
                    .fold((0, 0), |sum, part| {
                        if stacked {
                            (sum.0.max(part.0), sum.1 + part.1)
                        } else {
                            (sum.0 + part.0, sum.1.max(part.1))
                        }
                    })
            }
        }
    }

    /// How much space a block asks for; of several the first one asks.
    fn wanted(&self, layout: &Layout, area: Rect, down: bool) -> Option<u16> {
        let at = layout.names().into_iter().find_map(|name| self.at(name))?;
        let block = &self.page.tab.blocks[at];
        let (text, whole) = if down {
            (&block.height, area.height)
        } else {
            (&block.width, area.width)
        };
        let part = text
            .strip_suffix('%')
            .and_then(|part| part.parse::<u32>().ok())
            .map(|part| (whole as u32 * part / 100) as u16);
        match (part.or_else(|| text.parse().ok()), block.show()) {
            // a higher chart does not become clearer
            (Some(size), Show::Chart) if down => Some(size.clamp(5, 18)),
            (Some(size), _) if !down && part.is_some() => Some(size.max(30)),
            (Some(size), _) => Some(size),
            (None, Show::Numbers) if down => Some(10u16.div_ceil(per_line(area)) * 2 + 2),
            (None, Show::Summary) if down => Some(5),
            (None, _) if text == "fit" => {
                Some((self.page.states[at].list.len as u16 + 3).clamp(5, (whole / 2).max(5)))
            }
            _ => None,
        }
    }

    fn split(&self, layout: &Layout, area: Rect, down: bool, places: &mut Vec<(usize, Rect)>) {
        let parts = match layout {
            Layout::Block(name) => return places.extend(self.at(name).map(|at| (at, area))),
            Layout::Group(parts) => parts,
        };
        let parts = self.parts(parts);
        let tight = !down && self.is_tight(&parts, area.width);
        let stacked = down || tight;
        let whole = if stacked { area.height } else { area.width };
        let side = |(wide, high): (u16, u16)| if stacked { high } else { wide };
        // the sizes from the description do not fit blocks put one under another: they are for neighbours
        let wanted = |part| {
            if tight {
                None
            } else {
                self.wanted(part, area, down)
            }
        };
        let wants: Vec<_> = parts
            .iter()
            .map(|part| (wanted(part), side(self.least(part, area.width, !down))))
            .collect();
        let mut from = 0;
        for (part, size) in parts.iter().zip(sizes(whole, &wants)) {
            let place = if stacked {
                Rect::new(area.x, area.y + from, area.width, size)
            } else {
                Rect::new(area.x + from, area.y, size, area.height)
            };
            self.split(part, place, !down, places);
            from += size;
        }
    }
}

/// Divides the space: as much as was asked, but so that the others have enough too; what is left goes equally to
/// those that asked for nothing.
fn sizes(whole: u16, wants: &[(Option<u16>, u16)]) -> Vec<u16> {
    let mut sizes: Vec<u16> = wants
        .iter()
        .map(|(want, least)| want.map_or(*least, |want| want.max(*least)))
        .collect();
    let mut over = sizes.iter().sum::<u16>().saturating_sub(whole);
    for (size, (_, least)) in sizes.iter_mut().zip(wants).rev() {
        let cut = over.min(*size - *least);
        (*size, over) = (*size - cut, over - cut);
    }
    // those that did not ask begin with an equal share
    let free: Vec<usize> = (0..wants.len())
        .filter(|at| wants[*at].0.is_none())
        .collect();
    let mut rest = whole.saturating_sub(
        (0..wants.len())
            .filter(|at| wants[*at].0.is_some())
            .map(|at| sizes[at])
            .sum(),
    );
    for (index, at) in free.iter().enumerate() {
        let later: u16 = free[index + 1..].iter().map(|at| wants[*at].1).sum();
        sizes[*at] = (rest / (free.len() - index) as u16)
            .max(wants[*at].1)
            .min(rest.saturating_sub(later));
        rest -= sizes[*at];
    }
    let used: u16 = sizes.iter().sum();
    if let Some(last) = sizes.last_mut() {
        *last = (*last + whole).saturating_sub(used);
    }
    sizes
}

// ---- header and bottom ----

fn header(app: &App, buffer: &mut Buffer, area: Rect) {
    if area.is_empty() {
        return;
    }
    let theme = app.theme;
    let mut state: Vec<(String, Style)> = match app.progress.stage {
        _ if app.paused => vec![("PAUSED".into(), theme.warn.add_modifier(BOLD))],
        Stage::Loading if app.progress.total == 0 => {
            vec![(format!("LOADING {}", size(app.progress.read)), theme.accent)]
        }
        Stage::Loading => {
            let share = app.progress.read as f64 / app.progress.total.max(app.progress.read) as f64;
            let filled = (share * 10.0) as usize;
            let speed = app.rate();
            let passed = app.progress.started.elapsed().as_secs_f64();
            let left = if share > 0.05 && passed > 1.0 {
                format!(" {} left", span(passed / share * (1.0 - share)))
            } else {
                String::new()
            };
            vec![
                (
                    format!("LOADING {:.0}% ", share * 100.0),
                    theme.accent.add_modifier(BOLD),
                ),
                ("━".repeat(filled), theme.accent),
                ("━".repeat(10 - filled), theme.border),
                (
                    if speed > 0.0 {
                        format!(" {}/s{left}", short(speed as u64))
                    } else {
                        String::new()
                    },
                    theme.dim,
                ),
            ]
        }
        Stage::Live => {
            let rate = app.rate();
            let rate = if rate > 0.0 && rate < 1.0 {
                "<1".into()
            } else {
                number(rate.round() as u64)
            };
            vec![
                ("● ".into(), theme.good),
                (format!("LIVE {rate}/s"), theme.good.add_modifier(BOLD)),
            ]
        }
        Stage::Ended if app.warning.is_some() => {
            vec![("INCOMPLETE".into(), theme.bad.add_modifier(BOLD))]
        }
        Stage::Ended => vec![("ENDED".into(), theme.dim.add_modifier(BOLD))],
    };
    // on a narrow screen the speed and the time left give way to the name of the file
    state.truncate(if area.width < 60 { 3 } else { 4 });
    let state_width: usize = state.iter().map(|(t, _)| width(t)).sum();
    let mut x = area.right().saturating_sub(state_width as u16 + 1);
    let end = x.saturating_sub(1);
    for (text, style) in &state {
        x = put(buffer, x, area.y, area.right(), &[(text, *style)]);
    }
    let room = (area.width as usize).saturating_sub(state_width + 4);
    let title = cut_middle(&app.title, (room / 3).max(12));
    let format = if app.format.is_empty() {
        "detecting…".into()
    } else {
        cut_end(&app.format, (room / 4).max(10))
    };
    let mut used = width(&title) + width(&format) + 3;
    let mut x = put(
        buffer,
        area.x + 1,
        area.y,
        end,
        &[
            (&title, theme.accent.add_modifier(BOLD)),
            (" · ", theme.dim),
            (&format, theme.dim),
        ],
    );
    for (index, fact) in facts::head(app.stats(), app.is_messages())
        .into_iter()
        .enumerate()
    {
        used += width(&fact.text) + 3;
        if used > room {
            break;
        }
        let style = if index == 0 {
            theme.text.add_modifier(BOLD)
        } else {
            theme.tone(fact.tone)
        };
        x = put(
            buffer,
            x,
            area.y,
            end,
            &[("   ", theme.dim), (&fact.text, style)],
        );
    }
    // whose settings are in force: a foreign file beside the log must not change them unnoticed
    let config = app.answers.config.used();
    if !config.is_empty() && used + width(&config) + 3 <= room {
        put(
            buffer,
            x,
            area.y,
            end,
            &[("   ", theme.dim), (&config, theme.dim)],
        );
    }
}

fn tab_line(app: &mut App, buffer: &mut Buffer, area: Rect) {
    if area.is_empty() {
        return;
    }
    let theme = app.theme;
    let messages = app.is_messages();
    // the narrower the screen, the shorter the names; the open tab always has a label
    let tabs = app.suiting();
    let titles = |level: usize| -> Vec<String> {
        tabs.iter()
            .enumerate()
            .map(|(place, at)| {
                if level == 4 && *at != app.tab {
                    return String::new();
                }
                let (tab, digit) = (
                    &app.tabs[*at].tab,
                    if place < 9 {
                        (place + 1).to_string()
                    } else {
                        "·".into()
                    },
                );
                let full = tab.title(messages);
                let short = if tab.short.is_empty() {
                    full.split(' ').next().unwrap_or_default()
                } else {
                    &tab.short
                };
                let name = match level {
                    0 => &full,
                    1 if *at == app.tab => &full,
                    3 if *at != app.tab => "",
                    _ => short,
                };
                format!(" {} ", format!("{digit} {name}").trim_end())
            })
            .collect()
    };
    let titles = (0..5)
        .map(titles)
        .find(|t| t.iter().map(|title| width(title)).sum::<usize>() <= area.width as usize)
        .unwrap_or_else(|| titles(4));
    let mut x = area.x;
    for (at, title) in tabs.into_iter().zip(titles) {
        let style = if at == app.tab {
            theme.selected.add_modifier(BOLD)
        } else {
            theme.dim
        };
        let end = put(buffer, x, area.y, area.right(), &[(&title, style)]);
        let place = Rect::new(x, area.y, end - x, 1);
        app.hits.push((Place::new(place, place), Hit::Tab(at)));
        x = end;
    }
}

fn filter_line(app: &App, buffer: &mut Buffer, area: Rect) {
    let theme = app.theme;
    let note = if app.whole.is_ready(&app.answers) {
        "Esc removes the last "
    } else {
        "counting… "
    };
    let end = area.right().saturating_sub(width(note) as u16);
    let mut x = put(
        buffer,
        area.x + 1,
        area.y,
        end,
        &[("Filter ", theme.accent.add_modifier(BOLD))],
    );
    for condition in &app.filter {
        let (field, sign, value) = show(
            condition,
            &app.answers.store,
            &app.answers.config,
            &mut app.answers.zone.clone(),
        );
        let sign = if sign.is_empty() {
            " ".to_string()
        } else {
            format!(" {sign} ")
        };
        x = put(
            buffer,
            x,
            area.y,
            end,
            &[
                (" ", theme.dim),
                (&field, theme.dim),
                (&sign, theme.dim),
                (&cut_middle(&value, 40), theme.text.add_modifier(BOLD)),
                ("  ", theme.dim),
            ],
        );
    }
    put(buffer, end, area.y, area.right(), &[(note, theme.dim)]);
}

/// The full text of the selection, an input field or a message.
fn info_line(app: &App, buffer: &mut Buffer, area: Rect) {
    if area.is_empty() {
        return;
    }
    let theme = app.theme;
    let room = area.width.saturating_sub(2) as usize;
    if let Some((text, bad, _)) = &app.toast {
        let style = if *bad { theme.warn } else { theme.good };
        buffer.set_stringn(
            area.x + 1,
            area.y,
            cut_end(text, room),
            room,
            style.add_modifier(BOLD),
        );
    } else if app.typing == Some(Typing::Filter) {
        let hint = if app.entry.is_empty() {
            "  status >= 500,  apikey = KEY,  duration > 1s,  url contains /api,  error"
        } else {
            ""
        };
        // the end of what is typed is visible
        let skip = app
            .entry
            .chars()
            .count()
            .saturating_sub(room.saturating_sub(10));
        let shown: String = app.entry.chars().skip(skip).collect();
        put(
            buffer,
            area.x + 1,
            area.y,
            area.right(),
            &[
                ("Filter: ", theme.accent),
                (&shown, theme.text.add_modifier(BOLD)),
                ("█", theme.accent),
                (hint, theme.dim),
            ],
        );
    } else {
        let text = clean(app.selected_text(2048).unwrap_or_default().as_bytes());
        buffer.set_stringn(area.x + 1, area.y, cut_end(&text, room), room, theme.dim);
    }
}

fn footer(app: &App, buffer: &mut Buffer, area: Rect) {
    let choosing = app.chooser.as_ref().map(|(choosing, _)| *choosing);
    let keys: Vec<(&str, &str, u8)> = match (choosing, app.typing) {
        (Some(Choosing::Help), _) => vec![("↑↓", "move", 0), ("any key", "close", 0)],
        (Some(_), _) => vec![
            ("↑↓", "move", 0),
            ("type", "to find", 0),
            ("Enter", "choose", 0),
            ("Esc", "cancel", 0),
        ],
        (_, Some(Typing::Filter)) => vec![
            ("Enter", "filter", 0),
            ("Esc", "cancel", 0),
            ("Ctrl+U", "clear", 0),
        ],
        (_, Some(Typing::Find)) => vec![
            ("type", "to search", 0),
            ("Enter", "done", 0),
            ("Esc", "cancel", 0),
            ("↑↓", "to the list", 0),
        ],
        _ => KEYS
            .iter()
            .filter(|key| !key.hint.is_empty())
            .filter_map(|key| Some((key.hint, app.hint(key.action())?, key.rank)))
            .collect(),
    };
    hints(buffer, area, &app.theme, keys);
}

/// Hints of keys. When there is little space the less important ones disappear.
pub fn hints(buffer: &mut Buffer, area: Rect, theme: &Theme, mut keys: Vec<(&str, &str, u8)>) {
    if area.is_empty() {
        return;
    }
    while keys
        .iter()
        .map(|(key, what, _)| width(key) + width(what) + 3)
        .sum::<usize>()
        > area.width as usize + 1
        && let Some(at) = (0..keys.len())
            .filter(|at| keys[*at].2 > 0)
            .max_by_key(|at| keys[*at].2)
    {
        keys.remove(at);
    }
    let mut x = area.x + 1;
    for (key, what, _) in keys {
        x = put(
            buffer,
            x,
            area.y,
            area.right(),
            &[
                (key, theme.accent),
                (" ", theme.dim),
                (what, theme.dim),
                ("  ", theme.dim),
            ],
        );
    }
}

// ---- blocks ----

/// What the log does not have: an empty block must explain why it is empty.
fn nothing(app: &App, otherwise: String) -> String {
    let stats = app.stats();
    match app.progress.stage {
        _ if stats.records() + stats.unparsed > 0 => return otherwise,
        Stage::Loading => "Loading…",
        Stage::Live if app.filter.is_empty() => {
            "Waiting for new lines. Start with --count -1 to read the whole file"
        }
        Stage::Ended if app.filter.is_empty() => "The log is empty",
        _ => "Nothing matches the filter",
    }
    .into()
}

fn block(app: &mut App, buffer: &mut Buffer, at: usize, area: Rect) {
    let theme = app.theme;
    let empty = nothing(app, app.page().empty(at, &app.answers));
    let typing = app.typing == Some(Typing::Find);
    let depth = app.windows.len();
    let zone = &mut app.answers.zone.clone();
    let answers = &app.answers;
    let page = top_page(&mut app.windows, &mut app.tabs[app.tab]);
    let tab = page.tab.clone();
    let block = &tab.blocks[at];
    let focused = page.focus == at;
    let mut title = page.title(at, answers);
    let find = &page.states[at].list.find;
    if typing && focused || !find.is_empty() {
        title.push_str(&format!(
            " · /{find}{}",
            if typing && focused { "█" } else { "" }
        ));
    }
    let mut note = page.note(at, answers);
    if depth > 1 && block.show() == Show::Summary {
        note = format!("{} back", "‹".repeat(depth.min(5)));
    }
    let frame = Frame {
        title: &title,
        note: &note,
        focused,
    };
    let place = match block.show() {
        Show::Table | Show::Records => {
            let columns = columns(block, page.states[at].by.as_ref(), &answers.store.stats);
            // the list can be scrolled while its lines are being read
            let mut list = std::mem::take(&mut page.states[at].list);
            page.states[at].list.find.clone_from(&list.find);
            page.states[at].list.sort = list.sort;
            let mut cells = Cells::new(answers, &page.states[at], SEEN);
            let place = widget::draw(
                buffer,
                area,
                &theme,
                &frame,
                &columns,
                &empty,
                &mut list,
                |line| cells.line(&columns, line),
            );
            page.states[at].list = list;
            place
        }
        Show::Heatmap => heatmap(buffer, area, &theme, &frame, page, at, &empty),
        passive => {
            let state = &page.states[at];
            let inner = widget::frame(buffer, area, &theme, &frame);
            let stats = state.asked.stats(answers);
            match passive {
                Show::Chart => chart(
                    buffer,
                    inner,
                    &theme,
                    &state.table.series,
                    page.marked(at),
                    zone,
                    &empty,
                ),
                Show::Numbers => numbers(
                    buffer,
                    inner,
                    &theme,
                    &facts::numbers(stats, &state.table.series),
                ),
                _ => summary(
                    buffer,
                    inner,
                    &theme,
                    answers,
                    &facts::summary(stats, zone),
                    &empty,
                ),
            }
            return;
        }
    };
    app.hits.push((place, Hit::Block(at)));
}

fn summary(
    buffer: &mut Buffer,
    area: Rect,
    theme: &Theme,
    answers: &Answers,
    lines: &[Vec<Cell>],
    empty: &str,
) {
    if lines.is_empty() && !answers.is_busy() {
        return widget::message(buffer, area, theme, empty);
    }
    for (line, y) in lines.iter().zip(area.y..area.bottom()) {
        let mut x = area.x + 1;
        for cell in line {
            x = put(
                buffer,
                x,
                y,
                area.right(),
                &[(&cell.text, theme.tone(cell.tone)), ("   ", theme.dim)],
            );
        }
    }
}

const TILE: u16 = 13;

fn per_line(area: Rect) -> u16 {
    (area.width.saturating_sub(2) / TILE).max(1)
}

fn numbers(buffer: &mut Buffer, area: Rect, theme: &Theme, tiles: &[(&str, Cell)]) {
    let wide = per_line(Rect {
        width: area.width + 2,
        ..area
    });
    for (index, (name, cell)) in tiles.iter().enumerate() {
        let (x, y) = (
            area.x + 1 + index as u16 % wide * TILE,
            area.y + index as u16 / wide * 2,
        );
        if y + 1 < area.bottom() {
            put(buffer, x, y, area.right(), &[(name, theme.dim)]);
            put(
                buffer,
                x,
                y + 1,
                area.right(),
                &[(&cell.text, theme.tone(cell.tone).add_modifier(BOLD))],
            );
        }
    }
}

const BLOCKS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

/// Bars over time: errors at the bottom in their own colour, labels of time under them.
fn chart(
    buffer: &mut Buffer,
    area: Rect,
    theme: &Theme,
    series: &Series,
    chosen: Option<usize>,
    zone: &mut Zone,
    empty: &str,
) {
    if area.height < 2 || area.width < AXIS + 4 {
        return;
    }
    if series.values.is_empty() {
        widget::message(buffer, area, theme, empty);
        return;
    }
    let plot = Rect::new(area.x + AXIS, area.y, area.width - AXIS, area.height - 1);
    let count = series.values.len();
    let fit = plot.width as usize;
    // a fine scale does not fit as a whole: the part around the selection is visible
    let from = if count > fit {
        chosen
            .unwrap_or(count - 1)
            .saturating_sub(fit / 2)
            .min(count - fit)
    } else {
        0
    };
    let shown = &series.values[from..count.min(from + fit)];
    // the chart takes the whole width, so neighbour bars may differ by a character; a couple of bars is not stretched
    let used = fit.min(shown.len() * 12);
    let left = |index: usize| (index * used / shown.len()) as u16;
    let max = shown.iter().map(|v| v.count).max().unwrap_or(0).max(1);
    let label = short(max);
    put(
        buffer,
        area.x + (AXIS - 1).saturating_sub(width(&label) as u16),
        area.y,
        plot.x,
        &[(&label, theme.dim)],
    );
    if plot.height > 1 {
        put(
            buffer,
            area.x + AXIS - 2,
            plot.bottom() - 1,
            plot.x,
            &[("0", theme.dim)],
        );
    }
    let eighths = plot.height as u64 * 8;
    for (index, value) in shown.iter().enumerate() {
        let scale = |v: u64| {
            if v == 0 {
                0
            } else {
                (v * eighths).div_ceil(max).max(1)
            }
        };
        let (all, bad) = (scale(value.count), scale(value.errors));
        let active = chosen == Some(from + index);
        for line in 0..plot.height as u64 {
            let filled = all.saturating_sub(line * 8).min(8) as usize;
            if filled == 0 {
                break;
            }
            let red = bad.saturating_sub(line * 8).min(8) as usize;
            let (mut symbol, mut style) = (filled, theme.accent);
            if red == filled {
                style = theme.bad;
            } else if red > 0
                && filled == 8
                && let Some(behind) = theme.accent.fg.filter(|_| theme.colours)
            {
                // both colours in one cell: errors at the bottom, the rest behind them
                (symbol, style) = (red, theme.bad.bg(behind));
            } else if red * 2 > filled {
                style = theme.bad;
            }
            if active {
                (symbol, style) = (
                    filled,
                    theme
                        .mark
                        .bg
                        .map_or(style.add_modifier(Modifier::REVERSED), |c| {
                            Style::new().fg(c)
                        }),
                );
            }
            // there is a gap between wide bars
            let (start, end) = (left(index), left(index + 1));
            for x in start..(if used > shown.len() * 2 { end - 1 } else { end }) {
                buffer[(plot.x + x, plot.bottom() - 1 - line as u16)]
                    .set_symbol(BLOCKS[symbol])
                    .set_style(style);
            }
        }
    }
    // labels at the edges and in the middle, if there is space
    let time = |index: usize, zone: &mut Zone| {
        let m = moment((series.start + index as i64 * series.step) * 1000, zone);
        if series.step >= 86_400 {
            format!("{:04}-{:02}-{:02}", m.year, m.month, m.day)
        } else if series.step >= 60 {
            format!("{:02}-{:02} {:02}:{:02}", m.month, m.day, m.hour, m.minute)
        } else {
            format!("{:02}:{:02}:{:02}", m.hour, m.minute, m.second)
        }
    };
    let marks = (used / 24).clamp(1, 6);
    for mark in 0..marks {
        let index = shown.len() * mark / marks;
        put(
            buffer,
            plot.x + left(index),
            area.bottom() - 1,
            area.right(),
            &[(&time(from + index, zone), theme.dim)],
        );
    }
}

fn cell_width(area: Rect) -> u16 {
    (area.width.saturating_sub(GRID_LEFT + 2) / 24).clamp(1, 4)
}

/// The first visible hour: a narrow screen has no space for a whole day, but the chosen hour is visible.
fn first_hour(area: Rect, current: usize) -> usize {
    let room = area.width.saturating_sub(GRID_LEFT + 1) / cell_width(area);
    (current + 1).saturating_sub(room.max(1) as usize)
}

/// The hour that was clicked.
pub fn hour_at(area: Rect, x: u16, current: usize) -> Option<usize> {
    x.checked_sub(area.x + GRID_LEFT)
        .map(|x| (x / cell_width(area)) as usize + first_hour(area, current))
        .filter(|hour| *hour < 24)
}

fn heatmap(
    buffer: &mut Buffer,
    area: Rect,
    theme: &Theme,
    frame: &Frame,
    page: &mut Page,
    at: usize,
    empty: &str,
) -> Place {
    let inner = widget::frame(buffer, area, theme, frame);
    let current = page.hour(at);
    let state = &mut page.states[at];
    let days = &state.table.heat.days;
    let table = Rect::new(
        inner.x,
        inner.y + 1,
        inner.width,
        inner.height.saturating_sub(1),
    );
    let place = Place::new(area, table);
    if days.is_empty() || inner.height < 3 {
        widget::message(buffer, inner, theme, empty);
        return place;
    }
    let (cell, left, max) = (
        cell_width(area),
        area.x + GRID_LEFT,
        most_an_hour(&state.table.heat),
    );
    let first = first_hour(area, current);
    for hour in (first..24).step_by(if cell == 1 { 3 } else { 2 }) {
        put(
            buffer,
            left + (hour - first) as u16 * cell,
            inner.y,
            inner.right(),
            &[(&format!("{hour:02}"), theme.dim)],
        );
    }
    let offset = state.list.scroll(table.height as usize);
    for ((line, (day, hours)), y) in days
        .iter()
        .enumerate()
        .skip(offset)
        .zip(table.y..table.bottom())
    {
        let chosen = line == state.list.at;
        put(
            buffer,
            inner.x + 1,
            y,
            left,
            &[(
                &day_name(*day),
                if chosen { theme.accent } else { theme.text },
            )],
        );
        for (hour, value) in hours.iter().enumerate().skip(first) {
            let (mut symbol, mut style) = theme.heat(value.count, max);
            if chosen && hour == current {
                (symbol, style) = (
                    if value.count == 0 { ' ' } else { '◆' },
                    if frame.focused {
                        theme.selected
                    } else {
                        theme.parked
                    },
                );
            }
            for x in 0..cell {
                let spot = (left + (hour - first) as u16 * cell + x, y);
                if spot.0 < inner.right() {
                    // an empty hour is one dot, not a solid line
                    buffer[spot]
                        .set_char(if value.count == 0 && x != cell / 2 {
                            ' '
                        } else {
                            symbol
                        })
                        .set_style(style);
                }
            }
        }
    }
    widget::scrollbar(
        buffer,
        Rect::new(area.right() - 1, table.y, 1, table.height),
        theme,
        offset,
        table.height as usize,
        days.len(),
        frame.focused,
    );
    place
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everyone_gets_enough_room() {
        assert_eq!(sizes(100, &[(Some(33), 7), (None, 5)]), [33, 67]);
        assert_eq!(sizes(90, &[(None, 5), (None, 5), (None, 5)]), [30, 30, 30]);
        // the one that asked gives way when the others have too little
        assert_eq!(sizes(12, &[(Some(10), 5), (None, 5)]), [7, 5]);
        assert_eq!(sizes(60, &[(None, 43), (Some(30), 16)]), [43, 17]);
        assert_eq!(sizes(50, &[(Some(10), 5), (Some(10), 5)]), [10, 40]);
        for whole in 0..200 {
            assert_eq!(
                sizes(whole.max(15), &[(Some(40), 5), (None, 5), (None, 5)])
                    .iter()
                    .sum::<u16>(),
                whole.max(15)
            );
        }
    }
}
