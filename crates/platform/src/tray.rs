// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! The notification area icon of the resident Arke (Windows: `windows/tray.rs`): what it can
//! ask of Arke.

/// What the icon or its menu asks for; queued for the UI thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    /// The icon was clicked (or its notification): bring back the window used last, or open one
    /// when none is open
    Open,
    /// The menu's "New window": open a new window (or bring back the last one, as the setting
    /// says)
    NewWindow,
    /// Switch "Open folders in Arke" (the setting) on or off
    ToggleTakeover,
    /// Quit Arke
    Quit,
    /// Show the update that was found (its notes and Download)
    Update,
}
