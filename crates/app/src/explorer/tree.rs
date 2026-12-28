// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! Inline folder tree in the Details view (setting "Expand folders in the list", off by default).
//!
//! - Folders get a chevron in the Name cell; clicking it, or → on the cursor folder, lists the
//!   folder's contents indented below it. ← collapses, or moves to the parent folder's row.
//! - Each expanded folder has its own [`DirService`]: listed off the UI thread with the tab's sort
//!   and hidden-items setting, then watched like the folder shown, so the tree stays current.
//!   F5 relists every expanded folder.
//! - The list stays one flat, virtualized list ([`arke_core::tree::flatten`], cached until the
//!   folder or an expanded listing changes). Nested rows are named by their path relative to the
//!   folder shown, so selection, rename, drag-and-drop, the context menu and the preview, which
//!   all join the folder shown with a row's name, work on them unchanged.
//! - Filtering and search show the plain list; leaving the folder or the Details view forgets the
//!   expansions.
//! - Rows appearing or disappearing never move what the user is looking at: a chevron click keeps
//!   its row where it was, and listings or changes arriving for expanded folders keep the first
//!   visible row in place ([`ScrollAnchor`]). Only keyboard moves scroll to the cursor.

use crate::a11y::A11yExt as _;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arke_core::tree::{self as core_tree, Expansion, TreeRow};
use arke_core::{
    DeltaOutcome, DirModel, DirService, Entry, Gen, IoEvent, ListOptions, Selection, service,
};
use gpui::{
    AnyElement, Context, ElementId, MouseButton, MouseDownEvent, Pixels, ScrollStrategy,
    SharedString, Window, div, point, prelude::*, px, svg,
};

use super::{AppEvent, Explorer, ToggleFlat, ToggleTree, ViewMode};
use crate::assets::Icon;
use crate::settings::{Settings, SettingsStore};
use crate::theme;

/// How deep (path separators) flat view goes. Links are skipped, so this only bounds a very
/// deep real tree.
const FLAT_MAX_DEPTH: usize = 64;
/// Folders flat view starts listing per wave, so a folder with thousands of subfolders doesn't
/// start them all at once.
const FLAT_WAVE_MAX: usize = 4_096;
/// Folders flat view watches at most. Each watched folder holds a 64 KiB change buffer and a
/// pending read, so thousands of them cost hundreds of megabytes; past this the folders are only
/// listed (F5 lists them again).
const FLAT_WATCH_MAX: usize = 512;

/// The flattened entries and their rows.
type FlatList = (Arc<Vec<Entry>>, Arc<Vec<TreeRow>>);

/// What a flat list depends on: the folder shown's listing, the expansion revision and the sort.
type FlatKey = (Gen, u64, usize, u64, arke_core::SortSpec);

/// Where an item sits in the viewport, to keep it there while rows above it come and go.
#[derive(Clone, Debug)]
pub(super) struct ScrollAnchor {
    name: Arc<str>,
    /// Its row when taken: checked first on restore, since rows above may have moved since.
    index: usize,
    /// Item top minus the list's scroll top (negative when the item is partly above the top).
    offset: Pixels,
}

/// One expanded folder.
struct Node {
    /// Tells this node's events apart from an earlier node for the same folder.
    id: u64,
    service: DirService,
    model: DirModel,
    /// The folder's row entry: its name is the path relative to the folder shown, which its
    /// children's names are built from.
    entry: Entry,
}

/// The flattened list for one state of the folder shown and the expansions.
struct FlatCache {
    key: FlatKey,
    entries: Arc<Vec<Entry>>,
    rows: Arc<Vec<TreeRow>>,
}

/// One recursive watch on flat view's folder, kept until flat view ends or goes elsewhere: it
/// reports changes anywhere below, so folders past the per-folder watch bound still update.
struct FlatWatch {
    /// The folder it watches (the folder shown when it was started).
    root: PathBuf,
    /// Ends the watch thread, which then drops the watch.
    stop: flume::Sender<()>,
}

/// Folders to expand again once the folder they were expanded in is listed: a saved workspace
/// opening (#760).
struct Restore {
    /// The folder shown they belong to.
    path: PathBuf,
    /// Their row names (paths relative to `path`), parents before what is inside them.
    names: Vec<Arc<str>>,
}

/// A tab's tree state.
// A tree has one flag per independent choice (shown, flat, its first stage, saved expansions);
// grouping them into enums would obscure what each one means.
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per independent choice"
)]
pub(super) struct Tree {
    /// The setting is on.
    enabled: bool,
    /// Flat view: every folder below is expanded as it is listed. With [`Self::expand_all`]
    /// off, only files are rows; with it on, the tree shows fully expanded.
    flat: bool,
    /// Flat view's first stage: every folder below is expanded in place (the tree fully open),
    /// folders and files nested as usual.
    expand_all: bool,
    /// Expanded folders by row name (path relative to the folder shown).
    nodes: HashMap<Arc<str>, Node>,
    /// Folders the user collapsed while every folder was expanded: expanding them all again
    /// would undo the collapse, so they stay closed until picked again.
    flat_skip: HashSet<Arc<str>>,
    next_id: u64,
    /// Bumped whenever a node or its listing changes.
    revision: u64,
    /// Bumped only when flat view's list must be put together again: the whole expansion is
    /// rebuilt per wave, not per folder expanded in the wave (each expansion would otherwise
    /// re-flatten and re-sort every file below the folder).
    flat_revision: u64,
    flat_cache: RefCell<Option<FlatCache>>,
    /// The flat list being put together in the background, with the key it is for.
    flat_build: Option<(FlatKey, gpui::Task<()>)>,
    /// The list changed while that build ran: build again once it is done.
    flat_again: bool,
    /// Folders found but not opened yet, by row name: the next waves take from here (see
    /// [`Explorer::flat_fill`]). Each expanded folder's listing adds its subfolders.
    flat_todo: VecDeque<Entry>,
    /// The folder shown's listing the queue was last filled from (its top-level folders).
    flat_seeded: Option<(Gen, u64, usize)>,
    /// Expanded folders whose listing is still on its way (kept as events arrive: checking
    /// every expansion each time would walk them all).
    incomplete: usize,
    /// The recursive watch while flat view is on (see [`FlatWatch`]).
    flat_watch: Option<FlatWatch>,
    /// Expanded folders a change was reported under: listed again at the next settle.
    relist: HashSet<Arc<str>>,
    /// Expansions still to bring back, each once its parent is listed.
    restore: Option<Restore>,
    /// How many times flat view put its list together (tests: once per wave of listings, not
    /// once per listing).
    #[cfg(test)]
    flat_settles: u64,
    /// A settle is waiting for the stream of changes to pause ([`Self::flat_settle_later`]).
    flat_settle_task: Option<gpui::Task<()>>,
}

impl Tree {
    pub(super) fn new(enabled: bool, flat: bool, expand_all: bool) -> Self {
        Self {
            enabled,
            flat,
            expand_all,
            nodes: HashMap::new(),
            flat_skip: HashSet::new(),
            next_id: 0,
            revision: 0,
            flat_revision: 0,
            flat_cache: RefCell::new(None),
            flat_build: None,
            flat_again: false,
            flat_todo: VecDeque::new(),
            flat_seeded: None,
            incomplete: 0,
            flat_watch: None,
            relist: HashSet::new(),
            restore: None,
            #[cfg(test)]
            flat_settles: 0,
            flat_settle_task: None,
        }
    }

    const fn changed(&mut self) {
        self.revision += 1;
    }

    /// Forgets the flattened list (`fresh.rs`); the next draw flattens it again.
    pub(super) fn forget_flat(&self) {
        self.flat_cache.borrow_mut().take();
    }
}

impl Explorer {
    /// Flat view (either stage) is switched on in the settings.
    pub(super) fn auto_expand_setting(&self) -> bool {
        self.tree.flat || self.tree.expand_all
    }

    /// The Details view shows the tree right now (chevrons on folders, nested rows).
    pub(crate) fn tree_active(&self) -> bool {
        (self.tree.enabled || self.auto_expand_setting())
            && self.view_mode == ViewMode::Details
            && !self.search.mode
            && !self.is_filtering()
    }

    /// Flat view shows right now: every file below the folder shown, as one list.
    pub(crate) fn flat_active(&self) -> bool {
        self.tree.flat && self.tree_active()
    }

    /// Flat view expands every folder by itself right now (either stage).
    pub(super) fn auto_expand_active(&self) -> bool {
        self.auto_expand_setting() && self.tree_active()
    }

    /// Flat view's stages: (every folder expanded in place, all folders above all files).
    pub(super) fn flat_stages(&self) -> (bool, bool) {
        (self.tree.expand_all, self.tree.flat)
    }

    /// Changes whenever a folder is expanded, collapsed or relisted.
    pub(super) const fn tree_revision(&self) -> u64 {
        self.tree.revision
    }

    /// The folders expanded, by row name, with their listings.
    pub(super) fn expanded_listings(&self) -> impl Iterator<Item = (&Arc<str>, &DirModel)> {
        self.tree
            .nodes
            .iter()
            .map(|(name, node)| (name, &node.model))
    }

    /// Whether the row named `name` is expanded.
    pub(super) fn tree_has(&self, name: &str) -> bool {
        self.tree.nodes.contains_key(name)
    }

    /// The tree is shown with at least one folder expanded.
    pub(crate) fn tree_expanding(&self) -> bool {
        self.tree_active() && !self.tree.nodes.is_empty()
    }

    /// The flattened list, when the tree is on and something is expanded (else the plain listing
    /// is the list). Cached until the listing or an expansion changes.
    pub(super) fn tree_view(&self) -> Option<Arc<Vec<Entry>>> {
        self.tree_flat().map(|(entries, _)| entries)
    }

    pub(super) fn tree_flat(&self) -> Option<FlatList> {
        if !self.tree_active() || (!self.tree.flat && self.tree.nodes.is_empty()) {
            return None;
        }
        let key = self.flat_key()?;
        {
            let cache = self.tree.flat_cache.borrow();
            if let Some(cached) = cache.as_ref() {
                if cached.key == key {
                    return Some((Arc::clone(&cached.entries), Arc::clone(&cached.rows)));
                }
                // A build is on its way: the last list shows meanwhile, as long as it is of
                // this same folder listing (a stale row of another folder would be wrong).
                let same_folder =
                    cached.key.0 == key.0 && cached.key.1 == key.1 && cached.key.2 == key.2;
                if same_folder && self.tree.flat_build.is_some() {
                    return Some((Arc::clone(&cached.entries), Arc::clone(&cached.rows)));
                }
            }
        }
        let model = self.model.as_ref()?;
        let nodes = &self.tree.nodes;
        let expansion = |name: &str| match nodes.get(name) {
            None => Expansion::Collapsed,
            Some(node) if node.model.entries.is_empty() && !node.model.complete => {
                Expansion::Loading
            }
            Some(node) => Expansion::Open(&node.model.entries),
        };
        let flat = flat_list(&model.entries, expansion, self.tree.flat, self.sort);
        let entries = Arc::new(flat.entries);
        let rows = Arc::new(flat.rows);
        *self.tree.flat_cache.borrow_mut() = Some(FlatCache {
            key,
            entries: Arc::clone(&entries),
            rows: Arc::clone(&rows),
        });
        Some((entries, rows))
    }

    /// What the flat list depends on, for its cache and the background build.
    fn flat_key(&self) -> Option<FlatKey> {
        let model = self.model.as_ref()?;
        // Flat view rebuilds its list once per wave of listings, not per folder expanded (see
        // `flat_maybe_settle`): `revision` bumps on every expansion and would make each frame
        // rebuild the list.
        let revision = if self.auto_expand_setting() {
            self.tree.flat_revision
        } else {
            self.tree.revision
        };
        Some((
            model.generation,
            model.version,
            Arc::as_ptr(&model.entries) as usize,
            revision,
            self.sort,
        ))
    }

    /// Puts the flat list together in the background: walking and sorting hundreds of thousands
    /// of rows would hold the UI thread for seconds (see [`Self::flat_maybe_settle`]). The list
    /// on screen stays until the new one is ready.
    fn flat_start_build(&mut self, cx: &mut Context<Self>) {
        if !self.auto_expand_active() {
            return;
        }
        let Some(key) = self.flat_key() else { return };
        if self
            .tree
            .flat_cache
            .borrow()
            .as_ref()
            .is_some_and(|c| c.key == key)
        {
            return;
        }
        if self.tree.flat_build.is_some() {
            self.tree.flat_again = true;
            return;
        }
        let Some(model) = self.model.as_ref() else {
            return;
        };
        let top = Arc::clone(&model.entries);
        let nodes: HashMap<Arc<str>, (Arc<Vec<Entry>>, bool)> = self
            .tree
            .nodes
            .iter()
            .map(|(name, node)| {
                (
                    Arc::clone(name),
                    (Arc::clone(&node.model.entries), node.model.complete),
                )
            })
            .collect();
        let flat = self.tree.flat;
        let sort = self.sort;
        let job = cx.background_spawn(async move {
            let expansion = |name: &str| match nodes.get(name) {
                None => Expansion::Collapsed,
                Some((entries, false)) if entries.is_empty() => Expansion::Loading,
                Some((entries, _)) => Expansion::Open(entries),
            };
            flat_list(top.as_slice(), expansion, flat, sort)
        });
        let task = cx.spawn(async move |this, cx| {
            let flat = job.await;
            let _ = this.update(cx, |this, cx| {
                this.tree.flat_build = None;
                if this.flat_key() == Some(key) {
                    *this.tree.flat_cache.borrow_mut() = Some(FlatCache {
                        key,
                        entries: Arc::new(flat.entries),
                        rows: Arc::new(flat.rows),
                    });
                }
                if std::mem::take(&mut this.tree.flat_again) {
                    this.flat_start_build(cx);
                }
                cx.notify();
            });
        });
        self.tree.flat_build = Some((key, task));
    }

    /// Depth and state of list row `ix` (all top level when nothing is expanded).
    pub(super) fn tree_row(&self, ix: usize) -> TreeRow {
        self.tree_flat()
            .and_then(|(_, rows)| rows.get(ix).copied())
            .unwrap_or_default()
    }

    /// Width of the space before the Name text taken by the chevron and the icon, for the header.
    pub(super) fn name_lead_width(&self) -> gpui::Pixels {
        if self.tree_active() && !self.flat_active() {
            theme::tree_chevron() + theme::s_4() + theme::icon()
        } else {
            theme::icon()
        }
    }

    /// Row lead in the Name cell: indent, chevron (folders) and the item's icon. Without the tree
    /// it's just the icon; flat view has no folders to expand, so it draws no chevron either.
    pub(super) fn tree_lead(
        &self,
        ix: usize,
        entry: &Entry,
        visual: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.tree_active() || self.flat_active() {
            return visual;
        }
        let row = self.tree_row(ix);
        let name = Arc::clone(&entry.name);
        let chevron = entry.is_dir_like().then(|| {
            let id = ElementId::NamedInteger(
                "tree-chevron".into(),
                u64::try_from(ix).unwrap_or_default(),
            );
            let group = SharedString::from(format!("tree-chevron-{ix}"));
            let arrow = div()
                .debug_selector(|| format!("tree-chevron {name}"))
                .size(theme::tree_chevron())
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::r_4())
                .group_hover(group.clone(), |s| s.bg(theme::wash_strong()));
            // Pressed anywhere from the row's start, or half way to the check box before it, up to
            // the icon, over the row's whole height (#2739).
            let before = if self.display.show_checkboxes {
                super::layout::col_gap() / 2.
            } else {
                super::layout::row_pad_l()
            };
            super::checks::press_room(div().id(id), before, theme::s_4())
                .group(group)
                .cursor_pointer()
                // Toggles without selecting the row or starting a drag.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        window.focus(&this.list_focus, cx);
                        this.toggle_expanded(&name, cx);
                    }),
                )
                .child(
                    arrow.child(
                        svg()
                            .path(Icon::ChevronRight.path())
                            .size(theme::icon_sm())
                            .text_color(if row.loading {
                                theme::text_disabled()
                            } else {
                                theme::text_subtle()
                            })
                            .with_transformation(gpui::Transformation::rotate(gpui::radians(
                                if row.expanded {
                                    std::f32::consts::FRAC_PI_2
                                } else {
                                    0.
                                },
                            ))),
                    ),
                )
        });
        div()
            .h_full()
            .flex()
            .flex_none()
            .items_center()
            .pl(theme::tree_indent() * f32::from(row.depth))
            .child(
                div()
                    .h_full()
                    .w(theme::tree_chevron())
                    .flex()
                    .flex_none()
                    .children(chevron),
            )
            .child(div().w(theme::s_4()).flex_none())
            .child(visual)
            .into_any_element()
    }

    /// Screen reader nesting of row `ix` in the Details tree: its level, and whether a folder is
    /// expanded. Rows of the plain list are left alone.
    pub(super) fn tree_a11y<E: gpui::StatefulInteractiveElement>(
        &self,
        ix: usize,
        entry: &Entry,
        row: E,
        cx: &Context<Self>,
    ) -> E {
        if !self.tree_active() {
            return row;
        }
        let tree_row = self.tree_row(ix);
        let row = row.aria_level(usize::from(tree_row.depth) + 1);
        if entry.is_dir_like() {
            let name = Arc::clone(&entry.name);
            row.a11y_open_close(
                tree_row.expanded,
                cx.entity().downgrade(),
                move |this, _, cx| {
                    this.toggle_expanded(&name, cx);
                },
            )
        } else {
            row
        }
    }

    // ───────────────────────── Expanding and collapsing ─────────────────────────

    /// Chevron click: expand or collapse the folder row `name` (by name: its index may have moved
    /// since the row was drawn). The row stays where it is on screen, and the cursor, which may be
    /// far away, isn't scrolled to.
    fn toggle_expanded(&mut self, name: &Arc<str>, cx: &mut Context<Self>) {
        let Some(entry) = self
            .view()
            .and_then(|v| v.iter().find(|e| e.name == *name).cloned())
        else {
            return;
        };
        let anchor = self.scroll_anchor(Some(name));
        if self.tree.nodes.contains_key(&entry.name) {
            self.collapse(&entry.name, false, cx);
        } else {
            self.expand(&entry, cx);
        }
        self.restore_scroll_anchor(anchor);
    }

    /// Expands the folder row `name` in place if it isn't already, keeping it where it is on
    /// screen. `false`: no such folder row in the tree shown.
    pub(super) fn tree_open_row(&mut self, name: &Arc<str>, cx: &mut Context<Self>) -> bool {
        if !self.tree_active() {
            return false;
        }
        let Some(entry) = self
            .view()
            .and_then(|v| v.iter().find(|e| e.name == *name).cloned())
            .filter(Entry::is_dir_like)
        else {
            return false;
        };
        if !self.tree.nodes.contains_key(name) {
            let anchor = self.scroll_anchor(Some(name));
            self.expand(&entry, cx);
            self.restore_scroll_anchor(anchor);
        }
        true
    }

    /// The listing of the expanded folder row `name`, while the tree is shown.
    pub(super) fn tree_folder(&self, name: &str) -> Option<&DirModel> {
        if !self.tree_active() {
            return None;
        }
        self.tree.nodes.get(name).map(|node| &node.model)
    }

    /// Lists `entry` (a folder row) below itself.
    fn expand(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        if !entry.is_dir_like() || self.tree.nodes.contains_key(&entry.name) {
            return;
        }
        // Picked by hand again: flat view may expand it once more (see `flat_skip`).
        self.tree.flat_skip.remove(&entry.name);
        let Some(dir) = self.current_path() else {
            return;
        };
        // Off the disk in one spelling, as `navigate` does (`Path::join` adds a backslash).
        let path = arke_core::site::canonical(dir.join(&*entry.name));
        let id = self.tree.next_id;
        self.tree.next_id += 1;
        let tx = self.events_tx.clone();
        let rel = Arc::clone(&entry.name);
        let mut service = DirService::new(
            Arc::clone(&self.services.fs),
            Arc::new(move |event| {
                let _ = tx.send(AppEvent::Tree {
                    node: id,
                    rel: Arc::clone(&rel),
                    event,
                });
            }),
        );
        if let Some(probe) = self.services.shell.net_probe() {
            service = service.with_probe(probe);
        }
        let generation = service.navigate(path.clone(), self.tree_list_options());
        let model = DirModel::new(path, generation, self.sort);
        self.tree.nodes.insert(
            Arc::clone(&entry.name),
            Node {
                id,
                service,
                model,
                entry: entry.clone(),
            },
        );
        self.tree.incomplete += 1;
        self.tree.changed();
        cx.notify();
    }

    /// Hides everything below the folder row named `name`. A selection inside moves to the folder.
    /// `follow`: a keyboard collapse, so the cursor (now on the folder) is scrolled into view.
    fn collapse(&mut self, name: &Arc<str>, follow: bool, cx: &mut Context<Self>) {
        let before = self.tree.nodes.len();
        let mut removed_incomplete = 0;
        self.tree.nodes.retain(|key, node| {
            let keep = key != name && !core_tree::is_within(key, name);
            if !keep && !node.model.complete {
                removed_incomplete += 1;
            }
            keep
        });
        self.tree.incomplete -= removed_incomplete;
        if self.tree.nodes.len() == before {
            return;
        }
        let cursor_inside = self
            .selection
            .cursor()
            .is_some_and(|c| core_tree::is_within(c, name));
        drop_within(&mut self.selection, |n| core_tree::is_within(n, name));
        if cursor_inside {
            self.selection.select_name(Arc::clone(name));
        }
        // With every folder expanded, a folded one stays folded instead of being listed again
        // by the next pass (nor are what is inside it, still queued).
        if self.auto_expand_setting() {
            self.tree.flat_skip.insert(Arc::clone(name));
            self.tree
                .flat_todo
                .retain(|e| e.name != *name && !core_tree::is_within(&e.name, name));
            self.tree.flat_revision += 1;
        }
        self.tree.changed();
        self.resolve_cursor();
        if follow && let Some(ix) = self.cursor {
            self.scroll_to_index(ix, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    /// → in the Details view: expand the cursor folder, or step into it once expanded; with
    /// several items selected, expand every selected folder. Returns whether the key was used.
    pub(super) fn tree_right(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.tree_active() || self.renaming.is_some() {
            return false;
        }
        let Some(view) = self.view() else {
            return false;
        };
        if self.selection.len() > 1 {
            let selected: Vec<Entry> = view
                .iter()
                .filter(|e| self.selection.contains(&e.name))
                .cloned()
                .collect();
            let mut used = false;
            for entry in selected {
                if !entry.is_dir_like() {
                    continue;
                }
                used = true;
                self.expand(&entry, cx);
            }
            return used;
        }
        let Some(ix) = self.cursor else { return false };
        let Some(entry) = view.get(ix).cloned() else {
            return false;
        };
        if !entry.is_dir_like() {
            return false;
        }
        if !self.tree.nodes.contains_key(&entry.name) {
            self.expand(&entry, cx);
        } else if let Some((_, rows)) = self.tree_flat()
            && let Some(child) = core_tree::first_child_row(&rows, ix)
        {
            self.select_index(child, cx);
        }
        true
    }

    /// ← in the Details view: collapse the cursor folder, or move to the folder holding the cursor
    /// item; with several items selected, collapse every selected folder. Returns whether the key
    /// was used.
    pub(super) fn tree_left(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.tree_active() || self.renaming.is_some() {
            return false;
        }
        let Some(view) = self.view() else {
            return false;
        };
        if self.selection.len() > 1 {
            let selected: Vec<Entry> = view
                .iter()
                .filter(|e| self.selection.contains(&e.name))
                .cloned()
                .collect();
            let mut used = false;
            for entry in selected {
                if !entry.is_dir_like() {
                    continue;
                }
                used = true;
                if self.tree.nodes.contains_key(&entry.name) {
                    self.collapse(&entry.name, false, cx);
                }
            }
            return used;
        }
        let Some(ix) = self.cursor else { return false };
        let Some(entry) = view.get(ix).cloned() else {
            return false;
        };
        if self.tree.nodes.contains_key(&entry.name) {
            self.collapse(&entry.name, true, cx);
        } else if let Some((_, rows)) = self.tree_flat()
            && let Some(parent) = core_tree::parent_row(&rows, ix)
        {
            self.select_index(parent, cx);
        }
        true
    }

    /// Turns the setting on or off for every tab.
    pub(super) fn toggle_tree(&mut self, _: &ToggleTree, _: &mut Window, cx: &mut Context<Self>) {
        let on = !self.tree.enabled;
        SettingsStore::global(cx).update(cx, |s, cx| s.update(|st| st.details_tree = on, cx));
    }

    /// Cycles flat view for every tab: off → every folder expanded in place → all folders above
    /// all files → off.
    #[expect(
        clippy::unused_self,
        reason = "the signature is the event listener's, which passes the Explorer"
    )]
    pub(super) fn toggle_flat(&mut self, _: &ToggleFlat, _: &mut Window, cx: &mut Context<Self>) {
        Self::flat_cycle(cx);
    }

    /// Cycles flat view, as the view switcher's flat segment does.
    pub(super) fn flat_cycle(cx: &mut Context<Self>) {
        SettingsStore::global(cx).update(cx, |s, cx| s.update(Settings::cycle_flat_view, cx));
    }

    /// The setting changed.
    pub(super) fn tree_setting(&mut self, enabled: bool) {
        if self.tree.enabled != enabled {
            self.tree.enabled = enabled;
            // Flat view keeps the expansions going while it is on.
            if !enabled && !self.auto_expand_setting() {
                self.tree_clear();
            }
        }
    }

    /// Forgets every expansion (another folder, another view, setting off).
    pub(super) fn tree_clear(&mut self) {
        self.tree.flat_revision += 1;
        self.tree.flat_skip.clear();
        self.tree.flat_todo.clear();
        self.tree.flat_seeded = None;
        if self.tree.nodes.is_empty() {
            return;
        }
        self.tree.nodes.clear();
        self.tree.incomplete = 0;
        self.tree.changed();
        drop_within(&mut self.selection, |n| core_tree::parent(n).is_some());
    }

    // ───────────────────────── Flat view ─────────────────────────

    /// Whether the expansions must be checked against their parents' listings: outside flat
    /// view only (flat view drops an expansion when its own folder reports the item gone).
    pub(super) fn prune_due(&self) -> bool {
        !self.auto_expand_setting()
    }

    /// The setting changed; `flat` and `expand_all` are its two stages.
    pub(super) fn tree_flat_setting(
        &mut self,
        flat: bool,
        expand_all: bool,
        cx: &mut Context<Self>,
    ) {
        if (self.tree.flat, self.tree.expand_all) == (flat, expand_all) {
            return;
        }
        self.tree.flat = flat;
        self.tree.expand_all = expand_all;
        self.tree.flat_revision += 1;
        if !flat {
            // The flat list hides folders, so a folded one could not be told apart there; the
            // tree-expanded stage starts with every folder open.
            self.tree.flat_skip.clear();
        }
        if self.auto_expand_setting() {
            self.flat_fill(cx);
        } else {
            // The folders flat view expanded were not the user's choice.
            self.flat_watch_stop();
            self.tree_clear();
        }
        cx.notify();
    }

    /// Flat view expands every folder below the folder shown, one wave at a time: a batch of
    /// folders, then (once their listings are all in, [`Self::flat_maybe_settle`]) the next.
    /// Links are left alone (a junction can lead back).
    pub(super) fn flat_fill(&mut self, cx: &mut Context<Self>) {
        if !self.auto_expand_active() {
            return;
        }
        self.flat_watch_start(cx);
        // The folders of the last batch are still being listed: their children may add more,
        // and putting the list together now would only be redone.
        if self.tree.incomplete > 0 {
            return;
        }
        self.flat_top_up();
        // The next wave takes everything found (up to a bound): each expansion is cheap, and
        // every wave ends with the whole list rebuilt, so many small waves cost far more than
        // a few big ones (a home folder took minutes at 64 folders a wave).
        for _ in 0..FLAT_WAVE_MAX {
            let Some(entry) = self.tree.flat_todo.pop_front() else {
                break;
            };
            if self.tree.nodes.contains_key(&entry.name)
                || self.tree.flat_skip.contains(&entry.name)
                || core_tree::depth_of(&entry.name) >= FLAT_MAX_DEPTH
            {
                continue;
            }
            self.expand(&entry, cx);
        }
    }

    /// Queues the folders of the folder shown, when its listing changed since last time: the
    /// queue then carries each folder's subfolders as their listings come in.
    fn flat_top_up(&mut self) {
        let Some(model) = self.model.as_ref() else {
            return;
        };
        let key = (
            model.generation,
            model.version,
            Arc::as_ptr(&model.entries) as usize,
        );
        if self.tree.flat_seeded == Some(key) {
            return;
        }
        self.tree.flat_seeded = Some(key);
        for entry in model.entries.iter() {
            if entry.is_dir_like() && !entry.is_link() {
                self.tree.flat_todo.push_back(entry.clone());
            }
        }
    }

    /// Queues the subfolders of the expanded folder `rel` (its listing just came in, complete
    /// or changed).
    fn flat_queue_children(&mut self, rel: &Arc<str>) {
        let Some(node) = self.tree.nodes.get(rel) else {
            return;
        };
        for entry in node.model.entries.iter() {
            if entry.is_dir_like() && !entry.is_link() {
                self.tree
                    .flat_todo
                    .push_back(core_tree::nested(&node.entry, entry));
            }
        }
    }

    /// Starts the recursive watch on the folder shown (once), or moves it when the tab goes
    /// elsewhere: one watch below covers every expanded folder, past the per-folder bound too.
    fn flat_watch_start(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        if self
            .tree
            .flat_watch
            .as_ref()
            .is_some_and(|w| w.root == root)
        {
            return;
        }
        self.flat_watch_stop();
        let (stop, stopped) = flume::bounded::<()>(1);
        let tx = self.events_tx.clone();
        let fs = Arc::clone(&self.services.fs);
        let watched = root.clone();
        super::spawn_thread("flat-watch", move || {
            // Opening a watch can block on a network path: not on the UI thread.
            let opened = fs.watch_tree(
                &watched,
                Box::new(move |event| {
                    let _ = tx.send(AppEvent::FlatChanged(event));
                }),
            );
            if opened.is_ok() {
                // Keep the watch (and this thread) until flat view ends or goes elsewhere.
                let _ = stopped.recv();
            }
        });
        self.tree.flat_watch = Some(FlatWatch { root, stop });
        cx.notify();
    }

    /// Ends the recursive watch (flat view off, or the tab elsewhere).
    fn flat_watch_stop(&mut self) {
        // Ends the watch thread's wait; it then drops the watch.
        if let Some(watch) = self.tree.flat_watch.take() {
            let _ = watch.stop.send(());
        }
        self.tree.relist.clear();
    }

    /// A change anywhere below the folder shown, from the recursive watch: the folder holding
    /// it is listed again at the next settle (a change in the folder shown itself is the plain
    /// listing's, watched as always).
    pub(super) fn handle_flat_changed(
        &mut self,
        event: arke_core::fs::WatchEvent,
        cx: &mut Context<Self>,
    ) {
        use arke_core::fs::WatchEvent;
        if !self.auto_expand_active() {
            return;
        }
        let Some(root) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        match event {
            WatchEvent::Rescan => {
                // Too many changes for the buffer: list every expanded folder again.
                self.tree.relist.extend(self.tree.nodes.keys().cloned());
            }
            WatchEvent::Changed(paths) => {
                for path in paths {
                    let Ok(rel) = path.strip_prefix(&root) else {
                        continue;
                    };
                    // The nearest expanded folder on the way up holds the change.
                    let mut dir = rel.parent();
                    while let Some(d) = dir {
                        let name = d.to_string_lossy();
                        if let Some((name, _)) = self.tree.nodes.get_key_value(name.as_ref()) {
                            self.tree.relist.insert(Arc::clone(name));
                            break;
                        }
                        dir = d.parent();
                    }
                }
            }
            // Part of the tree is no longer watched: nothing is known to have changed, and
            // relisting doesn't watch it again, so there is nothing to do here.
            WatchEvent::Partial => {}
        }
        if !self.tree.relist.is_empty() {
            self.flat_settle_later(cx);
        }
    }

    /// Lists the folders a change was reported under again (their old contents stay until the
    /// new listing arrives).
    fn flat_relist_dirty(&mut self) {
        if self.tree.relist.is_empty() {
            return;
        }
        let opts = self.tree_list_options();
        for name in std::mem::take(&mut self.tree.relist) {
            if let Some(node) = self.tree.nodes.get_mut(&name) {
                node.model.generation = node.service.navigate(node.model.path.clone(), opts);
            }
        }
    }

    /// After a listing of a folder flat view opened: once every expanded folder is listed,
    /// puts the list together, checks the expansions and looks for the next wave. Doing this
    /// for each of thousands of listings would hold the UI thread for minutes (each pass
    /// walks every expanded folder and re-sorts the whole list).
    fn flat_maybe_settle(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        assert_eq!(
            self.tree.incomplete,
            self.tree
                .nodes
                .values()
                .filter(|n| !n.model.complete)
                .count(),
            "folders still listing are counted"
        );
        if !self.auto_expand_active() || self.tree.incomplete > 0 {
            return;
        }
        #[cfg(test)]
        {
            self.tree.flat_settles += 1;
        }
        // The scroll anchor needs the rows as they are now, so the list is invalidated after it.
        let anchor = self.scroll_anchor(None);
        self.tree.flat_revision += 1;
        // A listing requested before the sort last changed arrives in the old order.
        self.tree_resort();
        self.tree.changed();
        self.after_content_change(cx);
        self.restore_scroll_anchor(anchor);
        // The list itself is put together off the UI thread, once per wave.
        self.flat_start_build(cx);
    }

    /// Like [`Self::flat_maybe_settle`], but waits for a stream of changes to pause first: a
    /// busy folder reports changes faster than the list can be put together, and rebuilding it
    /// for each would keep the UI thread busy forever.
    fn flat_settle_later(&mut self, cx: &mut Context<Self>) {
        const PAUSE: std::time::Duration = std::time::Duration::from_millis(500);
        if self.tree.flat_settle_task.is_some() {
            return;
        }
        self.tree.flat_settle_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                this.tree.flat_settle_task = None;
                this.flat_relist_dirty();
                this.flat_maybe_settle(cx);
            });
        }));
    }

    // ───────────────────────── Saved workspaces (#760) ─────────────────────────

    /// The folders expanded in the Details list, by row name (`sub\deeper`), parents first: what
    /// a saved workspace keeps of this pane. Those still waiting to come back count too, so a
    /// workspace updated right after it opened keeps them.
    pub(crate) fn expanded_folders(&self) -> Vec<String> {
        // Flat view expands everything by itself: none of it is the user's to bring back.
        if self.auto_expand_setting() {
            return Vec::new();
        }
        let mut names: Vec<String> = self.tree.nodes.keys().map(ToString::to_string).collect();
        if let Some(restore) = &self.tree.restore
            && self
                .display_path()
                .is_some_and(|p| super::same_folder(p, &restore.path))
        {
            names.extend(restore.names.iter().map(ToString::to_string));
        }
        names.sort_by(|a, b| by_depth(a, b));
        names.dedup();
        names
    }

    /// Expands the folders `names` (row names, as [`Self::expanded_folders`] gives them) once
    /// `path` is listed in this pane, each as soon as the folder holding it is: a saved workspace
    /// opening (#760). Forgotten when the pane goes elsewhere first, when the tree isn't shown
    /// there, and for a folder that is no longer there.
    pub(crate) fn restore_expanded(&mut self, path: PathBuf, names: &[String]) {
        let mut names: Vec<Arc<str>> = names
            .iter()
            .filter(|n| !n.is_empty())
            .map(|n| Arc::from(n.as_str()))
            .collect();
        names.sort_by(|a, b| by_depth(a, b));
        names.dedup();
        self.tree.restore = (!names.is_empty()).then_some(Restore { path, names });
    }

    /// Expands what [`Self::restore_expanded`] asked for whose folder is listed by now. Runs
    /// whenever the listing or an expanded folder's listing changes; only looks at the listing
    /// while something is still to come back.
    pub(super) fn tree_apply_restore(&mut self, cx: &mut Context<Self>) {
        let Some(restore) = self.tree.restore.take() else {
            return;
        };
        let here = self
            .display_path()
            .is_some_and(|p| super::same_folder(p, &restore.path));
        if !here || self.failed.is_some() {
            // Gone somewhere else, or the folder can't be listed: nothing to come back to.
            if self.display_path().is_none() {
                self.tree.restore = Some(restore);
            }
            return;
        }
        // Wait for the folder's whole listing, and for a navigation still on its way.
        if self.pending.is_some() || !self.model.as_ref().is_some_and(|m| m.complete) {
            self.tree.restore = Some(restore);
            return;
        }
        if !self.tree_active() {
            return;
        }
        let Restore { path, names } = restore;
        let wanted: HashSet<&str> = names.iter().map(|n| &**n).collect();
        let found: HashMap<Arc<str>, Entry> = self
            .view()
            .iter()
            .flat_map(|view| view.iter())
            .filter(|e| e.is_dir_like() && wanted.contains(&*e.name))
            .map(|e| (Arc::clone(&e.name), e.clone()))
            .collect();
        let mut waiting: Vec<Arc<str>> = Vec::new();
        // Parents come first, so a folder expanded here is a node by the time its own folders
        // are looked at: they wait for its listing.
        for name in &names {
            if self.tree.nodes.contains_key(name) {
                continue;
            }
            if let Some(entry) = found.get(name) {
                self.expand(entry, cx);
                continue;
            }
            let parent_listing = core_tree::parent(name).is_some_and(|parent| {
                self.tree.nodes.get(parent).map_or_else(
                    || waiting.iter().any(|w| &**w == parent),
                    |node| !node.model.complete,
                )
            });
            if parent_listing {
                waiting.push(Arc::clone(name));
            }
        }
        if !waiting.is_empty() {
            self.tree.restore = Some(Restore {
                path,
                names: waiting,
            });
        }
    }

    // ───────────────────────── Listings ─────────────────────────

    /// How expanded folders and the column view's parent column are listed: the tab's sort and
    /// hidden-items setting, watched. A folder shortcut shows what it holds: only opening it goes
    /// to its target.
    pub(super) fn tree_list_options(&self) -> ListOptions {
        ListOptions {
            sort: self.sort,
            show_hidden: self.display.show_hidden,
            // Flat view can expand thousands of folders; past a point they are listed without a
            // watch instead of each holding a change buffer (see `FLAT_WATCH_MAX`).
            watch: !self.auto_expand_setting() || self.tree.nodes.len() < FLAT_WATCH_MAX,
            follow_shortcut: false,
        }
    }

    /// F5 or hidden items toggled: list every expanded folder again (the old contents stay on
    /// screen until the new ones arrive).
    pub(super) fn tree_relist(&mut self) {
        let opts = self.tree_list_options();
        for node in self.tree.nodes.values_mut() {
            node.model.generation = node.service.navigate(node.model.path.clone(), opts);
        }
    }

    /// The sort changed: expanded folders follow.
    pub(super) fn tree_resort(&mut self) {
        let spec = self.sort;
        let opts = self.tree_list_options();
        let mut changed = false;
        for node in self.tree.nodes.values_mut() {
            if node.model.sorted_by == spec {
                continue;
            }
            if let Some(sorted) = service::resort_at_once(&node.model.entries, spec) {
                node.model.replace_sorted(Arc::new(sorted), spec);
                changed = true;
            } else {
                node.model.generation = node.service.navigate(node.model.path.clone(), opts);
            }
        }
        if changed {
            self.tree.changed();
        }
    }

    /// A listing, change or failure for the expanded folder `rel`.
    #[expect(
        clippy::too_many_lines,
        reason = "one branch per kind of listing event, kept together"
    )]
    pub(super) fn handle_tree_io(
        &mut self,
        node_id: u64,
        rel: &Arc<str>,
        event: IoEvent,
        cx: &mut Context<Self>,
    ) {
        let opts = self.tree_list_options();
        if self.tree.nodes.get(rel).is_none_or(|n| n.id != node_id) {
            return;
        }
        // Rows of this folder come and go below its own row, possibly above what's on screen.
        let anchor = self.scroll_anchor(None);
        let Some(node) = self.tree.nodes.get_mut(rel) else {
            return;
        };
        let current = node.service.current_gen();
        let mut removed_children: Vec<Arc<str>> = Vec::new();
        // A change (not a first listing): put the list together once they pause.
        let mut changed = false;
        // The folder's listing came in (or changed): its subfolders join the next wave.
        let mut queue_children = false;
        // How the number of folders still listing changes with this event.
        let mut incomplete_delta: i64 = 0;
        let relist = match event {
            IoEvent::Listing {
                generation,
                entries,
                sorted_by,
                complete,
                ..
            } if generation == current => {
                let was = node.model.complete;
                let outcome = node.model.set_snapshot(entries, sorted_by, complete);
                incomplete_delta = i64::from(was) - i64::from(node.model.complete);
                queue_children = complete;
                outcome == DeltaOutcome::NeedsRescan
            }
            IoEvent::Delta { generation, delta } if generation == current => {
                changed = true;
                queue_children = true;
                removed_children = delta
                    .removed
                    .iter()
                    .map(|name| core_tree::join(Some(rel), name))
                    .collect();
                self.selection.remove_names(&removed_children);
                node.model.apply_delta(delta) == DeltaOutcome::NeedsRescan
            }
            IoEvent::NeedsRescan { generation } if generation == current => true,
            IoEvent::ListFailed {
                generation,
                path,
                error,
                ..
            } if generation == current => {
                if self.auto_expand_setting() {
                    // Flat view tries every folder: one that can't be listed is left out of
                    // the list, not closed with an error (its parent still holds it, and the
                    // next pass would only reopen it).
                    if let Some(node) = self.tree.nodes.get_mut(rel)
                        && !node.model.complete
                    {
                        node.model
                            .set_snapshot(Arc::new(Vec::new()), self.sort, true);
                        self.tree.incomplete -= 1;
                    }
                    self.flat_maybe_settle(cx);
                    return;
                }
                // Can't be listed (access denied, gone): fold it back up and say why.
                let name = Arc::clone(rel);
                self.error = Some(
                    t!(
                        "error.open_failed",
                        name = super::short_path(&path),
                        error = error
                    )
                    .into_owned(),
                );
                self.collapse(&name, false, cx);
                self.restore_scroll_anchor(anchor);
                return;
            }
            IoEvent::IsFile { generation, .. } | IoEvent::FolderShortcut { generation, .. }
                if generation == current && self.auto_expand_setting() =>
            {
                // Nothing to list below it: flat view takes it as an empty folder instead of
                // waiting for a listing that never comes.
                let sort = self.sort;
                if let Some(node) = self.tree.nodes.get_mut(rel)
                    && !node.model.complete
                {
                    node.model.set_snapshot(Arc::new(Vec::new()), sort, true);
                    self.tree.incomplete -= 1;
                }
                self.flat_maybe_settle(cx);
                return;
            }
            // Stale: an earlier listing of this folder.
            _ => return,
        };
        let incomplete = i64::try_from(self.tree.incomplete)
            .unwrap_or(i64::MAX)
            .saturating_add(incomplete_delta);
        self.tree.incomplete = usize::try_from(incomplete.max(0)).unwrap_or(usize::MAX);
        if !removed_children.is_empty() {
            self.drop_expansions(&removed_children);
        }
        if queue_children {
            self.flat_queue_children(rel);
        }
        if relist && let Some(node) = self.tree.nodes.get_mut(rel) {
            node.model.generation = node.service.navigate(node.model.path.clone(), opts);
        }
        if self.auto_expand_setting() {
            // Putting the list together waits for the whole wave of listings (see
            // `flat_maybe_settle`); a stream of changes in one folder waits for it to pause.
            if changed {
                self.flat_settle_later(cx);
            } else {
                self.flat_maybe_settle(cx);
            }
            return;
        }
        // A listing requested before the sort last changed arrives in the old order.
        self.tree_resort();
        self.tree.changed();
        self.after_content_change(cx);
        self.restore_scroll_anchor(anchor);
    }

    // ───────────────────────── Keeping rows in place ─────────────────────────

    /// Where `name` (or, with `None`, the first item at the top of the list) is on screen. Only
    /// for the Details list with the tree on: the grid lays items out differently.
    pub(super) fn scroll_anchor(&self, name: Option<&Arc<str>>) -> Option<ScrollAnchor> {
        // The plain list keeps its usual behavior; only nested rows shift what's on screen.
        if !self.tree_active() || (name.is_none() && !self.tree_expanding()) {
            return None;
        }
        let view = self.view()?;
        let row_h = self.laid_out_row_height();
        if row_h <= px(0.) {
            return None;
        }
        let top = -self.scroll.0.borrow().base_handle.offset().y;
        let ix = if let Some(name) = name {
            view.iter().position(|e| e.name == *name)?
        } else {
            // A header row (grouping) has no item: take the next item below it.
            let first = (top / row_h).floor().max(0.);
            // Not negative, and a row count.
            let first = first as usize;
            (first..first + 4).find_map(|row| self.item_at_row(row))?
        };
        let entry = view.get(ix)?;
        let item_top = row_h * self.display_row(ix) as f32;
        Some(ScrollAnchor {
            name: Arc::clone(&entry.name),
            index: ix,
            offset: item_top - top,
        })
    }

    /// Scrolls so the anchored item is back where [`Self::scroll_anchor`] saw it. If it's gone,
    /// the list stays at the same scroll position.
    pub(super) fn restore_scroll_anchor(&self, anchor: Option<ScrollAnchor>) {
        let Some(anchor) = anchor else { return };
        if !self.tree_active() {
            return;
        }
        let Some(view) = self.view() else { return };
        // Rows above it may have come and gone since: its old row first, else a search.
        let ix = view
            .get(anchor.index)
            .filter(|e| e.name == anchor.name)
            .map_or_else(
                || view.iter().position(|e| e.name == anchor.name),
                |_| Some(anchor.index),
            );
        let Some(ix) = ix else { return };
        let item_top = self.laid_out_row_height() * self.display_row(ix) as f32;
        let top = (item_top - anchor.offset).max(px(0.));
        let state = self.scroll.0.borrow();
        let x = state.base_handle.offset().x;
        // The list clamps it to the end of the content when it paints.
        state.base_handle.set_offset(point(x, -top));
    }

    /// Drops expansions whose folder is gone from its parent's listing (deleted, renamed, now
    /// hidden), and everything below them.
    pub(super) fn tree_prune(&mut self) {
        let Some(model) = self.model.as_ref().filter(|m| m.complete) else {
            return;
        };
        if self.tree.nodes.is_empty() {
            return;
        }
        let mut keys: Vec<Arc<str>> = self.tree.nodes.keys().cloned().collect();
        keys.sort_by_key(|k| core_tree::depth_of(k));
        let mut gone: HashSet<Arc<str>> = HashSet::new();
        for key in keys {
            let parent = core_tree::parent(&key);
            let listing: Option<&[Entry]> = match parent {
                None => Some(&model.entries),
                Some(p) if gone.contains(p) => None,
                Some(p) => match self.tree.nodes.get(p) {
                    // Parent still listing: can't tell yet.
                    Some(n) if !n.model.complete => continue,
                    Some(n) => Some(&n.model.entries),
                    None => None,
                },
            };
            let leaf = core_tree::leaf(&key);
            let present = listing
                .is_some_and(|list| list.iter().any(|e| e.is_dir_like() && &*e.name == leaf));
            if !present {
                gone.insert(key);
            }
        }
        if gone.is_empty() {
            return;
        }
        let mut removed_incomplete = 0;
        self.tree.nodes.retain(|k, node| {
            let keep = !gone.contains(k);
            if !keep && !node.model.complete {
                removed_incomplete += 1;
            }
            keep
        });
        self.tree.incomplete -= removed_incomplete;
        self.tree
            .flat_skip
            .retain(|k| !gone.iter().any(|g| k == g || core_tree::is_within(k, g)));
        drop_within(&mut self.selection, |n| {
            gone.iter().any(|g| core_tree::is_within(n, g))
        });
        self.tree.changed();
    }

    /// Drops the expansions of items a folder no longer holds (deleted, renamed away) and
    /// everything below them: checking the whole expansion instead walks every folder against
    /// its parent's listing.
    fn drop_expansions(&mut self, gone: &[Arc<str>]) {
        let is_gone = |k: &Arc<str>| gone.iter().any(|g| k == g || core_tree::is_within(k, g));
        let before = (self.tree.nodes.len(), self.tree.flat_skip.len());
        let mut removed_incomplete = 0;
        self.tree.nodes.retain(|k, node| {
            let keep = !is_gone(k);
            if !keep && !node.model.complete {
                removed_incomplete += 1;
            }
            keep
        });
        self.tree.incomplete -= removed_incomplete;
        self.tree.flat_skip.retain(|k| !is_gone(k));
        self.tree.flat_todo.retain(|e| !is_gone(&e.name));
        drop_within(&mut self.selection, |n| {
            gone.iter().any(|g| core_tree::is_within(n, g))
        });
        if before != (self.tree.nodes.len(), self.tree.flat_skip.len()) {
            self.tree.changed();
            self.tree.flat_revision += 1;
        }
    }

    /// Full path of the expanded folder row `name` (tests).
    #[cfg(test)]
    pub(crate) fn tree_expanded(&self) -> Vec<String> {
        let mut v: Vec<String> = self.tree.nodes.keys().map(ToString::to_string).collect();
        v.sort();
        v
    }

    /// Where a drop on the row `ix` goes, and whether that row is drawn as the target (tests).
    #[cfg(test)]
    pub(crate) fn drop_dir_for_test(&self, ix: usize) -> Option<(std::path::PathBuf, bool)> {
        self.drop_dir(ix)
    }

    /// Whether `dir` is the folder an expanded row lists (tests).
    #[cfg(test)]
    pub(crate) fn tree_lists(&self, dir: &std::path::Path) -> bool {
        self.tree.nodes.values().any(|n| n.model.path == dir)
    }

    /// How many times flat view put its list together (tests).
    #[cfg(test)]
    pub(crate) fn flat_settles_for_test(&self) -> u64 {
        self.tree.flat_settles
    }
}

/// The flat list for `top` and the expansions: flat view keeps folders above files.
fn flat_list<'a>(
    top: &[Entry],
    expansion: impl Fn(&str) -> Expansion<'a>,
    flat: bool,
    sort: arke_core::SortSpec,
) -> core_tree::Flat {
    if !flat {
        return core_tree::flatten(top, expansion);
    }
    if sort.is_name_ascending() {
        // Already in name order, folders above files: sorting hundreds of thousands of rows
        // again per wave is what froze the UI on big trees.
        return core_tree::flatten_flat_by_name(top, expansion);
    }
    if sort.is_name_descending() {
        // The name order reversed, each block: folders above files, longest name first.
        let mut flat = core_tree::flatten_flat_by_name(top, expansion);
        let split = flat.entries.partition_point(Entry::is_dir_like);
        flat.entries[..split].reverse();
        flat.entries[split..].reverse();
        return flat;
    }
    let flat = core_tree::flatten_flat(top, expansion);
    // Folders above files, each block in the tab's order: the sort spec may put files first
    // (or mix them), but flat view keeps its own lay-out.
    let split = flat.entries.partition_point(Entry::is_dir_like);
    let (folders, files) = flat.entries.split_at(split);
    let mut entries = service::resort(folders, sort);
    entries.extend(service::resort(files, sort));
    core_tree::Flat {
        entries,
        rows: flat.rows,
    }
}

/// Row names in the order they can be expanded: a folder before the folders inside it.
fn by_depth(a: &str, b: &str) -> std::cmp::Ordering {
    core_tree::depth_of(a)
        .cmp(&core_tree::depth_of(b))
        .then_with(|| a.cmp(b))
}

/// Removes selected names matching `inside` (the cursor stays; it resolves to nothing if hidden).
fn drop_within(selection: &mut Selection, inside: impl Fn(&str) -> bool) {
    let names: Vec<Arc<str>> = selection.names().filter(|n| inside(n)).cloned().collect();
    if !names.is_empty() {
        selection.remove_names(&names);
    }
}
