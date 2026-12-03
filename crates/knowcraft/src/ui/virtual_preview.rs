// SPDX-License-Identifier: MIT

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
};

use gtk::{glib, prelude::*};
use knowcraft_core::text_action::{self as core_text_action, TextTarget};

use super::preview::text_actions::{self as text_actions, TextAction};

use crate::services::{
    DocumentLayout, DocumentUnit, DocumentUnitKind, Highlighter, SyntaxReference, SyntaxSpan,
    normalize_preview_text,
};

mod code_copy;
mod factory;
mod highlight;
mod hit_test;
mod keyboard;
mod line_numbers;
mod pointer;
mod rows;
mod scrollbar;
mod selection;
mod source;
mod space;
mod table_cell;
mod tags;
mod text_view;
#[cfg(test)]
use code_copy::code_block_copy_text;
#[cfg(test)]
use highlight::local_selection;
use highlight::selection_text;
use highlight::update_all_bound_selection;
use hit_test::point_at;
#[cfg(test)]
use hit_test::{link_point_at, matching_link};
use keyboard::install_keyboard_selection;
#[cfg(test)]
use pointer::drag_threshold_crossed;
use pointer::install_pointer_selection;
pub(super) use pointer::open_web_link;
use rows::{align_document_row, apply_source_view_wrap, document_wrap_mode};
#[cfg(test)]
use rows::{bind_document_row, bind_source_row};
pub(super) use selection::match_ranges;
#[cfg(test)]
use source::source_line_numbers;
use source::source_units;
pub(super) use space::SelectionSpace;
pub(super) use table_cell::set_table_cell;
#[cfg(test)]
use table_cell::{bounded_text_prefix, styled_markup};
#[cfg(test)]
use tags::document_tag_table;
pub(super) use tags::{apply_source_spans, ensure_document_text_tags};
#[cfg(test)]
use text_view::plain_text_view;
pub(super) use text_view::schedule_document_view_size;
use text_view::{rendered_width, size_document_row};

#[derive(Clone, Copy)]
pub(super) struct TextMatch(DocumentSelection);

const SOURCE_UNIT_BYTES: usize = 16 * 1024;
const SOURCE_UNIT_LINES: usize = 64;
const PATHOLOGICAL_TEXT_UNIT_BYTES: usize = 2 * 1024;
const TABLE_CELL_DISPLAY_BYTES: usize = 512;
const TABLE_CELL_MARKUP_BYTES: usize = 16 * 1024;
const VIRTUAL_ROW_MIN_HEIGHT: i32 = 16;
const AUTOSCROLL_EDGE: f64 = 36.0;

#[derive(Clone)]
enum PreviewUnit {
    Document(DocumentUnit),
    Source(SourceUnit),
}

impl PreviewUnit {
    fn display_text(&self) -> &str {
        match self {
            Self::Document(unit) => &unit.text,
            Self::Source(unit) => unit.display_text(),
        }
    }

    fn copy_text(&self) -> &str {
        match self {
            Self::Document(unit) => &unit.copy_text,
            Self::Source(unit) => &unit.source,
        }
    }

    fn selection_len(&self) -> usize {
        match self {
            Self::Document(DocumentUnit {
                kind: DocumentUnitKind::Table { .. } | DocumentUnitKind::Media { .. },
                ..
            }) => 1,
            _ => self
                .display_text()
                .chars()
                .count()
                .max(usize::from(!self.copy_text().is_empty())),
        }
    }
}

#[derive(Clone)]
struct SourceUnit {
    source: String,
    display_end: usize,
    first_line: usize,
    line_count: usize,
    continuation: bool,
    /// Highlighted ranges of `source`, in characters.
    spans: Rc<[SyntaxSpan]>,
}

impl SourceUnit {
    fn new(source: String, first_line: usize, line_count: usize, continuation: bool) -> Self {
        Self {
            display_end: source.strip_suffix('\n').unwrap_or(&source).len(),
            source,
            first_line,
            line_count,
            continuation,
            spans: Vec::new().into(),
        }
    }

    fn display_text(&self) -> &str {
        &self.source[..self.display_end]
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct SelectionPoint {
    unit: usize,
    offset: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DocumentSelection {
    anchor: SelectionPoint,
    focus: SelectionPoint,
}

impl DocumentSelection {
    fn normalized(self) -> (SelectionPoint, SelectionPoint) {
        if self.anchor <= self.focus {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }

    fn is_empty(self) -> bool {
        self.anchor == self.focus
    }
}

#[derive(Default)]
struct BoundRow {
    materialized: bool,
    root: glib::WeakRef<gtk::Box>,
    view: glib::WeakRef<super::document_view::DocumentTextView>,
    table: glib::WeakRef<gtk::Box>,
}

impl BoundRow {
    fn mapped_root(&self) -> Option<gtk::Box> {
        // GTK keeps prefetched rows bound with stale allocations while hidden.
        self.root.upgrade().filter(|row| row.is_mapped())
    }
}

pub(super) struct VirtualPreviewState {
    units: Rc<Vec<PreviewUnit>>,
    space: Rc<SelectionSpace>,
    list: glib::WeakRef<gtk::ListView>,
    tables: RefCell<HashMap<usize, Rc<super::table_view::TableState>>>,
    wrapped: Cell<bool>,
    selection: Cell<Option<DocumentSelection>>,
    bound: RefCell<HashMap<usize, BoundRow>>,
    dragging: Cell<bool>,
    press: Cell<(f64, f64)>,
    pointer: Cell<(f64, f64)>,
    drag_generation: Cell<u64>,
    hovered: Cell<Option<(usize, usize)>>,
    pressed_link: RefCell<Option<String>>,
    media_cache: Rc<super::document_media::MediaCache>,
    annotations: RefCell<Option<Rc<super::annotation::AnnotationController>>>,
    toolbar: RefCell<Option<super::annotation::AnnotationToolbar>>,
    /// 预览面的共享状态；智能动作的浏览器句柄与抓取回调都从这里取。
    preview: RefCell<Option<Weak<super::preview::PreviewState>>>,
    notice: glib::WeakRef<gtk::Box>,
    stale_notice: RefCell<Option<gtk::Box>>,
}

pub(super) fn rendered_document(
    layout: DocumentLayout,
    warnings: Vec<String>,
    wrapped: bool,
    document_path: Option<std::path::PathBuf>,
) -> (gtk::Box, Rc<VirtualPreviewState>) {
    let units = layout
        .units
        .into_iter()
        .map(PreviewUnit::Document)
        .collect();
    virtual_preview(units, warnings, false, wrapped, document_path)
}

pub(super) fn source_document(
    content: &str,
    truncated: bool,
    wrapped: bool,
    syntax: Option<&'static SyntaxReference>,
) -> (gtk::Box, Rc<VirtualPreviewState>) {
    let content = normalize_preview_text(content);
    let (mut source, split_lines) = source_units(&content);
    if let Some(syntax) = syntax {
        // One highlighter walks the whole text: the units are consecutive, so
        // their parse states have to follow each other. Split pathological
        // lines are fragments of a single line and keep no ranges.
        let mut highlighter = Highlighter::new(syntax);
        for unit in source.iter_mut() {
            let spans = highlighter.highlight(&unit.source);
            if !unit.continuation {
                unit.spans = spans.into();
            }
        }
    }
    let units = source.into_iter().map(PreviewUnit::Source).collect();
    let (container, state) = virtual_preview(units, Vec::new(), true, wrapped, None);
    if truncated || split_lines {
        let message = match (truncated, split_lines) {
            (true, true) => {
                "Long source lines are split into virtual rows for responsive scrolling; file reading was limited to the first 1 MB. Copy preserves the complete loaded text and original line breaks."
            }
            (true, false) => "Preview limited to the first 1 MB",
            (false, true) => {
                "Long source lines are split into virtual rows for responsive scrolling. Copy preserves the complete text and original line breaks."
            }
            (false, false) => unreachable!(),
        };
        let notice = gtk::Label::new(Some(&crate::i18n::tr(message)));
        notice.add_css_class("preview-note");
        notice.set_wrap(true);
        container.append(&notice);
    }
    (container, state)
}

pub(super) fn use_virtual_plain_source(content: &str) -> bool {
    content.len() > 128 * 1024
        || content.lines().count() > 512
        || content
            .lines()
            .any(|line| line.len() > PATHOLOGICAL_TEXT_UNIT_BYTES)
}

fn virtual_preview(
    units: Vec<PreviewUnit>,
    warnings: Vec<String>,
    source: bool,
    wrapped: bool,
    document_path: Option<std::path::PathBuf>,
) -> (gtk::Box, Rc<VirtualPreviewState>) {
    let state = VirtualPreviewState::new(units, wrapped, document_path);
    if let Some(container) = single_table_preview(&state, &warnings) {
        return (container, state);
    }
    let list = preview_list(&state, source);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .build();
    if !source {
        resize_rows_with_viewport(&scroll, &state);
    }
    state.list.set(Some(&list));
    install_pointer_selection(&list, &scroll, state.clone());
    install_keyboard_selection(&list, state.clone());

    let container = notice_container(&warnings);
    state.notice.set(Some(&container));
    container.append(&scrollbar::wrap(&scroll, &state));
    (container, state)
}

pub(super) fn notice_container(warnings: &[String]) -> gtk::Box {
    let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
    container.set_vexpand(true);
    for warning in warnings {
        container.append(&super::preview::document_notice(warning));
    }
    container
}

/// A document that is one table shows the table view itself, not a list.
fn single_table_preview(state: &VirtualPreviewState, warnings: &[String]) -> Option<gtk::Box> {
    let [
        PreviewUnit::Document(DocumentUnit {
            kind: DocumentUnitKind::Table { rows, .. },
            ..
        }),
    ] = state.units.as_slice()
    else {
        return None;
    };
    let table = super::table_view::TableState::new(rows.clone());
    let container = notice_container(warnings);
    container.append(&table.widget_with_height(true));
    state.tables.borrow_mut().insert(0, table);
    Some(container)
}

fn preview_list(state: &Rc<VirtualPreviewState>, source: bool) -> gtk::ListView {
    let model = gtk::StringList::new(&vec![""; state.units.len()]);
    let selection = gtk::NoSelection::new(Some(model));
    let factory = factory::row_factory(state, source);
    let list = gtk::ListView::new(Some(selection), Some(factory));
    list.add_css_class("preview-virtual-list");
    list.add_css_class(if source {
        "preview-virtual-source"
    } else {
        "preview-document"
    });
    list.set_accessible_role(gtk::AccessibleRole::Document);
    list.set_focusable(true);
    list.set_hexpand(true);
    list.set_vexpand(true);
    list
}

fn resize_rows_with_viewport(scroll: &gtk::ScrolledWindow, state: &Rc<VirtualPreviewState>) {
    let weak_state = Rc::downgrade(state);
    let measured_width = Cell::new(0);
    scroll
        .hadjustment()
        .connect_page_size_notify(move |adjustment| {
            let width = adjustment.page_size().round() as i32;
            if width <= 0 || measured_width.replace(width) == width {
                return;
            }
            let Some(state) = weak_state.upgrade() else {
                return;
            };
            for bound in state.bound.borrow().values() {
                size_document_row(bound, rendered_width(width));
            }
        });
}

impl VirtualPreviewState {
    fn new(
        units: Vec<PreviewUnit>,
        wrapped: bool,
        document_path: Option<std::path::PathBuf>,
    ) -> Rc<Self> {
        let units = Rc::new(units);
        let space = Rc::new(SelectionSpace::from_units(&units));
        Rc::new(Self {
            units,
            space,
            list: glib::WeakRef::new(),
            tables: RefCell::new(HashMap::new()),
            wrapped: Cell::new(wrapped),
            selection: Cell::new(None),
            bound: RefCell::new(HashMap::new()),
            dragging: Cell::new(false),
            press: Cell::new((0.0, 0.0)),
            pointer: Cell::new((0.0, 0.0)),
            drag_generation: Cell::new(0),
            hovered: Cell::new(None),
            pressed_link: RefCell::new(None),
            media_cache: super::document_media::MediaCache::new(document_path),
            annotations: RefCell::new(None),
            toolbar: RefCell::new(None),
            preview: RefCell::new(None),
            notice: glib::WeakRef::new(),
            stale_notice: RefCell::new(None),
        })
    }

    pub(super) fn can_find(&self) -> bool {
        self.units
            .iter()
            .any(|unit| !unit.display_text().is_empty())
    }

    pub(super) fn space(&self) -> Rc<SelectionSpace> {
        self.space.clone()
    }

    #[cfg(test)]
    pub(super) fn has_annotations(&self) -> bool {
        self.annotations.borrow().is_some()
    }

    /// 绑定标注状态，安装创建工具条与刷新回调。
    pub(super) fn set_annotations(
        self: &Rc<Self>,
        controller: Rc<super::annotation::AnnotationController>,
        preview: Option<&Rc<super::preview::PreviewState>>,
    ) {
        self.preview.replace(preview.map(Rc::downgrade));
        let weak_state = Rc::downgrade(self);
        controller.set_on_update(Rc::new(move || {
            if let Some(state) = weak_state.upgrade() {
                state.refresh_annotations();
            }
        }));
        let weak_state = Rc::downgrade(self);
        controller.set_on_error(Rc::new(move |message| {
            if let Some(state) = weak_state.upgrade()
                && let Some(list) = state.list.upgrade()
            {
                super::annotation::show_write_error(list.upcast_ref(), message);
            }
        }));

        self.install_toolbar(controller.document_id().is_some());
        self.annotations.replace(Some(controller));
        self.refresh_annotations();
    }

    /// 没有标注控制器时也装上工具条：此时只提供复制与智能动作。
    pub(super) fn set_text_action_host(
        self: &Rc<Self>,
        preview: Option<&Rc<super::preview::PreviewState>>,
    ) {
        self.preview.replace(preview.map(Rc::downgrade));
        self.install_toolbar(false);
    }

    /// 按能力集安装选区工具条；智能动作按钮由识别结果控制显隐。
    fn install_toolbar(self: &Rc<Self>, annotate: bool) {
        let weak_state = Rc::downgrade(self);
        let on_action = Rc::new(move |action| {
            if let Some(state) = weak_state.upgrade() {
                state.create_annotation(action);
            }
        });
        let weak_state = Rc::downgrade(self);
        let on_copy = Rc::new(move || {
            if let Some(state) = weak_state.upgrade() {
                state.copy_selection();
            }
        });
        let weak_state = Rc::downgrade(self);
        let on_text_action = Rc::new(move |action| {
            if let Some(state) = weak_state.upgrade() {
                state.perform_text_action(action);
            }
        });
        self.toolbar
            .replace(Some(super::annotation::AnnotationToolbar::new(
                super::annotation::ToolbarCapabilities { annotate },
                on_action,
                on_copy,
                on_text_action,
            )));
    }

    fn refresh_annotations(self: &Rc<Self>) {
        let indices = self.bound.borrow().keys().copied().collect::<Vec<_>>();
        for index in indices {
            highlight::update_bound_annotations(self, index);
        }
        self.update_stale_notice();
    }

    fn update_stale_notice(self: &Rc<Self>) {
        let Some(notice) = self.notice.upgrade() else {
            return;
        };
        let Some(controller) = self.annotations.borrow().clone() else {
            return;
        };
        super::annotation::update_stale_notice(&notice, &self.stale_notice, &controller);
    }

    fn create_annotation(self: &Rc<Self>, action: super::annotation::AnnotationToolbarAction) {
        let Some(controller) = self.annotations.borrow().clone() else {
            return;
        };
        let Some(selection) = self.selection.get() else {
            return;
        };
        let Some(range) = self.space.selection_range(selection) else {
            return;
        };
        self.hide_toolbar();
        if action == super::annotation::AnnotationToolbarAction::Note {
            let Some(list) = self.list.upgrade() else {
                return;
            };
            let controller_for_note = controller.clone();
            super::annotation::prompt_note(
                list.upcast_ref(),
                "",
                Rc::new(move |note| controller_for_note.create("note", range, note)),
            );
        } else {
            controller.create(action.kind(), range, String::new());
        }
        self.selection.set(None);
        highlight::update_all_bound_selection(self);
    }

    fn copy_selection(&self) {
        let Some(text) = highlight::selection_text(self) else {
            return;
        };
        if let Some(list) = self.list.upgrade() {
            list.primary_clipboard().set_text(&text);
        }
    }

    /// 识别当前选区；没有选区或识别不出时是 `TextTarget::None`。
    fn text_target(&self) -> TextTarget {
        selection_text(self).map_or(TextTarget::None, |text| core_text_action::classify(&text))
    }

    /// 识别结果对应的智能动作，顺序与动作表一致。
    fn visible_text_actions(&self, target: &TextTarget) -> Vec<TextAction> {
        let state = self.preview.borrow().as_ref().and_then(Weak::upgrade);
        text_actions::visible_actions(state.as_deref(), target)
    }

    /// 工具条与右键菜单共用的执行入口。
    fn perform_text_action(self: &Rc<Self>, action: TextAction) {
        let Some(selection) = selection_text(self) else {
            return;
        };
        let Some(list) = self.list.upgrade() else {
            return;
        };
        let state = self.preview.borrow().as_ref().and_then(Weak::upgrade);
        let ctx = text_actions::context_for(state.as_deref(), list.upcast(), selection);
        let target = core_text_action::classify(&ctx.selection);
        text_actions::run(action, &target, &ctx);
    }

    /// 选区上的右键菜单；不能标注又识别不出目标时不弹。
    pub(super) fn open_text_menu(self: &Rc<Self>, x: f64, y: f64) -> bool {
        let annotate = self
            .annotations
            .borrow()
            .as_ref()
            .is_some_and(|controller| controller.document_id().is_some());
        let target = self.text_target();
        if !text_actions::shows_for(annotate, &target) {
            return false;
        }
        let Some(list) = self.list.upgrade() else {
            return false;
        };
        let rect = self
            .selection
            .get()
            .and_then(|selection| self.selection_anchor_rect(selection))
            .unwrap_or((x, y, 1.0, 1.0));
        let state = self.preview.borrow().as_ref().and_then(Weak::upgrade);
        let weak = Rc::downgrade(self);
        let on_action = Rc::new(move |action| {
            if let Some(state) = weak.upgrade() {
                state.perform_text_action(action);
            }
        });
        super::preview::text_menu::popup_text_menu(
            &list,
            rect,
            &target,
            text_actions::env_for(state.as_deref(), &target),
            on_action,
        );
        true
    }

    pub(super) fn hide_toolbar(&self) {
        if let Some(toolbar) = self.toolbar.borrow().as_ref() {
            toolbar.hide();
        }
    }

    /// 切换视图或文件时取消重选模式并收起工具条。
    pub(super) fn cancel_annotation_interaction(&self) {
        self.cancel_adjust();
        self.hide_toolbar();
    }

    /// 切换回本视图时重新读取标注集合。
    pub(super) fn reload_annotations(&self) {
        if let Some(controller) = self.annotations.borrow().clone() {
            controller.reload();
        }
    }

    /// 选区稳定后：重选模式直接覆盖原范围，否则弹出创建工具条。
    ///
    /// 已登记文件照旧；库外与未登记文件只在识别出目标时弹出，浮层只含该动作与复制。
    pub(super) fn settle_selection(self: &Rc<Self>) {
        let annotate = self
            .annotations
            .borrow()
            .as_ref()
            .is_some_and(|controller| controller.document_id().is_some());
        let target = self.text_target();
        if !text_actions::shows_for(annotate, &target) {
            self.cancel_annotation_interaction();
            return;
        }
        let Some(selection) = self
            .selection
            .get()
            .filter(|selection| !selection.is_empty())
        else {
            self.cancel_annotation_interaction();
            return;
        };
        let Some(range) = self.space.selection_range(selection) else {
            self.cancel_adjust();
            return;
        };
        let pending = self
            .annotations
            .borrow()
            .clone()
            .filter(|controller| controller.pending().is_some());
        if let Some(controller) = pending {
            controller.commit_adjust(range);
            self.selection.set(None);
            highlight::update_all_bound_selection(self);
            self.hide_toolbar();
            return;
        }
        let Some(rect) = self.selection_anchor_rect(selection) else {
            return;
        };
        let Some(list) = self.list.upgrade() else {
            return;
        };
        if let Some(toolbar) = self.toolbar.borrow().as_ref() {
            toolbar.set_text_actions(&self.visible_text_actions(&target));
            toolbar.show(list.upcast_ref(), rect);
        }
    }

    pub(super) fn cancel_adjust(&self) {
        if let Some(controller) = self.annotations.borrow().as_ref() {
            controller.cancel_adjust();
        }
    }

    fn selection_anchor_rect(&self, selection: DocumentSelection) -> Option<(f64, f64, f64, f64)> {
        let (start, _) = selection.normalized();
        self.point_anchor_rect(start)
    }

    fn point_anchor_rect(&self, point: SelectionPoint) -> Option<(f64, f64, f64, f64)> {
        let list = self.list.upgrade()?;
        let bound = self.bound.borrow();
        let row = bound.get(&point.unit)?;
        let view = row.view.upgrade()?;
        let bounds = view.compute_bounds(&list)?;
        let buffer = view.buffer();
        let iter = buffer.iter_at_offset(
            i32::try_from(point.offset)
                .unwrap_or(i32::MAX)
                .min(buffer.char_count()),
        );
        let location = view.iter_location(&iter);
        Some((
            f64::from(bounds.x()) + f64::from(location.x()),
            f64::from(bounds.y()) + f64::from(location.y()),
            f64::from(location.width().max(1)),
            f64::from(location.height().max(1)),
        ))
    }

    /// 点按位置命中的标注与用于锚定菜单的矩形。
    pub(super) fn annotation_at(
        &self,
        list: &gtk::ListView,
        x: f64,
        y: f64,
    ) -> Option<(knowcraft_core::model::Annotation, (f64, f64, f64, f64))> {
        let controller = self.annotations.borrow().clone()?;
        let point = point_at(list, self, x, y)?;
        let offset = self.space.global(point.unit, point.offset);
        let annotation = controller.hit(offset)?;
        let rect = self.point_anchor_rect(point)?;
        Some((annotation, rect))
    }

    pub(super) fn open_annotation_menu(
        self: &Rc<Self>,
        annotation: knowcraft_core::model::Annotation,
        rect: (f64, f64, f64, f64),
    ) {
        let Some(controller) = self.annotations.borrow().clone() else {
            return;
        };
        let Some(list) = self.list.upgrade() else {
            return;
        };
        let nm = annotation.nm.clone();
        let initial = annotation.note_text.clone().unwrap_or_default();
        let on_edit: Rc<dyn Fn()> = Rc::new({
            let nm = nm.clone();
            let controller = controller.clone();
            let list = list.clone();
            move || {
                let nm = nm.clone();
                let controller = controller.clone();
                super::annotation::prompt_note(
                    list.upcast_ref(),
                    &initial,
                    Rc::new(move |text| controller.update_note(&nm, &text)),
                );
            }
        });
        let on_color: Rc<dyn Fn(&'static str)> = Rc::new({
            let nm = nm.clone();
            let controller = controller.clone();
            move |color| controller.update_color(&nm, color)
        });
        let on_adjust: Rc<dyn Fn()> = Rc::new({
            let nm = nm.clone();
            let controller = controller.clone();
            move || controller.begin_adjust(&nm)
        });
        let on_delete: Rc<dyn Fn()> = Rc::new({
            let nm = nm.clone();
            let controller = controller.clone();
            move || controller.delete(&nm)
        });
        super::annotation::annotation_menu(
            list.upcast_ref(),
            rect,
            super::annotation::AnnotationCapabilities::TEXT,
            super::annotation::AnnotationMenuCallbacks {
                edit: on_edit,
                color: on_color,
                adjust: on_adjust,
                delete: on_delete,
            },
        );
    }

    pub(super) fn find_matches(&self, query: &str) -> Vec<TextMatch> {
        let mut text = String::new();
        let mut starts = Vec::new();
        let mut length = 0;
        for (index, unit) in self.units.iter().enumerate() {
            if unit.display_text().is_empty() {
                continue;
            }
            starts.push((length, index));
            text.push_str(unit.display_text());
            length += unit.display_text().chars().count();
            if unit.copy_text().ends_with('\n') && !unit.display_text().ends_with('\n') {
                text.push('\n');
                length += 1;
            }
        }
        if starts.is_empty() {
            return Vec::new();
        }
        let point = |offset: usize| {
            let (start, unit) = starts[starts
                .partition_point(|(start, _)| *start <= offset)
                .saturating_sub(1)];
            SelectionPoint {
                unit,
                offset: (offset - start).min(self.units[unit].selection_len()),
            }
        };
        match_ranges(&text, query)
            .into_iter()
            .map(|(start, end)| {
                TextMatch(DocumentSelection {
                    anchor: point(start),
                    focus: point(end),
                })
            })
            .collect()
    }

    pub(super) fn select_match(self: &Rc<Self>, found: TextMatch) {
        self.select_and_reveal(found.0);
    }

    pub(super) fn clear_selection(&self) {
        self.selection.set(None);
        update_all_bound_selection(self);
    }

    fn select_and_reveal(self: &Rc<Self>, selection: DocumentSelection) {
        self.selection.set(Some(selection));
        update_all_bound_selection(self);
        let Some(list) = self.list.upgrade() else {
            return;
        };
        list.scroll_to(
            selection.focus.unit as u32,
            gtk::ListScrollFlags::NONE,
            None,
        );
        let state = Rc::downgrade(self);
        let frames = Cell::new(0);
        list.add_tick_callback(move |list, _| {
            let Some(state) = state.upgrade() else {
                return glib::ControlFlow::Break;
            };
            frames.set(frames.get() + 1);
            if state.selection.get() != Some(selection) || frames.get() > 30 {
                return glib::ControlFlow::Break;
            }
            state.reveal_focus(list, selection.focus)
        });
    }

    /// Centers the focus point once its row is bound; `Continue` waits a frame.
    fn reveal_focus(&self, list: &gtk::ListView, focus: SelectionPoint) -> glib::ControlFlow {
        let view = self
            .bound
            .borrow()
            .get(&focus.unit)
            .and_then(|row| row.view.upgrade());
        let Some(view) = view else {
            return glib::ControlFlow::Continue;
        };
        let Some(scroll) = list
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
        else {
            return glib::ControlFlow::Break;
        };
        let Some(bounds) = view.compute_bounds(&scroll) else {
            return glib::ControlFlow::Continue;
        };
        let iter = view
            .buffer()
            .iter_at_offset(focus.offset.min(view.buffer().char_count() as usize) as i32);
        let rect = view.iter_location(&iter);
        let (_, y) = view.buffer_to_window_coords(gtk::TextWindowType::Widget, rect.x(), rect.y());
        let top = f64::from(bounds.y()) + f64::from(y);
        center_when_outside(&scroll.vadjustment(), top, f64::from(rect.height()));
        glib::ControlFlow::Break
    }

    pub(super) fn set_wrapped(&self, wrapped: bool) {
        if self.wrapped.replace(wrapped) == wrapped {
            return;
        }
        for (index, bound) in self.bound.borrow().iter() {
            let Some(view) = bound.view.upgrade() else {
                continue;
            };
            match self.units.get(*index) {
                Some(PreviewUnit::Document(_)) => {
                    view.set_wrap_mode(document_wrap_mode(wrapped));
                    if wrapped {
                        view.set_width_request(-1);
                    }
                    // GTK reports the previous mode's height until the view has
                    // been allocated and revalidated in the new one.
                    view.add_tick_callback(|view, _| {
                        schedule_document_view_size(view, view.width());
                        glib::ControlFlow::Break
                    });
                }
                Some(PreviewUnit::Source(unit)) => {
                    apply_source_view_wrap(
                        &view,
                        &normalize_preview_text(unit.display_text()),
                        wrapped,
                    );
                    apply_source_spans(&view.buffer(), &unit.spans);
                }
                None => {}
            }
            if let Some(row) = bound.root.upgrade() {
                align_document_row(&row, wrapped);
                row.queue_resize();
            }
        }
    }
}

fn center_when_outside(adjustment: &gtk::Adjustment, top: f64, height: f64) {
    let outside = top < 0.0 || top + height > adjustment.page_size();
    if !outside {
        return;
    }
    let maximum = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
    adjustment.set_value(
        (adjustment.value() + top - adjustment.page_size() / 2.0)
            .clamp(adjustment.lower(), maximum),
    );
}

#[cfg(test)]
mod tests;
