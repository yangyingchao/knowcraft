// SPDX-License-Identifier: MIT

//! Painting the terminal: cell metrics, the ANSI palette, and the grid the
//! pane's drawing area shows.

use gtk::{gdk, prelude::*};

use super::selection::{GridPoint, Selection};

/// The size of one character cell, measured from the widget's own font, which
/// is the interface's monospace family at the window's text size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CellMetrics {
    pub(super) width: f64,
    pub(super) height: f64,
}

/// What one frame draws.
pub(super) struct View<'a> {
    pub(super) screen: &'a vt100::Screen,
    pub(super) selection: Option<&'a Selection>,
    pub(super) exit_line: Option<&'a str>,
    pub(super) cursor_on: bool,
}

/// The vertical padding of the strip the exit line is drawn in.
const BANNER_PADDING: f64 = 8.0;
/// The width of the scrollbar drawn while the scrollback has lines.
const SCROLLBAR_WIDTH: f64 = 3.0;

pub(super) fn metrics(area: &gtk::DrawingArea) -> CellMetrics {
    let (width, height) = area.create_pango_layout(Some("M")).pixel_size();
    CellMetrics {
        width: f64::from(width.max(1)),
        height: f64::from(height.max(1)),
    }
}

/// The height the exit line takes from the grid.
pub(super) fn banner_height(metrics: CellMetrics) -> f64 {
    metrics.height + BANNER_PADDING * 2.0
}

/// The cell a pointer position lands on, or `None` outside the grid.
pub(super) fn cell_at(
    area: &gtk::DrawingArea,
    screen: &vt100::Screen,
    x: f64,
    y: f64,
) -> Option<GridPoint> {
    let metrics = metrics(area);
    let (rows, cols) = screen.size();
    let col = (x / metrics.width).floor();
    let row = (y / metrics.height).floor();
    if col < 0.0 || row < 0.0 {
        return None;
    }
    Some(GridPoint {
        row: (row as u16).min(rows.get().saturating_sub(1)),
        col: (col as u16).min(cols.get().saturating_sub(1)),
    })
}

/// The default foreground and background, as the OSC color queries report them.
pub(super) fn reported_colors(area: &gtk::DrawingArea) -> ([u8; 3], [u8; 3]) {
    let theme = theme(area);
    (channels(theme.foreground), channels(theme.background))
}

/// Whether the cursor blinks at this offset in its cycle; block, bar and
/// underline cursors all blink when the program asked for it.
pub(super) fn cursor_visible(screen: &vt100::Screen, phase: bool) -> bool {
    if screen.hide_cursor() {
        return false;
    }
    match screen.cursor_style() {
        vt100::CursorStyle::BlinkBlock
        | vt100::CursorStyle::BlinkUnderline
        | vt100::CursorStyle::BlinkVerticalBar => phase,
        _ => true,
    }
}

pub(super) fn paint(
    area: &gtk::DrawingArea,
    context: &cairo::Context,
    metrics: CellMetrics,
    view: &View<'_>,
) {
    let theme = theme(area);
    let (width, height) = (f64::from(area.width()), f64::from(area.height()));
    let (rows, cols) = view.screen.size();
    let (rows, cols) = (rows.get(), cols.get());

    paint_selection(context, view, &theme, metrics);
    for row in 0..rows {
        paint_row(area, context, view, &theme, metrics, row, cols);
    }
    paint_cursor(area, context, view, &theme, metrics);
    paint_scrollbar(context, view.screen, rows, width, height, &theme);
    if let Some(line) = view.exit_line {
        paint_banner(area, context, line, &theme, metrics, height);
    }
}

fn paint_row(
    area: &gtk::DrawingArea,
    context: &cairo::Context,
    view: &View<'_>,
    theme: &Theme,
    metrics: CellMetrics,
    row: u16,
    cols: u16,
) {
    let y = f64::from(row) * metrics.height;
    let mut col = 0;
    while col < cols {
        let Some(cell) = view.screen.cell(row, col) else {
            return;
        };
        if cell.is_wide_continuation() {
            col += 1;
            continue;
        }
        let attributes = Attributes::of(cell, theme);
        let start = col;
        let mut text = String::new();
        while col < cols {
            let Some(cell) = view.screen.cell(row, col) else {
                break;
            };
            if cell.is_wide_continuation() {
                col += 1;
                continue;
            }
            if Attributes::of(cell, theme) != attributes {
                break;
            }
            if cell.has_contents() {
                text.push_str(cell.contents());
            } else {
                text.push(' ');
            }
            col += 1;
        }
        if let Some(background) = attributes.background {
            set_source(context, background, 1.0);
            context.rectangle(
                f64::from(start) * metrics.width,
                y,
                f64::from(col - start) * metrics.width,
                metrics.height,
            );
            fill(context);
        }
        if text.trim().is_empty() {
            continue;
        }
        set_source(context, attributes.foreground, 1.0);
        let layout = area.create_pango_layout(Some(&text));
        if let Some(attributes) = attributes.pango(text.len()) {
            layout.set_attributes(Some(&attributes));
        }
        context.move_to(f64::from(start) * metrics.width, y);
        pangocairo::functions::show_layout(context, &layout);
    }
}

fn paint_selection(
    context: &cairo::Context,
    view: &View<'_>,
    theme: &Theme,
    metrics: CellMetrics,
) {
    let Some(selection) = view.selection else {
        return;
    };
    let (rows, cols) = view.screen.size();
    set_source(context, theme.accent, 0.35);
    for row in 0..rows.get() {
        for col in 0..cols.get() {
            if selection.contains(row, col) {
                context.rectangle(
                    f64::from(col) * metrics.width,
                    f64::from(row) * metrics.height,
                    metrics.width,
                    metrics.height,
                );
            }
        }
    }
    fill(context);
}

fn paint_cursor(
    area: &gtk::DrawingArea,
    context: &cairo::Context,
    view: &View<'_>,
    theme: &Theme,
    metrics: CellMetrics,
) {
    if !view.cursor_on || view.screen.scrollback() > 0 {
        return;
    }
    let (row, col) = view.screen.cursor_position();
    let x = f64::from(col) * metrics.width;
    let y = f64::from(row) * metrics.height;
    let block = matches!(
        view.screen.cursor_style(),
        vt100::CursorStyle::Default
            | vt100::CursorStyle::BlinkBlock
            | vt100::CursorStyle::SteadyBlock
    );
    set_source(context, theme.foreground, 1.0);
    if block {
        context.rectangle(x, y, metrics.width, metrics.height);
    } else {
        let underline = matches!(
            view.screen.cursor_style(),
            vt100::CursorStyle::BlinkUnderline | vt100::CursorStyle::SteadyUnderline
        );
        if underline {
            context.rectangle(x, y + metrics.height - 2.0, metrics.width, 2.0);
        } else {
            context.rectangle(x, y, 2.0, metrics.height);
        }
    }
    fill(context);
    if !block {
        return;
    }
    // The block covers its cell, so the character under it is repainted in the
    // background color, as a terminal does.
    let Some(cell) = view.screen.cell(row, col) else {
        return;
    };
    if !cell.has_contents() {
        return;
    }
    set_source(context, theme.background, 1.0);
    let layout = area.create_pango_layout(Some(cell.contents()));
    context.move_to(x, y);
    pangocairo::functions::show_layout(context, &layout);
}

fn paint_scrollbar(
    context: &cairo::Context,
    screen: &vt100::Screen,
    rows: u16,
    width: f64,
    height: f64,
    theme: &Theme,
) {
    let history = screen.scrollback_len();
    if history == 0 {
        return;
    }
    let total = f64::from(rows) + history as f64;
    let visible = f64::from(rows);
    let thumb = (visible / total) * height;
    let from_top = total - visible - screen.scrollback() as f64;
    let top = (from_top / total) * height;
    set_source(context, theme.accent, 0.5);
    context.rectangle(width - SCROLLBAR_WIDTH, top, SCROLLBAR_WIDTH, thumb);
    fill(context);
}

fn paint_banner(
    area: &gtk::DrawingArea,
    context: &cairo::Context,
    line: &str,
    theme: &Theme,
    metrics: CellMetrics,
    height: f64,
) {
    let width = f64::from(area.width());
    let strip = banner_height(metrics);
    let top = height - strip;
    set_source(context, theme.surface, 1.0);
    context.rectangle(0.0, top, width, strip);
    fill(context);
    set_source(context, theme.dim_text, 0.4);
    context.rectangle(0.0, top, width, 1.0);
    fill(context);
    set_source(context, theme.dim_text, 1.0);
    let layout = area.create_pango_layout(Some(line));
    context.move_to(BANNER_PADDING, top + BANNER_PADDING);
    pangocairo::functions::show_layout(context, &layout);
}

fn set_source(context: &cairo::Context, color: gdk::RGBA, alpha: f64) {
    context.set_source_rgba(
        f64::from(color.red()),
        f64::from(color.green()),
        f64::from(color.blue()),
        alpha,
    );
}

/// A frame cairo refuses is simply dropped; the next one paints the same cells.
fn fill(context: &cairo::Context) {
    let _ = context.fill();
}

/// The colors a frame paints with: the window theme's own, plus the palette the
/// 16 ANSI colors resolve through.
struct Theme {
    foreground: gdk::RGBA,
    background: gdk::RGBA,
    surface: gdk::RGBA,
    accent: gdk::RGBA,
    dim_text: gdk::RGBA,
    palette: [gdk::RGBA; 16],
}

#[expect(
    deprecated,
    reason = "GTK exposes named theme colors through StyleContext"
)]
fn theme(area: &gtk::DrawingArea) -> Theme {
    let style = area.style_context();
    let color = |name: &str, fallback: gdk::RGBA| style.lookup_color(name).unwrap_or(fallback);
    let foreground = area.color();
    let background = color("knowcraft_bg", foreground);
    Theme {
        foreground,
        background,
        surface: color("knowcraft_surface", background),
        accent: color("knowcraft_accent", foreground),
        dim_text: color("knowcraft_dim_text", foreground),
        palette: palette(is_dark(background)),
    }
}

/// Catppuccin's terminal palettes, the same flavors the file icons follow.
const MOCHA: [&str; 16] = [
    "#45475a", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#bac2de", "#585b70",
    "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#a6adc8",
];
const LATTE: [&str; 16] = [
    "#5c5f77", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299", "#acb0be", "#6c6f85",
    "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299", "#bcc0cc",
];

fn palette(dark: bool) -> [gdk::RGBA; 16] {
    let source = if dark { MOCHA } else { LATTE };
    let mut palette = [gdk::RGBA::new(0.0, 0.0, 0.0, 1.0); 16];
    for (slot, hex) in palette.iter_mut().zip(source) {
        *slot = rgba_from_hex(hex);
    }
    palette
}

fn rgba_from_hex(value: &str) -> gdk::RGBA {
    match crate::ui::theme::parse_rgb_channels(value) {
        Some([red, green, blue]) => rgba(red, green, blue),
        None => gdk::RGBA::new(1.0, 0.0, 1.0, 1.0),
    }
}

fn is_dark(color: gdk::RGBA) -> bool {
    let [red, green, blue] = channels(color);
    u32::from(red) * 299 + u32::from(green) * 587 + u32::from(blue) * 114 < 128_000
}

/// The colors one run of cells shares.
#[derive(Clone, PartialEq)]
struct Attributes {
    foreground: gdk::RGBA,
    background: Option<gdk::RGBA>,
    bold: bool,
    italic: bool,
    underline: bool,
}

impl Attributes {
    fn of(cell: &vt100::Cell, theme: &Theme) -> Self {
        let mut foreground = resolve(cell.fgcolor(), theme, theme.foreground);
        let mut background = resolve(cell.bgcolor(), theme, theme.background);
        if cell.inverse() {
            std::mem::swap(&mut foreground, &mut background);
        }
        if cell.dim() {
            foreground = blend(foreground, background);
        }
        Self {
            foreground,
            background: (background != theme.background).then_some(background),
            bold: cell.bold(),
            italic: cell.italic(),
            underline: cell.underline(),
        }
    }

    /// Pango attributes for weight, slant and underline; the color comes from
    /// the cairo source the run sets.
    fn pango(&self, length: usize) -> Option<gtk::pango::AttrList> {
        if !self.bold && !self.italic && !self.underline {
            return None;
        }
        let mut attributes: Vec<gtk::pango::Attribute> = Vec::new();
        if self.bold {
            attributes.push(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold).into());
        }
        if self.italic {
            attributes.push(gtk::pango::AttrInt::new_style(gtk::pango::Style::Italic).into());
        }
        if self.underline {
            attributes.push(gtk::pango::AttrInt::new_underline(gtk::pango::Underline::Single).into());
        }
        let list = gtk::pango::AttrList::new();
        let end = u32::try_from(length).unwrap_or(u32::MAX);
        for mut attribute in attributes {
            attribute.set_start_index(0);
            attribute.set_end_index(end);
            list.insert(attribute);
        }
        Some(list)
    }
}

fn resolve(color: vt100::Color, theme: &Theme, default: gdk::RGBA) -> gdk::RGBA {
    match color {
        vt100::Color::Default => default,
        vt100::Color::Rgb(red, green, blue) => rgba(red, green, blue),
        vt100::Color::Idx(index) => indexed(index, theme),
    }
}

/// The 16 palette colors, then xterm's 6×6×6 cube, then its 24 grays.
fn indexed(index: u8, theme: &Theme) -> gdk::RGBA {
    let index = usize::from(index);
    if let Some(color) = theme.palette.get(index) {
        return *color;
    }
    let base = index - 16;
    if base < 216 {
        let level = |value: u8| match value {
            0 => 0,
            value => 55 + 40 * (value - 1),
        };
        let base = base as u8;
        return rgba(level(base / 36), level((base % 36) / 6), level(base % 6));
    }
    let gray = 8 + 10 * (base as u8 - 216);
    rgba(gray, gray, gray)
}

fn rgba(red: u8, green: u8, blue: u8) -> gdk::RGBA {
    gdk::RGBA::new(
        f32::from(red) / 255.0,
        f32::from(green) / 255.0,
        f32::from(blue) / 255.0,
        1.0,
    )
}

fn channels(color: gdk::RGBA) -> [u8; 3] {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    [
        channel(color.red()),
        channel(color.green()),
        channel(color.blue()),
    ]
}

/// Half intensity, as the dim attribute asks for.
fn blend(foreground: gdk::RGBA, background: gdk::RGBA) -> gdk::RGBA {
    let mix = |front: f32, back: f32| front * 0.5 + back * 0.5;
    gdk::RGBA::new(
        mix(foreground.red(), background.red()),
        mix(foreground.green(), background.green()),
        mix(foreground.blue(), background.blue()),
        1.0,
    )
}
