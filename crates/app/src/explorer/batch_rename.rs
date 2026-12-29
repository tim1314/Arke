// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! The batch rename dialog: rules (find and replace, prefix and suffix, numbering, case,
//! extension) applied to the selected items at once, with a live preview of every new name.
//!
//! Opened from the pane row's Rename buttons. The rules themselves are
//! [`arke_core::batch_rename`]'s; this module keeps the form's fields, checks the new names as
//! they are typed (clashes with the batch or with what keeps its name, empty names) and sends the
//! renames as one [`FileOp::RenameMany`], so a single undo takes them all back.
//!
//! Items of a Details view tree are renamed by their own name: the folders above them are not
//! touched, and what may clash is checked folder by folder.

use std::path::PathBuf;
use std::sync::Arc;

use arke_core::batch_rename::{BatchRename, NumberAt, Numbering, RenameCase, RenameState};
use arke_core::tree;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable as _, KeyBinding,
    SharedString, Subscription, Window, actions, anchored, deferred, div, point, prelude::*, px,
};

use super::Explorer;
use crate::components::{Button, Checkbox, Dialog, DialogButtons, DialogWidth};
use crate::shell::FileOp;
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

actions!(
    explorer,
    [
        /// Esc in the batch rename dialog: closes it.
        BatchRenameCancel
    ]
);

const CONTEXT: &str = "BatchRenameDialog";

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", BatchRenameCancel, Some(CONTEXT))]);
}

/// The most digits numbering pads to: a name can't hold more anyway.
const MAX_DIGITS: u64 = 10;

/// How many preview rows are drawn: a batch of thousands would draw them all every frame.
const PREVIEW_ROWS: usize = 100;

/// The batch rename dialog, open: its items, the rules' fields and what they make of them.
pub(crate) struct BatchRenameDialog {
    /// The folder the items are in.
    dir: PathBuf,
    /// The items renamed, by their names in the list, in display order.
    items: Vec<BatchItem>,
    /// The items that keep their names: what the new ones may not take.
    taken: Vec<Arc<str>>,
    find: Entity<TextInput>,
    replace: Entity<TextInput>,
    prefix: Entity<TextInput>,
    suffix: Entity<TextInput>,
    number_start: Entity<TextInput>,
    number_step: Entity<TextInput>,
    number_digits: Entity<TextInput>,
    extension: Entity<TextInput>,
    /// Numbering is one of the rules.
    numbering: bool,
    /// The extension field is one of the rules.
    change_extension: bool,
    case: RenameCase,
    number_at: NumberAt,
    /// What the rules make of each item, in `names`' order.
    rows: Vec<BatchRow>,
    /// The dialog's focus, which keeps Tab inside.
    scope: FocusHandle,
    /// Kept for as long as the dialog is open: each field's changes.
    _subscriptions: Vec<Subscription>,
}

/// One item the dialog renames: its name in the list and whether it is a folder.
#[derive(Clone, Debug)]
struct BatchItem {
    name: Arc<str>,
    is_dir: bool,
}

/// One item's rename in the preview.
#[derive(Clone, Debug)]
struct BatchRow {
    /// Its name in the list.
    name: Arc<str>,
    /// Its new name, as the list shows it (the tree folder, if any, joined back).
    new: String,
    state: RenameState,
}

impl BatchRenameDialog {
    /// The rules the fields make.
    fn rules(&self, cx: &App) -> BatchRename {
        let text = |input: &Entity<TextInput>| input.read(cx).text().to_owned();
        BatchRename {
            find: text(&self.find),
            replace: text(&self.replace),
            prefix: text(&self.prefix),
            suffix: text(&self.suffix),
            numbering: self.numbering.then(|| Numbering {
                start: number(&text(&self.number_start), 1),
                step: number(&text(&self.number_step), 1),
                digits: usize::try_from(number(&text(&self.number_digits), 2))
                    .unwrap_or(2)
                    .min(MAX_DIGITS as usize),
                at: self.number_at,
            }),
            case: self.case,
            extension: self.change_extension.then(|| {
                text(&self.extension)
                    .trim()
                    .trim_start_matches('.')
                    .to_owned()
            }),
        }
    }

    /// Works the rules out again over the items: what Enter would rename.
    fn refresh(&mut self, cx: &App) {
        self.rows = preview_rows(&self.rules(cx), &self.items, &self.taken);
    }

    /// Whether Rename applies anything: some item takes a new name, and none clashes or is left
    /// empty.
    fn applies(&self) -> bool {
        self.rows.iter().any(|row| row.state == RenameState::Ok)
            && !self
                .rows
                .iter()
                .any(|row| matches!(row.state, RenameState::Taken | RenameState::Empty))
    }

    /// How many items take a new name.
    fn renamed(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| row.state == RenameState::Ok)
            .count()
    }

    /// How many items can't be renamed: their name clashes or is left empty.
    fn refused(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| matches!(row.state, RenameState::Taken | RenameState::Empty))
            .count()
    }
}

/// A number typed in a field, or `default` when it isn't one (a field just cleared, say).
fn number(text: &str, default: u64) -> u64 {
    text.trim().parse().unwrap_or(default)
}

/// What `rules` make of each of `items` (renamed, in their folders), beside `taken`
/// (keeping theirs): each row with its state. Items in different folders are checked apart, and
/// a new name that is another item's old one waits: the renames run one after another.
fn preview_rows(rules: &BatchRename, items: &[BatchItem], taken: &[Arc<str>]) -> Vec<BatchRow> {
    use std::collections::HashMap;

    // The items of each folder, by their index in `items` (a Details view tree has several).
    let mut groups: HashMap<Option<&str>, Vec<usize>> = HashMap::new();
    for (ix, item) in items.iter().enumerate() {
        groups.entry(tree::parent(&item.name)).or_default().push(ix);
    }
    let mut rows: Vec<Option<BatchRow>> = vec![None; items.len()];
    for (parent, indexes) in groups {
        let leaves: Vec<(&str, bool)> = indexes
            .iter()
            .map(|&ix| (tree::leaf(&items[ix].name), items[ix].is_dir))
            .collect();
        let kept: Vec<String> = taken
            .iter()
            .filter(|name| tree::parent(name) == parent)
            .map(|name| tree::leaf(name).to_owned())
            .collect();
        // The old names in lowercase, by the item that has them: a new name that is another
        // item's old one waits, since the renames run one after another. Windows names ignore
        // case, and a map keeps this check linear (a folder can hold thousands).
        let mut olds: HashMap<String, usize> = HashMap::new();
        for (at, (leaf, _)) in leaves.iter().enumerate() {
            olds.entry(leaf.to_lowercase()).or_insert(at);
        }
        for (at, (&ix, row)) in indexes
            .iter()
            .zip(rules.preview_items(&leaves, &kept))
            .enumerate()
        {
            // Changing only the case of its own name is fine.
            let clashes = olds
                .get(&row.new.to_lowercase())
                .is_some_and(|&other| other != at);
            // A name Windows can't take (a bad character, too long) is no more usable than a
            // taken one, and the operation would fail on it.
            let state = if row.state == RenameState::Ok
                && (clashes || arke_core::path::validate_file_name(&row.new).is_err())
            {
                RenameState::Taken
            } else {
                row.state
            };
            rows[ix] = Some(BatchRow {
                name: Arc::clone(&items[ix].name),
                new: tree::join(parent, &row.new).to_string(),
                state,
            });
        }
    }
    rows.into_iter().flatten().collect()
}

impl Explorer {
    /// Opens the batch rename dialog on the selection, or on the item under the cursor when
    /// nothing is selected.
    pub(crate) fn open_batch_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.mode {
            return;
        }
        let Some(dir) = self.current_path().map(std::path::Path::to_path_buf) else {
            return;
        };
        if self.refused_in_archive(&dir, cx) {
            return;
        }
        let Some(view) = self.view() else { return };
        let mut items: Vec<BatchItem> = view
            .iter()
            .filter(|entry| self.selection.contains(&entry.name))
            .map(|entry| BatchItem {
                name: Arc::clone(&entry.name),
                is_dir: entry.is_dir_like(),
            })
            .collect();
        if items.is_empty()
            && let Some(entry) = self.cursor.and_then(|ix| view.get(ix))
        {
            items.push(BatchItem {
                name: Arc::clone(&entry.name),
                is_dir: entry.is_dir_like(),
            });
        }
        if items.is_empty() {
            return;
        }
        let taken: Vec<Arc<str>> = view
            .iter()
            .filter(|entry| !items.iter().any(|item| item.name == entry.name))
            .map(|entry| Arc::clone(&entry.name))
            .collect();
        drop(view);

        let find = batch_input(t!("batch.find_hint").into_owned(), "", cx);
        let replace = batch_input(t!("batch.replace").into_owned(), "", cx);
        let prefix = batch_input(t!("batch.prefix").into_owned(), "", cx);
        let suffix = batch_input(t!("batch.suffix").into_owned(), "", cx);
        let number_start = batch_input(t!("batch.start").into_owned(), "1", cx);
        let number_step = batch_input(t!("batch.step").into_owned(), "1", cx);
        let number_digits = batch_input(t!("batch.digits").into_owned(), "2", cx);
        let extension = batch_input(t!("batch.extension_hint").into_owned(), "", cx);
        let mut subscriptions = Vec::new();
        for input in [
            &find,
            &replace,
            &prefix,
            &suffix,
            &number_start,
            &number_step,
            &number_digits,
            &extension,
        ] {
            subscriptions.push(cx.subscribe_in(input, window, Self::batch_input_event));
        }
        let focus = find.read(cx).focus_handle(cx);
        let mut dialog = BatchRenameDialog {
            dir,
            items,
            taken,
            find,
            replace,
            prefix,
            suffix,
            number_start,
            number_step,
            number_digits,
            extension,
            numbering: false,
            change_extension: false,
            case: RenameCase::Unchanged,
            number_at: NumberAt::After,
            rows: Vec::new(),
            scope: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        dialog.refresh(cx);
        self.batch_rename = Some(dialog);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// A key in one of the dialog's fields: any change works the preview out again, Enter
    /// renames, Esc closes.
    fn batch_input_event(
        &mut self,
        _: &Entity<TextInput>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Changed => {
                if let Some(dialog) = self.batch_rename.as_mut() {
                    dialog.refresh(cx);
                }
                cx.notify();
            }
            InputEvent::Confirm => self.apply_batch_rename(window, cx),
            InputEvent::Cancel => self.close_batch_rename(window, cx),
        }
    }

    fn close_batch_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.batch_rename.take().is_some() {
            window.focus(&self.list_focus, cx);
            cx.notify();
        }
    }

    fn cancel_batch_rename(
        &mut self,
        _: &BatchRenameCancel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_batch_rename(window, cx);
    }

    /// Renames every item the rules give a free new name, as one operation with a single undo.
    fn apply_batch_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.batch_rename.as_ref().filter(|dialog| dialog.applies()) else {
            return;
        };
        let mut items: Vec<(PathBuf, String)> = Vec::new();
        let mut select: Vec<Arc<str>> = Vec::new();
        for row in dialog
            .rows
            .iter()
            .filter(|row| row.state == RenameState::Ok)
        {
            items.push((dialog.dir.join(&*row.name), tree::leaf(&row.new).to_owned()));
            select.push(Arc::from(row.new.as_str()));
        }
        let dir = dialog.dir.clone();
        self.batch_rename = None;
        window.focus(&self.list_focus, cx);
        if items.is_empty() {
            return;
        }
        // Select the new names where the old ones were (nested tree rows stay in their folder).
        self.selection.select_names(select.clone());
        let follow = super::ops::OpFollowUp::renamed_many(dir, select);
        self.run_op(FileOp::RenameMany { items }, follow, cx);
        cx.notify();
    }

    /// The dialog's panel, over this pane, while it is open.
    pub(super) fn render_batch_rename(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.batch_rename.as_ref()?;
        Some(Self::batch_rename_dialog(
            dialog,
            window,
            window.viewport_size(),
            cx,
        ))
    }

    fn batch_rename_dialog(
        dialog: &BatchRenameDialog,
        window: &Window,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let buttons = DialogButtons::new(
            Button::new("batch-cancel", t!("confirm.cancel").into_owned()).on_click(cx.listener(
                |this, _: &ClickEvent, window, cx| {
                    this.close_batch_rename(window, cx);
                },
            )),
            Button::new("batch-apply", t!("batch.apply").into_owned())
                .disabled(!dialog.applies())
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.apply_batch_rename(window, cx);
                })),
        );
        let panel = Dialog::new("batch-rename", t!("batch.title").into_owned())
            .width(DialogWidth::Form)
            .viewport(viewport)
            .focus_scope(&dialog.scope)
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &BatchRenameCancel, window, cx| {
                this.cancel_batch_rename(&BatchRenameCancel, window, cx);
            }))
            .child(Self::batch_form(dialog, window, cx))
            .child(batch_preview(dialog, cx))
            .buttons(buttons);
        deferred(anchored().position(point(px(0.), px(0.))).child(panel))
            .with_priority(2)
            .into_any_element()
    }

    /// The dialog's form: a field for each rule, every change working the preview out again.
    fn batch_form(
        dialog: &BatchRenameDialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let weak = cx.entity().downgrade();
        let numbering = batch_checkbox(
            "batch-numbering",
            t!("batch.numbering").into_owned(),
            dialog.numbering,
            |dialog, on| dialog.numbering = on,
            weak.clone(),
        );
        let extension = batch_checkbox(
            "batch-extension",
            t!("batch.change_extension").into_owned(),
            dialog.change_extension,
            |dialog, on| dialog.change_extension = on,
            weak,
        );
        div()
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .child(
                div()
                    .flex()
                    .gap(theme::s_12())
                    .child(batch_labeled(
                        t!("batch.find").into_owned(),
                        batch_field(&dialog.find, window, cx),
                    ))
                    .child(batch_labeled(
                        t!("batch.replace").into_owned(),
                        batch_field(&dialog.replace, window, cx),
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(theme::s_12())
                    .child(batch_labeled(
                        t!("batch.prefix").into_owned(),
                        batch_field(&dialog.prefix, window, cx),
                    ))
                    .child(batch_labeled(
                        t!("batch.suffix").into_owned(),
                        batch_field(&dialog.suffix, window, cx),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap(theme::s_8())
                    .child(numbering)
                    .children(
                        dialog
                            .numbering
                            .then(|| Self::batch_number_fields(dialog, window, cx)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(theme::s_8())
                    .child(
                        Button::new("batch-case", case_label(dialog.case))
                            .key_stop()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                if let Some(dialog) = this.batch_rename.as_mut() {
                                    dialog.case = next_case(dialog.case);
                                    dialog.refresh(cx);
                                }
                                cx.notify();
                            })),
                    )
                    .child(extension)
                    .children(
                        dialog
                            .change_extension
                            .then(|| batch_field(&dialog.extension, window, cx).flex_1()),
                    ),
            )
    }

    /// The numbering's fields, while it is one of the rules: where it starts, how it runs, how
    /// many digits it pads to, and whether it goes before or after the name.
    fn batch_number_fields(
        dialog: &BatchRenameDialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .flex()
            .items_end()
            .gap(theme::s_8())
            .child(batch_labeled(
                t!("batch.start").into_owned(),
                batch_field(&dialog.number_start, window, cx),
            ))
            .child(batch_labeled(
                t!("batch.step").into_owned(),
                batch_field(&dialog.number_step, window, cx),
            ))
            .child(batch_labeled(
                t!("batch.digits").into_owned(),
                batch_field(&dialog.number_digits, window, cx),
            ))
            .child(
                Button::new("batch-number-at", number_at_label(dialog.number_at))
                    .key_stop()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(dialog) = this.batch_rename.as_mut() {
                            dialog.number_at = other_at(dialog.number_at);
                            dialog.refresh(cx);
                        }
                        cx.notify();
                    })),
            )
    }
}

/// A check box of the dialog's form: turning it on or off sets `set` and works the preview out
/// again.
fn batch_checkbox(
    id: &'static str,
    text: String,
    on: bool,
    set: fn(&mut BatchRenameDialog, bool),
    this: gpui::WeakEntity<Explorer>,
) -> Checkbox {
    Checkbox::new(id, text, on)
        .key_stop()
        .on_toggle(move |on, _, cx| {
            let _ = this.update(cx, |this, cx| {
                if let Some(dialog) = this.batch_rename.as_mut() {
                    set(dialog, on);
                    dialog.refresh(cx);
                }
                cx.notify();
            });
        })
}

/// The preview list (the first [`PREVIEW_ROWS`] items) and, under it, what the rules do or why
/// they can't.
fn batch_preview(dialog: &BatchRenameDialog, cx: &App) -> gpui::Div {
    let more = dialog.rows.len().saturating_sub(PREVIEW_ROWS);
    let summary = if dialog.refused() > 0 {
        div()
            .text_color(theme::danger())
            .child(t!("batch.conflicts", count = dialog.refused()).into_owned())
    } else if dialog.renamed() > 0 {
        div()
            .text_color(theme::text_muted())
            .child(t!("batch.will_rename", count = dialog.renamed()).into_owned())
    } else if !dialog.find.read(cx).text().is_empty() {
        // The find text matches nothing: say so, rather than that the rules change nothing.
        div()
            .text_color(theme::text_muted())
            .child(t!("batch.no_match").into_owned())
    } else {
        div()
            .text_color(theme::text_muted())
            .child(t!("batch.nothing").into_owned())
    };
    div()
        .flex()
        .flex_col()
        .gap(theme::s_4())
        .child(
            div()
                .text_size(theme::fs_12())
                .text_color(theme::text_muted())
                .child(t!("batch.preview").into_owned()),
        )
        .child(
            div()
                .id("batch-preview")
                .max_h(px(220.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(theme::s_2())
                .children(dialog.rows.iter().take(PREVIEW_ROWS).map(preview_row))
                .when(more > 0, |d| {
                    d.child(
                        div()
                            .text_size(theme::fs_12())
                            .text_color(theme::text_muted())
                            .child(t!("batch.more", count = more).into_owned()),
                    )
                }),
        )
        .child(summary)
}

/// One preview row: the name now, an arrow, and the name the rules give it, in the danger color
/// when it can't be used.
fn preview_row(row: &BatchRow) -> gpui::Div {
    let color = match row.state {
        RenameState::Ok => theme::text(),
        RenameState::Unchanged => theme::text_muted(),
        RenameState::Empty | RenameState::Taken => theme::danger(),
    };
    let name = |text: &str, color| {
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis_middle()
            .text_color(color)
            .child(text.to_owned())
    };
    div()
        .flex()
        .items_center()
        .gap(theme::s_8())
        .text_size(theme::fs_12())
        .child(name(&row.name, theme::text_muted()))
        .child(
            div()
                .flex_none()
                .text_color(theme::text_subtle())
                .child("\u{2192}"),
        )
        .child(name(&row.new, color))
}

/// A field of the form in its frame, as wide as its row gives it.
fn batch_field(input: &Entity<TextInput>, window: &Window, cx: &App) -> gpui::Div {
    crate::components::field(input, window, cx).min_w_0()
}

/// A line of text naming what a field does, for the eye and for screen readers.
fn batch_label(text: SharedString) -> gpui::Div {
    div()
        .text_size(theme::fs_12())
        .text_color(theme::text_muted())
        .when(crate::a11y::active(), |d| {
            d.child(crate::a11y::label_scope(text.clone()))
        })
        .child(text)
}

/// A field with its label above it, taking its share of the row.
fn batch_labeled(label: impl Into<SharedString>, field: gpui::Div) -> gpui::Div {
    let label = label.into();
    div()
        .flex()
        .flex_col()
        .gap(theme::s_4())
        .flex_1()
        .min_w_0()
        .child(batch_label(label))
        .child(field)
        .when(crate::a11y::active(), |d| {
            d.child(crate::a11y::end_label_scope())
        })
}

/// A text field of the dialog: a Tab stop of its own.
fn batch_input(hint: String, text: &str, cx: &mut Context<Explorer>) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut input = TextInput::new(hint, cx).key_stop();
        input.set_text(text.to_owned(), cx);
        input
    })
}

const fn next_case(case: RenameCase) -> RenameCase {
    match case {
        RenameCase::Unchanged => RenameCase::Lower,
        RenameCase::Lower => RenameCase::Upper,
        RenameCase::Upper => RenameCase::Unchanged,
    }
}

fn case_label(case: RenameCase) -> String {
    match case {
        RenameCase::Unchanged => t!("batch.case_unchanged"),
        RenameCase::Lower => t!("batch.case_lower"),
        RenameCase::Upper => t!("batch.case_upper"),
    }
    .into_owned()
}

const fn other_at(at: NumberAt) -> NumberAt {
    match at {
        NumberAt::After => NumberAt::Before,
        NumberAt::Before => NumberAt::After,
    }
}

fn number_at_label(at: NumberAt) -> String {
    match at {
        NumberAt::After => t!("batch.number_after"),
        NumberAt::Before => t!("batch.number_before"),
    }
    .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name_list(list: &[&str]) -> Vec<Arc<str>> {
        list.iter().map(|name| Arc::from(*name)).collect()
    }

    fn item_list(list: &[&str]) -> Vec<BatchItem> {
        list.iter()
            .map(|name| BatchItem {
                name: Arc::from(*name),
                is_dir: false,
            })
            .collect()
    }

    /// The rules of a find and replace, the extension set to `extension`.
    fn rules(find: &str, replace: &str, extension: Option<&str>) -> BatchRename {
        BatchRename {
            find: find.to_owned(),
            replace: replace.to_owned(),
            extension: extension.map(str::to_owned),
            ..BatchRename::default()
        }
    }

    /// Items of different folders may take the same name: each folder is checked apart.
    #[test]
    fn nested_items_are_checked_folder_by_folder() {
        let items = vec![
            BatchItem {
                name: tree::join(Some("a"), "x.txt"),
                is_dir: false,
            },
            BatchItem {
                name: tree::join(Some("b"), "y.txt"),
                is_dir: false,
            },
        ];
        let rows = preview_rows(&rules("", "", Some("md")), &items, &[]);
        assert!(
            rows.iter().all(|row| row.state == RenameState::Ok),
            "{rows:?}"
        );
        assert_eq!(rows[0].new, tree::join(Some("a"), "x.md").to_string());
    }

    /// A name another item of the batch still has waits, but changing only one's case is fine.
    #[test]
    fn a_name_another_item_still_has_is_taken() {
        let items = item_list(&["a.txt", "b.txt"]);
        let rows = preview_rows(&rules("a", "b", None), &items, &[]);
        assert_eq!(rows[0].state, RenameState::Taken);
        let rows = preview_rows(
            &rules("report", "REPORT", None),
            &item_list(&["report.txt"]),
            &[],
        );
        assert_eq!(rows[0].state, RenameState::Ok);
    }

    /// A name an item that keeps its own has is taken, whatever the case.
    #[test]
    fn a_name_kept_by_another_is_taken() {
        let items = item_list(&["a.txt"]);
        let taken = name_list(&["B.TXT"]);
        let rows = preview_rows(&rules("a", "b", None), &items, &taken);
        assert_eq!(rows[0].state, RenameState::Taken);
    }

    /// Nothing left of a name is marked empty.
    #[test]
    fn an_empty_name_is_marked() {
        let rows = preview_rows(&rules("a", "", Some("")), &item_list(&["a.txt"]), &[]);
        assert_eq!(rows[0].state, RenameState::Empty);
    }

    /// A folder's name has no extension: a dot in it stays part of what find and replace
    /// matches, rather than being kept aside as an extension.
    #[test]
    fn folder_names_are_not_split_at_dots() {
        let items = vec![BatchItem {
            name: Arc::from("运维日志分析处理系统V1.0"),
            is_dir: true,
        }];
        let rows = preview_rows(&rules("*", "*-C#", None), &items, &[]);
        assert_eq!(rows[0].new, "运维日志分析处理系统V1.0-C#");
    }
}
