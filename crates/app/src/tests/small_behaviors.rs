// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! GPUI tests for three small behaviors: closing the last tab (#253, #255), point to select in
//! single-click mode (#46) and Home following Windows' "Show recently used files" (#92).

use gpui::{Modifiers, MouseButton, point, px};

use super::*;
use crate::settings::{LastTabAction, Settings, SettingsStore};

fn single_click(on: bool, cx: &TestAppContext) {
    cx.update(|cx| {
        crate::prefs::apply(
            &Settings {
                single_click: on,
                ..Settings::default()
            },
            cx,
        );
    });
}

/// Single-click mode with pointing not selecting (#46: Windows 11's File Explorer).
fn single_click_without_pointing(cx: &TestAppContext) {
    cx.update(|cx| {
        crate::prefs::apply(
            &Settings {
                single_click: true,
                point_to_select: false,
                ..Settings::default()
            },
            cx,
        );
    });
}

/// Closing the only tab keeps the window and shows Home when the setting says so; the default
/// still closes the window.
#[gpui::test]
fn closing_the_last_tab_can_open_home(cx: &mut TestAppContext) {
    assert_eq!(Settings::default().last_tab, LastTabAction::CloseWindow);
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![file("a.txt", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\t"));
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.last_tab = LastTabAction::Home, cx);
        });
    });
    ws.update_in(cx, |ws, window, cx| ws.close_tab(0, window, cx));
    cx.run_until_parked();
    assert_eq!(tab_names(cx).len(), 1);
    assert_eq!(
        shown_page(cx),
        Some(rust_i18n::t!("home.title").into_owned()),
        "the tab shows Home"
    );
    // Closing it again while Home shows leaves it be.
    ws.update_in(cx, |ws, window, cx| ws.close_tab(0, window, cx));
    cx.run_until_parked();
    assert_eq!(tab_names(cx).len(), 1);
}

/// Single-click mode: resting the pointer on an item selects only it and moves the cursor there;
/// a held modifier or button, or the setting being off, selects nothing.
#[gpui::test]
fn resting_on_an_item_selects_it_in_single_click_mode(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\o",
        vec![file("a.txt", 1), file("b.txt", 1), file("c.txt", 1)],
    );
    let (view, cx) = setup(cx, fs, Arc::new(FakeShell::default()), r"C:\o");
    wait_until(cx, &view, "load", loaded(r"C:\o"));
    cx.run_until_parked();
    let (bounds, row) = view.update(cx, |v, _| (v.list_bounds_for_test(), v.row_height()));
    let over = |n: f32| point(bounds.left() + px(60.), bounds.top() + row * (n + 0.5));
    let rest = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
    };
    let selected = |cx: &mut VisualTestContext| view.update(cx, |v, _| selected_names(v));

    // Off: nothing happens.
    single_click(false, cx);
    cx.simulate_mouse_move(over(1.), None, Modifiers::none());
    rest(cx);
    assert!(selected(cx).is_empty());

    single_click(true, cx);
    // Not yet: the hover time hasn't passed.
    cx.simulate_mouse_move(over(1.), None, Modifiers::none());
    cx.run_until_parked();
    assert!(selected(cx).is_empty(), "selects only after the hover time");
    rest(cx);
    assert_eq!(selected(cx), ["b.txt"]);
    assert_eq!(view.update(cx, |v, _| v.cursor), Some(1));

    // Moving on and resting again moves the selection.
    cx.simulate_mouse_move(over(2.), None, Modifiers::none());
    rest(cx);
    assert_eq!(selected(cx), ["c.txt"]);

    // With Ctrl down it only hovers.
    cx.simulate_mouse_move(over(0.), None, Modifiers::control());
    rest(cx);
    assert_eq!(selected(cx), ["c.txt"]);

    // A move with the button down (a drag or marquee) doesn't select either.
    cx.simulate_mouse_move(over(0.), Some(MouseButton::Left), Modifiers::none());
    rest(cx);
    assert_eq!(selected(cx), ["c.txt"]);

    // Pointing set not to select (#46): resting only hovers.
    single_click_without_pointing(cx);
    cx.simulate_mouse_move(over(0.), None, Modifiers::none());
    rest(cx);
    assert_eq!(selected(cx), ["c.txt"]);
    single_click(false, cx);
}

/// #1949: resting the pointer on one of several selected items keeps all of them, so they can be
/// dragged together; resting on an unselected item still selects only it.
#[gpui::test]
fn resting_on_a_selected_item_keeps_the_selection(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\o",
        vec![
            file("a.txt", 1),
            file("b.txt", 1),
            file("c.txt", 1),
            file("d.txt", 1),
        ],
    );
    let (view, cx) = setup(cx, fs, Arc::new(FakeShell::default()), r"C:\o");
    wait_until(cx, &view, "load", loaded(r"C:\o"));
    cx.run_until_parked();
    single_click(true, cx);
    let (bounds, row) = view.update(cx, |v, _| (v.list_bounds_for_test(), v.row_height()));
    let over = |n: f32| point(bounds.left() + px(60.), bounds.top() + row * (n + 0.5));
    let rest = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
    };
    let selected = |cx: &mut VisualTestContext| view.update(cx, |v, _| selected_names(v));

    view.update(cx, |v, cx| {
        v.selection
            .select_names(["a.txt".into(), "b.txt".into(), "c.txt".into()]);
        cx.notify();
    });
    cx.simulate_mouse_move(over(1.), None, Modifiers::none());
    rest(cx);
    assert_eq!(selected(cx), ["a.txt", "b.txt", "c.txt"]);

    // An unselected item still takes the selection.
    cx.simulate_mouse_move(over(3.), None, Modifiers::none());
    rest(cx);
    assert_eq!(selected(cx), ["d.txt"]);
    single_click(false, cx);
}

/// #935: while an item's menu is open, resting the pointer on another item leaves the selection
/// alone, so the menu acts on what was right-clicked; and the pointer having rested on an item
/// right before the right click doesn't narrow several selected items to it.
#[gpui::test]
fn an_open_menu_keeps_the_selection_it_was_opened_on(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\o",
        vec![file("a.txt", 1), file("b.txt", 1), file("c.txt", 1)],
    );
    let (view, cx) = setup(cx, fs, Arc::new(FakeShell::default()), r"C:\o");
    wait_until(cx, &view, "load", loaded(r"C:\o"));
    cx.run_until_parked();
    single_click(true, cx);
    let (bounds, row) = view.update(cx, |v, _| (v.list_bounds_for_test(), v.row_height()));
    let over = |n: f32| point(bounds.left() + px(60.), bounds.top() + row * (n + 0.5));
    let rest = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
    };
    let selected = |cx: &mut VisualTestContext| view.update(cx, |v, _| selected_names(v));
    let right_click = |cx: &mut VisualTestContext, n: f32| {
        cx.simulate_mouse_down(over(n), MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(over(n), MouseButton::Right, Modifiers::none());
        assert!(menu_labels(&view, cx).is_some(), "the menu is open");
    };

    right_click(cx, 0.);
    cx.simulate_mouse_move(over(2.), None, Modifiers::none());
    rest(cx);
    assert!(menu_labels(&view, cx).is_some(), "still open");
    assert_eq!(selected(cx), ["a.txt"]);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    // Closed: pointing selects again.
    cx.simulate_mouse_move(over(1.), None, Modifiers::none());
    rest(cx);
    assert_eq!(selected(cx), ["b.txt"]);

    // Two selected, the pointer just come to one of them, then its menu.
    view.update(cx, |v, cx| {
        v.selection.select_names(["a.txt".into(), "c.txt".into()]);
        cx.notify();
    });
    cx.simulate_mouse_move(over(2.), None, Modifiers::none());
    right_click(cx, 2.);
    rest(cx);
    assert_eq!(selected(cx), ["a.txt", "c.txt"]);
    single_click(false, cx);
}

/// Home hides the recent files when Windows' "Show recently used files" is off, and doesn't read
/// the list at all.
#[gpui::test]
fn home_hides_recent_files_when_windows_does(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    shell.recent.lock().push(crate::home::RecentFile {
        path: PathBuf::from(r"C:\docs\x.txt"),
        used: SystemTime::now(),
    });
    shell
        .recent_off
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let (_ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\t");
    screen::connect(cx);
    open_home(cx, false);
    let heading = |screen: &screen::Screen, title: &str| {
        screen.with_role("Heading").any(|n| n.label() == title)
    };
    // The section is drawn (with "Loading") until the answer comes back, then goes.
    let deadline = Instant::now() + Duration::from_secs(20);
    let screen = loop {
        let screen = screen::Screen::read(cx);
        if heading(&screen, t!("home.drives").as_ref())
            && !heading(&screen, t!("home.recent").as_ref())
        {
            break screen;
        }
        assert!(Instant::now() < deadline, "the recent files never went");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(
        !screen
            .nodes()
            .any(|n| n.element().contains("\"home-recent\"")),
        "no recent file is listed"
    );
    assert_eq!(*shell.recent_limit.lock(), None, "the list wasn't read");
}

/// Ctrl+F opens the search box where the settings say (#513): this folder (with subfolders on by
/// default), or this PC; and Ctrl+F in the box goes back to the folder scope.
#[gpui::test]
fn ctrl_f_opens_the_search_box_in_the_default_scope(cx: &mut TestAppContext) {
    use crate::explorer::scope::Scope;
    assert_eq!(Settings::default().search_default, Scope::Here);
    assert!(
        Settings::default().search_subfolders,
        "subfolders are included by default"
    );
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![file("a.txt", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\t"));
    let scope = |cx: &mut VisualTestContext| view.update(cx, |v, _| v.scope());
    let out_of_box = |cx: &mut VisualTestContext| {
        let list = view.update(cx, |v, _| v.list_bounds_for_test());
        cx.simulate_click(list.center(), Modifiers::none());
        cx.run_until_parked();
    };

    cx.dispatch_action(FocusFilter);
    cx.run_until_parked();
    assert_eq!(
        scope(cx),
        Scope::Subfolders,
        "the folder default includes subfolders"
    );

    // Subfolders off: the folder default is this folder alone.
    set_search_subfolders(false, cx);
    out_of_box(cx);
    cx.dispatch_action(FocusFilter);
    cx.run_until_parked();
    assert_eq!(scope(cx), Scope::Here);
    cx.dispatch_action(FocusFilter);
    cx.run_until_parked();
    assert_eq!(scope(cx), Scope::Here);

    // This PC as the default: from the list it opens there; in the box already Ctrl+F goes back
    // to the folder scope.
    set_search_default(Scope::Computer, cx);
    view.update(cx, |v, cx| v.set_scope(Scope::Here, cx));
    out_of_box(cx);
    cx.dispatch_action(FocusFilter);
    cx.run_until_parked();
    assert_eq!(scope(cx), Scope::Computer);
    cx.dispatch_action(FocusFilter);
    cx.run_until_parked();
    assert_eq!(scope(cx), Scope::Here, "folder scope with subfolders off");

    set_search_subfolders(true, cx);
    view.update(cx, |v, cx| v.set_scope(Scope::Here, cx));
    out_of_box(cx);
    cx.dispatch_action(FocusFilter);
    cx.run_until_parked();
    assert_eq!(scope(cx), Scope::Computer);
    cx.dispatch_action(FocusFilter);
    cx.run_until_parked();
    assert_eq!(
        scope(cx),
        Scope::Subfolders,
        "folder scope with subfolders on"
    );
}

fn set_search_default(wanted: crate::explorer::scope::Scope, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.search_default = wanted, cx);
        });
    });
}

fn set_search_subfolders(on: bool, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.search_subfolders = on, cx);
        });
    });
}

/// A click into the empty search box starts on the default scope, as Ctrl+F does (#896, #833);
/// a box that already holds a query keeps its scope.
#[gpui::test]
fn clicking_the_search_box_starts_on_the_default_scope(cx: &mut TestAppContext) {
    use crate::explorer::scope::Scope;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![file("a.txt", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\t"));
    cx.simulate_resize(gpui::size(px(1400.), px(800.)));
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    let scope = |cx: &mut VisualTestContext| view.update(cx, |v, _| v.scope());
    let click_box = |cx: &mut VisualTestContext| {
        let at = cx
            .debug_bounds("filter-box")
            .expect("search box drawn")
            .center();
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    };
    let click_list = |cx: &mut VisualTestContext| {
        let list = view.update(cx, |v, _| v.list_bounds_for_test());
        cx.simulate_click(list.center(), Modifiers::none());
        cx.run_until_parked();
    };

    click_box(cx);
    assert_eq!(
        scope(cx),
        Scope::Subfolders,
        "a click starts on the default folder scope (with subfolders)"
    );
    assert!(
        view.update(cx, |v, _| v.query.is_empty()),
        "nothing typed yet, so the folder's items stay listed (#833)"
    );
    assert!(
        view.update(cx, |v, _| !v.search.mode
            && v.search.waiting == Some(Scope::Subfolders)),
        "the scope waits for the first character and the folder stays listed"
    );
    assert_eq!(view.update(cx, |v, _| names(v)), ["a.txt"]);

    // Ctrl+F from the list works the same.
    view.update(cx, |v, cx| v.set_scope(Scope::Here, cx));
    click_list(cx);
    cx.dispatch_action(FocusFilter);
    cx.run_until_parked();
    assert_eq!(scope(cx), Scope::Subfolders);

    // A box holding a query keeps its scope when clicked.
    set_search_subfolders(false, cx);
    view.update(cx, |v, cx| v.set_scope(Scope::Here, cx));
    set_search_default(Scope::Here, cx);
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("abc");
    cx.run_until_parked();
    click_list(cx);
    set_search_default(Scope::Computer, cx);
    click_box(cx);
    assert_eq!(scope(cx), Scope::Here, "the query's scope stays");
    assert_eq!(view.update(cx, |v, _| v.query.clone()), "abc");
}
