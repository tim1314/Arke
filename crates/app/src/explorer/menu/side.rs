//! The submenus of the window's own menus (a drive's or a folder's in the sidebar and on Home, a
//! heading's, a bar's; `workspace/sidebar/menu.rs`): drawn and walked as the file list's menu's
//! submenus are, by the same code.
//!
//! The window's menu is a single level of its own. A submenu of it is a menu here whose first
//! level is that one ([`SideMenu::parent`], drawn there) with one row, open: the level beside it
//! is drawn, and its hover, keys, pins and nested submenus work, as under any other row. "More
//! options" holds the Windows menu of the folder clicked; the others list rows of the window's,
//! which runs the one picked ([`ExplorerEvent::SideMenu`]).

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{AnyElement, Bounds, Context, FocusHandle, Pixels, Point, SharedString, Window};
use rust_i18n::t;

use super::{ContextMenu, LevelPopup, MenuCommand, MenuEntry, item, placeholder, text_row};
use crate::assets::Icon;
use crate::explorer::{Explorer, ExplorerEvent};
use crate::settings::SettingsStore;
use crate::shell::Access;

/// The window's menu a submenu belongs to.
pub(crate) struct SideMenu {
    /// Which menu: its popup's number.
    pub(crate) serial: u64,
    /// The popup it is drawn in.
    pub(crate) parent: Rc<crate::popup::PopupState>,
    /// Where the row that opens the submenu is, in that popup.
    pub(crate) row: Rc<dyn Fn() -> Option<Bounds<Pixels>>>,
    /// What has that menu's keys: the keyboard goes back there.
    pub(crate) focus: FocusHandle,
    /// Set as the pointer comes onto a row of the submenu: a row of the window's menu it crossed
    /// on its way doesn't close it.
    pub(crate) entered: Rc<Cell<bool>>,
    /// Set when the submenu closed to go back to that menu (Left, Esc), which then stays open.
    pub(crate) back: Rc<Cell<bool>>,
}

/// A row of a submenu that the window runs.
pub(crate) struct SideRow {
    pub(crate) label: SharedString,
    pub(crate) access: Option<Access>,
    pub(crate) icon: Option<Icon>,
    /// It shows a check.
    pub(crate) checked: bool,
    /// A line goes above it: it starts another group than the row above.
    pub(crate) line_before: bool,
    /// The key or click shown on its right ("Ctrl+click" for "Open in new tab").
    pub(crate) shortcut: Option<SharedString>,
}

/// `text` for as long as Arke runs: a row's shortcut, which the menu holds as `&'static str`.
/// Each distinct text is kept once (a few, one per language at most), not once per menu.
fn kept(text: &str) -> &'static str {
    static KEPT: parking_lot::Mutex<Vec<&'static str>> = parking_lot::Mutex::new(Vec::new());
    let mut kept = KEPT.lock();
    if let Some(&have) = kept.iter().find(|&&k| k == text) {
        return have;
    }
    let new: &'static str = Box::leak(text.to_owned().into_boxed_str());
    kept.push(new);
    new
}

/// What a submenu holds.
pub(crate) enum SideRows {
    /// The Windows menu of a folder or drive.
    Windows(PathBuf),
    /// Rows the window runs.
    Own(Vec<SideRow>),
}

/// Windows' rows left out of "More options" for a folder clicked in the sidebar or on Home: the
/// ones the window's menu has (Open is a click), and the ones that act on files picked in a list
/// (Cut, Paste, Rename, Delete), which File Explorer itself runs, not the menu.
const LEFT_OUT: [MenuCommand; 11] = [
    MenuCommand::Open,
    MenuCommand::OpenInNewTab,
    MenuCommand::OpenInNewWindow,
    MenuCommand::OpenTerminal,
    MenuCommand::Cut,
    MenuCommand::Copy,
    MenuCommand::Paste,
    MenuCommand::Rename,
    MenuCommand::Delete,
    MenuCommand::CopyPath,
    MenuCommand::Properties,
];

impl Explorer {
    /// Opens the submenu of row `label` of the window's menu `side`, holding `rows`. `by_key`:
    /// opened from the keyboard, so its first row is picked and the access keys are underlined.
    /// `position` is where that menu was opened, for the windows Windows' commands open.
    pub(crate) fn open_side_menu(
        &mut self,
        side: SideMenu,
        label: SharedString,
        rows: SideRows,
        by_key: bool,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_early_menu();
        self.release_shell_menu();
        let shell = matches!(rows, SideRows::Windows(_));
        // The first level isn't drawn here: its rows only say what Windows' menu repeats.
        let (mut entries, targets, children) = match rows {
            SideRows::Windows(path) => (
                LEFT_OUT
                    .into_iter()
                    .map(|command| item("", None, command))
                    .collect(),
                vec![(path, true)],
                vec![placeholder(t!("menu.loading"))],
            ),
            SideRows::Own(rows) => {
                let children = rows.into_iter().enumerate().map(|(ix, row)| {
                    let mut entry = text_row(row.label, None, MenuCommand::Side(ix), true);
                    entry.access = row.access;
                    entry.glyph = row.icon;
                    entry.checked = row.checked;
                    entry.shortcut = row.shortcut.as_deref().map(kept);
                    MenuEntry::Item(entry)
                });
                (Vec::new(), Vec::new(), children.collect())
            }
        };
        let row = entries.len();
        entries.push(MenuEntry::Submenu {
            label,
            access: None,
            enabled: true,
            icon: None,
            glyph: None,
            children,
            shell,
            lazy: None,
            key: None,
            pin: None,
        });
        let mut menu = ContextMenu::new(position, entries, cx.focus_handle(), targets);
        menu.shell_slot = shell.then_some(row);
        menu.open = vec![row];
        menu.popups.push(LevelPopup {
            path: Vec::new(),
            state: Rc::clone(&side.parent),
        });
        menu.side = Some(side);
        // It opened under a pointer that moved there, or by a key.
        menu.pointer_moved = true;
        if by_key {
            menu.highlighted = menu.level(1).iter().position(MenuEntry::selectable);
            menu.keyboard = true;
            menu.cues.pressed();
        }
        if shell {
            self.request_shell_menu(&mut menu);
        }
        window.focus(&menu.focus, cx);
        self.show_menu(menu, window, cx);
    }

    /// Opens the window's menu of folder `path` with the Windows menu's items in it instead of
    /// under "More options", as Settings › Context menu or Shift asks for (#885, #1538): `rows`
    /// are the window's own, which it runs ([`ExplorerEvent::SideMenu`]), and the items follow,
    /// with the commands pinned from them above, as in the file list's menu. `extended`: Shift
    /// was held, so Windows' Shift-only commands come too.
    pub(crate) fn open_whole_side_menu(
        &mut self,
        rows: Vec<SideRow>,
        path: PathBuf,
        extended: bool,
        by_key: bool,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_early_menu();
        self.release_shell_menu();
        let mut entries: Vec<MenuEntry> = Vec::with_capacity(rows.len() * 2 + 2);
        let mut icons = Vec::with_capacity(rows.len());
        for (ix, row) in rows.into_iter().enumerate() {
            if row.line_before {
                entries.push(MenuEntry::Separator);
            }
            let shortcut = row.shortcut.as_deref().map(kept);
            let mut entry = text_row(row.label, shortcut, MenuCommand::Side(ix), true);
            entry.access = row.access;
            entry.checked = row.checked;
            icons.push(row.icon);
            entries.push(MenuEntry::Item(entry));
        }
        entries.push(MenuEntry::Separator);
        let slot = entries.len();
        entries.push(super::build::more_options());
        let mut menu = ContextMenu::new(position, entries, cx.focus_handle(), vec![(path, true)]);
        // The window's own icons for its rows, which `ContextMenu::new` gives by command (a
        // `Side` row has none), as the window's own menu draws them.
        for entry in &mut menu.entries {
            if let MenuEntry::Item(item) = entry
                && let MenuCommand::Side(ix) = item.command
            {
                item.glyph = icons.get(ix).copied().flatten();
            }
        }
        menu.covers = LEFT_OUT.to_vec();
        menu.by_window = true;
        menu.extended = extended;
        menu.shell_slot = Some(slot);
        let settings = &SettingsStore::global(cx).read(cx).settings;
        let rows = settings
            .more_options_rows
            .get(menu.target_kind())
            .map_or(0, |n| usize::try_from(*n).unwrap_or(0));
        let tip = !settings.pin_hint_seen;
        menu.expand(rows, tip);
        self.request_shell_menu(&mut menu);
        if let Some(request) = menu.shell_request {
            self.request_menu_parts(&mut menu, request, cx);
        }
        menu.refresh_inline();
        if by_key {
            menu.highlighted = menu.entries.iter().position(MenuEntry::selectable);
            menu.keyboard = true;
            menu.cues.pressed();
        }
        window.focus(&menu.focus, cx);
        self.show_menu(menu, window, cx);
    }

    /// The submenu of the window's menu `serial`, if it is open.
    pub(crate) fn side_menu_open(&self, serial: u64) -> bool {
        self.side_menu().is_some_and(|side| side.serial == serial)
    }

    fn side_menu(&self) -> Option<&SideMenu> {
        self.context_menu.open.as_ref()?.side.as_ref()
    }

    /// Whether an open submenu of the window's menu has the keyboard.
    pub(crate) fn side_menu_has_keys(&self, window: &Window) -> bool {
        self.side_menu().is_some()
            && self
                .context_menu
                .open
                .as_ref()
                .is_some_and(|menu| menu.focus.is_focused(window))
    }

    /// Whether the submenu opened to the left of the window's menu.
    pub(crate) fn side_menu_opens_left(&self) -> bool {
        self.side_menu().is_some()
            && self
                .context_menu
                .open
                .as_ref()
                .and_then(|menu| menu.popups.get(1))
                .is_some_and(|popup| popup.state.opens_left())
    }

    /// What an open submenu of the window's menu keeps in the window (`render_context_menu`),
    /// drawn by the window beside its menu: this pane may be under a page.
    pub(crate) fn render_side_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.side_menu()?;
        self.render_menu_keys(cx)
    }

    /// The window's menu closed its submenu (another row, or the menu itself went).
    pub(crate) fn close_side_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.side_menu().is_some() {
            self.close_menu(window, cx);
        }
    }

    /// Left or Esc in the submenu's first level: back to the window's menu, which takes the
    /// keyboard. `false` elsewhere.
    pub(super) fn leave_side_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let first_level = self
            .context_menu
            .open
            .as_ref()
            .is_some_and(|menu| menu.open.len() == 1);
        let Some(side) = self.side_menu().filter(|_| first_level) else {
            return false;
        };
        side.back.set(true);
        self.close_menu(window, cx);
        true
    }

    /// The keyboard leaves `menu`: to the window's menu for a submenu of it (unless something
    /// else took it meanwhile), else to the file list.
    pub(super) fn give_back_keys(
        &self,
        menu: &ContextMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &menu.side {
            Some(side) if menu.focus.is_focused(window) => window.focus(&side.focus, cx),
            Some(_) => {}
            None => window.focus(&self.list_focus, cx),
        }
    }

    /// Row `ix` of a submenu of the window's menu was picked: the window runs it.
    pub(super) fn run_side_row(ix: usize, cx: &mut Context<Self>) {
        cx.emit(ExplorerEvent::SideMenu(ix));
    }
}
