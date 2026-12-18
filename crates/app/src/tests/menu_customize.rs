//! GPUI tests for the context menu as customized in Settings › Context menu: the shorter New
//! entries (#190), the layout arranged on the menu order's page (#263, #1431, #823) and whole
//! Windows submenus pinned to the main menu (#88).

use gpui::{Bounds, Modifiers, MouseButton, Pixels, point, px, size};

use super::*;
use crate::settings::{Settings, SettingsStore};
use crate::shell::ShellMenuEntry;

fn change(cx: &mut VisualTestContext, f: impl FnOnce(&mut Settings) + 'static) {
    cx.update(|_, cx| SettingsStore::global(cx).update(cx, |s, cx| s.update(f, cx)));
    cx.run_until_parked();
}

fn refresh(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

/// Where the element with debug selector `selector` was drawn.
fn drawn(cx: &mut VisualTestContext, selector: &str) -> Bounds<Pixels> {
    let selector: &'static str = selector.to_owned().leak();
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} drawn"))
}

/// Drags the element drawn at `from` to the middle of `to`, as the mouse does.
fn drag(cx: &mut VisualTestContext, from: Bounds<Pixels>, to: Bounds<Pixels>) {
    cx.simulate_mouse_down(from.center(), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        from.center() + point(px(8.), px(-2.)),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    refresh(cx);
    cx.simulate_mouse_move(to.center(), Some(MouseButton::Left), Modifiers::none());
    refresh(cx);
    cx.simulate_mouse_up(to.center(), MouseButton::Left, Modifiers::none());
    refresh(cx);
}

/// Where entry `key` is in the layout `s` has: what decides where its rows are drawn.
fn place_of(s: &Settings, key: &str) -> usize {
    crate::menu_layout::resolve(&s.menu_layout, &s.menu_pinned)
        .iter()
        .position(|t| t.key() == Some(key))
        .unwrap_or_else(|| panic!("{key} in the layout"))
}

/// The built-in layout with entry `key` moved to the top, into Open's group, as stored.
fn layout_first(key: &str) -> Vec<String> {
    let mut layout: Vec<String> = crate::menu_layout::DEFAULT
        .iter()
        .copied()
        .filter(|t| *t != key)
        .map(ToString::to_string)
        .collect();
    let open = layout.iter().position(|t| t == "open").unwrap();
    layout.insert(open, key.to_owned());
    layout
}

/// Highlights the row labelled `label` in the level the keys move in, as the keyboard does.
fn highlight(cx: &mut VisualTestContext, label: &str) {
    super::popup_menus::highlight_row(cx, label);
}

fn labels_at(view: &Entity<Explorer>, cx: &mut VisualTestContext, level: usize) -> Vec<String> {
    view.update(cx, |v, _| {
        v.context_menu
            .open
            .as_ref()
            .map_or_else(Vec::new, |m| m.labels_at(level))
    })
}

/// A folder's menu has "New file…" and "New folder…" in "New", reached with the keyboard too,
/// and New folder as a button in the icon row; a file's menu has neither. "Move to new folder"
/// can be turned off (#190).
#[gpui::test]
fn the_new_entries_are_grouped_and_move_to_new_folder_can_be_hidden(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\m", vec![dir("docs"), file("a.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\m");
    wait_until(cx, &view, "load", loaded(r"C:\m"));
    let new = format!("{} ›", t!("menu.new"));
    let move_to = t!("menu.move_to_new_folder").into_owned();
    let icons = |first: Option<String>| {
        let mut names: Vec<String> = first.into_iter().collect();
        names.extend(
            ["menu.cut", "menu.copy", "menu.rename", "menu.delete"].map(|k| t!(k).into_owned()),
        );
        format!("[{}]", names.join(" "))
    };

    // docs, a folder.
    right_click(&view, cx, Some(0));
    let labels = menu_labels(&view, cx).unwrap();
    assert!(labels.contains(&new), "{labels:?}");
    assert!(
        !labels.contains(&t!("menu.new_folder_in").into_owned()),
        "{labels:?}"
    );
    assert!(labels.contains(&move_to), "{labels:?}");
    assert_eq!(
        labels.last(),
        Some(&icons(Some(t!("menu.new_folder").into_owned())))
    );
    highlight(cx, &t!("menu.new"));
    cx.simulate_keystrokes("right");
    assert_eq!(
        labels_at(&view, cx, 1),
        [
            t!("menu.new_file_in").into_owned(),
            t!("menu.new_folder_in").into_owned()
        ]
    );
    cx.simulate_keystrokes("escape escape");
    assert!(view.update(cx, |v, _| v.context_menu.open.is_none()));

    // a.txt, a file.
    right_click(&view, cx, Some(1));
    let labels = menu_labels(&view, cx).unwrap();
    assert!(!labels.contains(&new), "{labels:?}");
    assert!(labels.contains(&move_to), "{labels:?}");
    assert_eq!(labels.last(), Some(&icons(None)));
    cx.simulate_keystrokes("escape");

    change(cx, |st| st.menu_hidden = vec!["move_new_folder".into()]);
    for row in [0, 1] {
        right_click(&view, cx, Some(row));
        let labels = menu_labels(&view, cx).unwrap();
        assert!(!labels.contains(&move_to), "{labels:?}");
        cx.simulate_keystrokes("escape");
    }
}

/// The blank-space menu's "Sort by" goes with "View" and "Refresh": the one switch of the list
/// turns all three off (#1372).
#[gpui::test]
fn turning_view_off_takes_sort_by_off_too(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\v", vec![file("a.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\v");
    wait_until(cx, &view, "load", loaded(r"C:\v"));
    let sort = format!("{} ›", t!("settings.sort_by"));
    right_click(&view, cx, None);
    let labels = menu_labels(&view, cx).unwrap();
    assert!(labels.contains(&sort), "{labels:?}");
    cx.simulate_keystrokes("escape");

    change(cx, |st| st.menu_hidden = vec!["view".into()]);
    right_click(&view, cx, None);
    let labels = menu_labels(&view, cx).unwrap();
    assert!(!labels.contains(&sort), "{labels:?}");
}

/// Settings › Context menu › "Edit…": the menu order's page, with a screen reader connected.
fn menu_order_page(cx: &mut TestAppContext) -> &mut VisualTestContext {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (_ws, cx) = setup_workspace(cx, fs, r"C:\o");
    cx.simulate_resize(size(px(1400.), px(3000.)));
    screen::connect(cx);
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.context_menu"));
    refresh(cx);
    let edit = drawn(cx, "menu-order-edit");
    cx.simulate_click(edit.center(), Modifiers::none());
    refresh(cx);
    cx
}

/// "Edit…" opens the page that shows a file's menu as a right click does, the icon row on top;
/// Esc goes back to the Context menu page (#1431).
#[gpui::test]
fn the_menu_order_page_opens_and_goes_back(cx: &mut TestAppContext) {
    let cx = menu_order_page(cx);
    let open = drawn(cx, "menu-editor entry open");
    let properties = drawn(cx, "menu-editor entry properties");
    assert!(open.top() < properties.top());
    assert!(
        drawn(cx, "menu-editor icon 0").top() < open.top(),
        "the icon row on top"
    );
    assert!(cx.debug_bounds("menu-editor-hidden").is_some());
    cx.simulate_keystrokes("escape");
    refresh(cx);
    assert!(cx.debug_bounds("menu-editor-menu").is_none());
    assert!(
        cx.debug_bounds("menu-order-edit").is_some(),
        "back on Context menu"
    );
}

/// A row let go on the upper half of another goes right before it in the one order; one let go
/// on the box is turned off, and dragged back it shows again where it was put; what can't be
/// turned off isn't taken (#1431).
#[gpui::test]
fn rows_are_dragged_to_their_place_and_into_the_box(cx: &mut TestAppContext) {
    let cx = menu_order_page(cx);
    let (from, to) = (
        drawn(cx, "menu-editor entry properties"),
        drawn(cx, "menu-editor entry open"),
    );
    drag(cx, from, to);
    let st = settings(cx);
    assert!(place_of(&st, "properties") < place_of(&st, "open"));
    assert!(st.menu_hidden.is_empty());
    assert!(
        drawn(cx, "menu-editor entry properties").top() < drawn(cx, "menu-editor entry open").top()
    );

    let (from, to) = (
        drawn(cx, "menu-editor entry shelf"),
        drawn(cx, "menu-editor-hidden"),
    );
    drag(cx, from, to);
    assert_eq!(settings(cx).menu_hidden, ["shelf"]);
    assert!(cx.debug_bounds("menu-editor entry shelf").is_none());
    let (from, to) = (
        drawn(cx, "menu-editor hidden shelf"),
        drawn(cx, "menu-editor entry open"),
    );
    drag(cx, from, to);
    assert!(settings(cx).menu_hidden.is_empty());
    assert!(cx.debug_bounds("menu-editor entry shelf").is_some());

    let (from, to) = (
        drawn(cx, "menu-editor entry open"),
        drawn(cx, "menu-editor-hidden"),
    );
    drag(cx, from, to);
    assert!(settings(cx).menu_hidden.is_empty(), "Open stays");
}

/// Another program's item goes into the box like Arke's rows, from the mouse and with Delete, and
/// is dragged back among the others; a row that is always shown says so while it is over the box.
/// The line where a row lands is only there while the pointer is over the menu (#1431).
#[gpui::test]
fn the_box_takes_other_programs_items_and_says_what_it_does_not(cx: &mut TestAppContext) {
    use crate::menu_rows::{Place, Row, remember};
    let item = |text: &str| {
        Place::Row(Row {
            text: text.to_owned(),
            submenu: false,
            enabled: true,
            access: None,
            icon: None,
            apart: false,
        })
    };
    remember(".txt", None, vec![item("Print"), item("Sign it")], true);
    let cx = menu_order_page(cx);
    change(cx, |st| st.expand_more_options = true);
    refresh(cx);
    let (from, to) = (
        drawn(cx, "menu-editor item Print"),
        drawn(cx, "menu-editor-hidden"),
    );
    drag(cx, from, to);
    assert_eq!(settings(cx).menu_hidden, ["item:Print"]);
    assert!(cx.debug_bounds("menu-editor item Print").is_none());
    let (from, to) = (
        drawn(cx, "menu-editor hidden item:Print"),
        drawn(cx, "menu-editor entry open"),
    );
    drag(cx, from, to);
    assert!(settings(cx).menu_hidden.is_empty());
    assert!(settings(cx).menu_pinned.is_empty(), "not pinned there");
    on_row(cx, "menu-editor item Print");
    cx.simulate_keystrokes("delete");
    refresh(cx);
    assert_eq!(settings(cx).menu_hidden, ["item:Print"]);

    // Open, held: over another row, over the box, over nothing, and over the row again.
    let open = drawn(cx, "menu-editor entry open");
    let row = drawn(cx, "menu-editor entry shelf").center();
    let hidden = drawn(cx, "menu-editor-hidden");
    let nothing = point(hidden.right() + px(60.), hidden.bottom() + px(60.));
    cx.simulate_mouse_down(open.center(), MouseButton::Left, Modifiers::none());
    let start = open.center() + point(px(8.), px(-2.));
    for (at, line, refused) in [
        (start, true, false),
        (row, true, false),
        (hidden.center(), false, true),
        (nothing, false, false),
        (row, true, false),
    ] {
        cx.simulate_mouse_move(at, Some(MouseButton::Left), Modifiers::none());
        // The move that starts the drag is told to no row yet.
        cx.simulate_mouse_move(at, Some(MouseButton::Left), Modifiers::none());
        refresh(cx);
        let shown = cx.debug_bounds("menu-editor-drop-line").is_some();
        assert_eq!(shown, line, "the line at {at:?}");
        let shown = cx.debug_bounds("menu-editor-refused").is_some();
        assert_eq!(shown, refused, "the box's answer at {at:?}");
    }
    cx.simulate_mouse_move(nothing, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(nothing, MouseButton::Left, Modifiers::none());
    refresh(cx);
    assert!(settings(cx).menu_layout.is_empty(), "let go over nothing");
}

/// The rows of one entry ("Open" and "Open as folder", "Extract to" and "Extract here") move as one:
/// the keyboard is on the first of them, and a screen reader is told that one only (#1431).
#[gpui::test]
fn rows_that_move_as_one_have_the_keyboard_once(cx: &mut TestAppContext) {
    let cx = menu_order_page(cx);
    on_row(cx, "menu-editor entry open");
    assert_eq!(reads(cx).as_deref(), Some(&*t!("menu.open")));
    on_row(cx, "menu-editor entry extract");
    assert!(reads(cx).is_some());
    cx.simulate_keystrokes("delete");
    refresh(cx);
    assert_eq!(settings(cx).menu_hidden, ["extract"]);
    on_row(cx, "menu-editor hidden extract");
    cx.simulate_keystrokes("delete");
    refresh(cx);
    assert!(settings(cx).menu_hidden.is_empty(), "shown again");
    assert!(cx.debug_bounds("menu-editor entry extract").is_some());
    assert!(settings(cx).menu_layout.is_empty(), "the order as built");
}

/// The first drag changes the one thing dragged: the menu's other rows stay in their order, with
/// the lines between them (#1431). A line moved with the keyboard keeps the keyboard.
#[gpui::test]
fn the_first_change_leaves_the_other_rows_alone(cx: &mut TestAppContext) {
    let cx = menu_order_page(cx);
    let labels = |cx: &mut VisualTestContext| -> Vec<String> {
        crate::explorer::menu_sample(crate::explorer::MenuKind::File, &settings(cx))
            .iter()
            .filter_map(|shown| match shown {
                crate::explorer::Shown::Row(row) => Some(row.label.to_string()),
                crate::explorer::Shown::Line(_) => Some("—".to_owned()),
                crate::explorer::Shown::Icons(_) => None,
            })
            .collect()
    };
    let mut rows = labels(cx);
    // "Copy path" onto the upper half of "Add to favorites": right under "Open with".
    let (from, to) = (
        drawn(cx, "menu-editor entry copy_path"),
        drawn(cx, "menu-editor entry pin"),
    );
    drag(cx, from, to);
    let at = |rows: &[String], key: &str| {
        let label = t!(key).into_owned();
        rows.iter().position(|r| *r == label).unwrap()
    };
    let copy_path = rows.remove(at(&rows, "menu.copy_path"));
    let pin = at(&rows, "sidebar.add_favorite");
    rows.insert(pin, copy_path);
    assert_eq!(labels(cx), rows);

    // The line under "Open as folder" one place down: the first one where it is between two rows,
    // past the entries that have a group to themselves. And back up.
    let line = at(&rows, "menu.open_as_folder") + 1;
    assert_eq!(rows[line], "—");
    let selector = format!("menu-editor line-row {line}");
    on_row(cx, &selector);
    cx.simulate_keystrokes("alt-shift-down");
    refresh(cx);
    let once = labels(cx);
    assert_ne!(once, rows);
    cx.simulate_keystrokes("alt-shift-up");
    refresh(cx);
    assert_eq!(labels(cx), rows, "still on the line, which went back");
}

/// #836 on the menu order's page: a row is a Tab stop, Shift+Alt with the arrows moves it as a
/// drag does and screen readers are told where it went; Delete puts it into the box, and Ctrl+Z
/// takes that back.
#[gpui::test]
fn rows_move_and_hide_from_the_keyboard(cx: &mut TestAppContext) {
    let cx = menu_order_page(cx);
    let told = |cx: &mut VisualTestContext, text: &str| {
        screen::Screen::read(cx)
            .with_role("Status")
            .any(|n| n.label() == text)
    };
    on_row(cx, "menu-editor entry shelf");
    let was = place_of(&settings(cx), "shelf");
    // The places a row can take: the menu's rows and lines, each once.
    let count = {
        let shown = crate::explorer::menu_sample(crate::explorer::MenuKind::File, &settings(cx));
        let mut owners = Vec::new();
        for owner in shown.iter().filter_map(|place| match place {
            crate::explorer::Shown::Row(row) => row.owner.clone(),
            crate::explorer::Shown::Line(owner) => owner.clone(),
            crate::explorer::Shown::Icons(_) => None,
        }) {
            if !owners.contains(&owner) {
                owners.push(owner);
            }
        }
        owners.len()
    };
    cx.simulate_keystrokes("alt-shift-home");
    refresh(cx);
    let st = settings(cx);
    assert!(place_of(&st, "shelf") < place_of(&st, "open"), "first now");
    assert_ne!(place_of(&st, "shelf"), was);
    assert!(drawn(cx, "menu-editor entry shelf").top() < drawn(cx, "menu-editor entry open").top());
    assert!(
        told(cx, &crate::key_reorder::position_text(0, count)),
        "its new place is told"
    );

    cx.simulate_keystrokes("delete");
    refresh(cx);
    assert_eq!(settings(cx).menu_hidden, ["shelf"]);
    assert!(told(cx, &t!("menuorder.hidden")));
    cx.simulate_keystrokes("ctrl-z");
    refresh(cx);
    assert!(settings(cx).menu_hidden.is_empty(), "taken back");
}

/// Opening a menu doesn't work the layout out again: the plan is made once per change of the
/// setting, however many menus open (#1431, never slower).
#[gpui::test]
fn menus_open_with_the_plan_made_once(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\m", vec![dir("docs"), file("a.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\m");
    wait_until(cx, &view, "load", loaded(r"C:\m"));
    change(cx, |st| st.menu_layout = layout_first("properties"));
    right_click(&view, cx, Some(1));
    cx.simulate_keystrokes("escape");
    let made = crate::menu_layout::plans_made();
    for _ in 0..20 {
        right_click(&view, cx, Some(0));
        cx.simulate_keystrokes("escape");
        right_click(&view, cx, Some(1));
        cx.simulate_keystrokes("escape");
    }
    assert_eq!(crate::menu_layout::plans_made(), made, "none made again");
}

/// The menus follow the layout set in Settings: an entry moved to the top comes first in a
/// folder's and a file's menu, in Open's group, and the lines are the layout's. Unknown tokens
/// are ignored and entries turned off stay off (#263, #1431).
#[gpui::test]
fn the_menu_follows_the_order_set_in_settings(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\m", vec![dir("docs"), file("a.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\m");
    wait_until(cx, &view, "load", loaded(r"C:\m"));
    let properties = t!("menu.properties").into_owned();
    let open = t!("menu.open").into_owned();
    change(cx, |st| st.menu_layout = layout_first("properties"));

    right_click(&view, cx, Some(0));
    let labels = menu_labels(&view, cx).unwrap();
    assert_eq!(
        labels[..4],
        [
            properties.clone(),
            open.clone(),
            t!("menu.open_in_new_tab").into_owned(),
            "—".to_owned()
        ]
    );
    assert_eq!(
        labels.iter().filter(|l| **l == properties).count(),
        1,
        "{labels:?}"
    );
    assert!(
        labels.last().is_some_and(|l| l.starts_with('[')),
        "{labels:?}"
    );
    cx.simulate_keystrokes("escape");

    right_click(&view, cx, Some(1));
    let labels = menu_labels(&view, cx).unwrap();
    // A file can be a favorite too (#348), in the layout's group of its own.
    assert_eq!(
        labels[..4],
        [
            properties.clone(),
            open.clone(),
            "—".to_owned(),
            t!("sidebar.add_favorite").into_owned()
        ]
    );
    cx.simulate_keystrokes("escape");

    change(cx, |st| {
        st.menu_layout.insert(0, "from a later version".into());
        st.menu_hidden = vec!["properties".into()];
    });
    right_click(&view, cx, Some(1));
    let labels = menu_labels(&view, cx).unwrap();
    assert_eq!(labels.first(), Some(&open));
    assert!(!labels.contains(&properties), "{labels:?}");
    cx.simulate_keystrokes("escape");
}

/// Buttons the layout takes out of the icon row are rows of their own where it puts them; the
/// icon row keeps the others in the layout's order, a folder's New folder first (#1431).
#[gpui::test]
fn buttons_taken_out_of_the_icon_row_are_rows(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\b", vec![dir("docs"), file("a.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\b");
    wait_until(cx, &view, "load", loaded(r"C:\b"));
    let mut layout: Vec<String> = crate::menu_layout::DEFAULT
        .iter()
        .copied()
        .filter(|t| !["icon:copy", "icon:rename", "icon:delete"].contains(t))
        .map(ToString::to_string)
        .collect();
    layout.insert(0, "icon:copy".into());
    let open = layout.iter().position(|t| t == "open").unwrap();
    layout.insert(open, "rename".into());
    let properties = layout.iter().position(|t| t == "properties").unwrap();
    layout.insert(properties + 1, "delete".into());
    change(cx, move |st| st.menu_layout = layout);
    let (copy, cut) = (t!("menu.copy"), t!("menu.cut"));

    // a.txt, a file.
    right_click(&view, cx, Some(1));
    let labels = menu_labels(&view, cx).unwrap();
    assert_eq!(labels.first(), Some(&t!("menu.rename").into_owned()));
    let at = labels
        .iter()
        .position(|l| *l == t!("menu.properties"))
        .unwrap();
    assert_eq!(labels[at + 1], t!("menu.delete"), "{labels:?}");
    assert_eq!(labels.last(), Some(&format!("[{copy} {cut}]")));
    cx.simulate_keystrokes("escape");

    // docs, a folder.
    right_click(&view, cx, Some(0));
    let labels = menu_labels(&view, cx).unwrap();
    assert_eq!(
        labels.last(),
        Some(&format!("[{} {copy} {cut}]", t!("menu.new_folder")))
    );
    assert_eq!(
        labels.iter().filter(|l| **l == t!("menu.delete")).count(),
        1,
        "{labels:?}"
    );
}

fn wait_more_options(view: &Entity<Explorer>, cx: &mut VisualTestContext) {
    wait_until(cx, view, "more options loaded", |v| {
        v.context_menu
            .open
            .as_ref()
            .is_some_and(|m| m.shell_state().0)
    });
}

/// Index of the top-level row labeled `label`.
fn row_of(view: &Entity<Explorer>, cx: &mut VisualTestContext, label: &str) -> usize {
    let labels = menu_labels(view, cx).unwrap_or_default();
    labels
        .iter()
        .position(|l| l == label)
        .unwrap_or_else(|| panic!("{label} in {labels:?}"))
}

fn wait_level(view: &Entity<Explorer>, cx: &mut VisualTestContext, level: usize, want: &[&str]) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while labels_at(view, cx, level) != want {
        assert!(
            Instant::now() < deadline,
            "level {level}: {:?}",
            labels_at(view, cx, level)
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A whole Windows submenu under "More options" has a pin button, as its commands do; pinned, it
/// shows right above "More options" as a submenu, and its rows run in the Windows menu. It is
/// there again in the next menu, and unpinning takes it away (#88).
#[gpui::test]
fn a_whole_windows_submenu_can_be_pinned(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\p", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\p");
    wait_until(cx, &view, "load", loaded(r"C:\p"));
    let more = format!("{} ›", t!("menu.more_options"));

    right_click(&view, cx, Some(0));
    wait_more_options(&view, cx);
    highlight(cx, &t!("menu.more_options"));
    cx.simulate_keystrokes("right");
    let rows = labels_at(&view, cx, 1);
    let send_to = rows.iter().position(|l| l == "Send to ›").unwrap();
    let pin = view.update(cx, |v, _| {
        v.context_menu
            .open
            .as_ref()
            .and_then(|m| m.pin_at(1, send_to))
    });
    assert_eq!(pin.as_deref(), Some("Send to"));

    // Its pin button.
    view.update(cx, |v, cx| v.toggle_shell_pin("Send to", cx));
    cx.simulate_keystrokes("escape");
    let at = row_of(&view, cx, &more) - 1;
    assert_eq!(menu_labels(&view, cx).unwrap()[at], "Send to ›");
    highlight(cx, "Send to");
    cx.simulate_keystrokes("right");
    assert_eq!(labels_at(&view, cx, 1), ["Desktop", "Mail recipient"]);
    let session = view
        .update(cx, |v, _| {
            v.context_menu.open.as_ref().unwrap().shell_state().1
        })
        .unwrap();
    cx.simulate_keystrokes("down enter");
    wait_shell("ran the pinned submenu's command", || {
        !shell.shell_invoked.lock().is_empty()
    });
    assert_eq!(*shell.shell_invoked.lock(), [(session, 3)]);
    assert!(view.update(cx, |v, _| v.context_menu.open.is_none()));

    right_click(&view, cx, Some(0));
    wait_more_options(&view, cx);
    let at = row_of(&view, cx, &more) - 1;
    assert_eq!(menu_labels(&view, cx).unwrap()[at], "Send to ›");
    view.update(cx, |v, cx| v.toggle_shell_pin("Send to", cx));
    let labels = menu_labels(&view, cx).unwrap();
    assert!(!labels.contains(&"Send to ›".to_owned()), "{labels:?}");
    assert!(settings(cx).menu_pinned.is_empty());
    cx.simulate_keystrokes("escape");
}

/// A pinned command the layout places among Arke's rows is drawn there, not above "More options",
/// and works as a pinned command does (#1431).
#[gpui::test]
fn a_pinned_command_is_drawn_where_the_layout_puts_it(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\p", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\p");
    wait_until(cx, &view, "load", loaded(r"C:\p"));
    let mut layout: Vec<String> = crate::menu_layout::DEFAULT
        .iter()
        .map(ToString::to_string)
        .collect();
    let open = layout.iter().position(|t| t == "open").unwrap();
    layout.insert(open + 1, "pin:Send to".into());
    change(cx, move |st| {
        st.menu_pinned = vec!["Send to".into()];
        st.menu_layout = layout;
    });
    let more = format!("{} ›", t!("menu.more_options"));

    right_click(&view, cx, Some(0));
    wait_more_options(&view, cx);
    let open = row_of(&view, cx, &t!("menu.open"));
    let labels = menu_labels(&view, cx).unwrap();
    assert_eq!(labels[open + 1], "Send to ›", "{labels:?}");
    assert_eq!(
        labels.iter().filter(|l| *l == "Send to ›").count(),
        1,
        "{labels:?}"
    );
    assert_ne!(labels[row_of(&view, cx, &more) - 1], "Send to ›");
    highlight(cx, "Send to");
    cx.simulate_keystrokes("right");
    assert_eq!(labels_at(&view, cx, 1), ["Desktop", "Mail recipient"]);
}

/// A pinned submenu that Windows fills only when it is opened fills as it opens up top, once: the
/// same submenu under "More options" isn't asked again. The keyboard, already in it, gets its
/// first row as it comes in (#88).
#[gpui::test]
fn a_pinned_submenu_filled_on_opening_fills_once(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\p", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    *shell.lazy_submenus.lock() = vec![(
        "Give access to".into(),
        vec![ShellMenuEntry::Item {
            access: None,
            id: 30,
            verb: None,
            label: "Remove access".into(),
            enabled: true,
            checked: false,
            default: false,
            icon: None,
        }],
    )];
    let (open_gate, gate) = flume::unbounded();
    *shell.fill_gate.lock() = Some(gate);
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\p");
    wait_until(cx, &view, "load", loaded(r"C:\p"));
    change(cx, |st| st.menu_pinned = vec!["Give access to".into()]);
    let more = format!("{} ›", t!("menu.more_options"));

    right_click(&view, cx, None);
    wait_more_options(&view, cx);
    let at = row_of(&view, cx, "Give access to ›");
    assert_eq!(at + 1, row_of(&view, cx, &more));
    assert!(
        shell.submenus_filled.lock().is_empty(),
        "nothing fills before it opens"
    );
    highlight(cx, "Give access to");
    cx.simulate_keystrokes("right");
    assert_eq!(labels_at(&view, cx, 1), [t!("menu.loading").into_owned()]);
    let _ = open_gate.send(());
    wait_level(&view, cx, 1, &["Remove access"]);
    let session = view
        .update(cx, |v, _| {
            v.context_menu.open.as_ref().unwrap().shell_state().1
        })
        .unwrap();
    assert_eq!(*shell.submenus_filled.lock(), [(session, 0)]);

    // Under "More options" it is filled already.
    cx.simulate_keystrokes("left");
    highlight(cx, &t!("menu.more_options"));
    cx.simulate_keystrokes("right");
    highlight(cx, "Give access to");
    cx.simulate_keystrokes("right");
    assert_eq!(labels_at(&view, cx, 2), ["Remove access"]);
    cx.run_until_parked();
    assert_eq!(shell.submenus_filled.lock().len(), 1);
    cx.simulate_keystrokes("left left");

    // Back up top: the keyboard goes in and the first row runs in the Windows menu.
    highlight(cx, "Give access to");
    cx.simulate_keystrokes("right enter");
    wait_shell("ran the pinned submenu's command", || {
        !shell.shell_invoked.lock().is_empty()
    });
    assert_eq!(*shell.shell_invoked.lock(), [(session, 30)]);
}

/// Settings › Context menu with the "Open with" programs `programs`, with a screen reader
/// connected.
fn menu_rows_page<'a>(cx: &'a mut TestAppContext, programs: &[&str]) -> &'a mut VisualTestContext {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (_ws, cx) = setup_workspace(cx, fs, r"C:\o");
    cx.simulate_resize(size(px(1400.), px(3000.)));
    screen::connect(cx);
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.context_menu"));
    let programs: Vec<PathBuf> = programs.iter().map(PathBuf::from).collect();
    change(cx, move |st| st.open_with_extra = programs);
    refresh(cx);
    cx
}

/// What a screen reader reads as focused.
fn reads(cx: &mut VisualTestContext) -> Option<String> {
    refresh(cx);
    screen::Screen::read(cx)
        .focused()
        .map(|n| n.label().to_owned())
}

/// Puts the keyboard on the row drawn as `selector`, as a click on it does.
fn on_row(cx: &mut VisualTestContext, selector: &str) {
    let row = drawn(cx, selector);
    cx.simulate_click(row.center(), Modifiers::none());
    refresh(cx);
}

/// Delete on an "Open with" program's row removes it, as its Remove button does, and the
/// keyboard goes on to the next row (the one before after the last), and to the page once none
/// is left (#836).
#[gpui::test]
fn delete_removes_the_row_the_keyboard_is_on(cx: &mut TestAppContext) {
    let (one, two, three) = (
        r"C:\tools\one.exe",
        r"C:\tools\two.exe",
        r"C:\tools\three.exe",
    );
    let cx = menu_rows_page(cx, &[one, two, three]);
    let name = |exe: &str| crate::explorer::app_name(Path::new(exe));
    on_row(cx, &format!("openwith-row {one}"));
    assert_eq!(reads(cx), Some(name(one)));
    cx.simulate_keystrokes("delete");
    assert_eq!(
        settings(cx).open_with_extra,
        [PathBuf::from(two), PathBuf::from(three)]
    );
    assert_eq!(reads(cx), Some(name(two)), "on to the next program");

    on_row(cx, &format!("openwith-row {three}"));
    cx.simulate_keystrokes("delete");
    assert_eq!(settings(cx).open_with_extra, [PathBuf::from(two)]);
    assert_eq!(reads(cx), Some(name(two)), "the last gone: the one before");
    cx.simulate_keystrokes("delete");
    assert!(settings(cx).open_with_extra.is_empty());
    refresh(cx);
    assert!(
        cx.update(|window, cx| window.focused(cx).is_some()),
        "the keyboard stays on the page"
    );
}
