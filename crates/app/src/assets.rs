//! The icons, from arke-ui, plus the colored place icon, which draws a plain folder as the file
//! list does (`explorer::kind_icon`).

use std::path::Path;

use arke_core::archive_path::ArchivePath;
use arke_core::file_look::Look;
use arke_core::filetype::{FileKind, kind_for_extension};
pub(crate) use arke_ui::assets::{Assets, Icon, RING_TRACK, ring_arc};
use gpui::{AnyElement, Hsla, IntoElement, ParentElement, Pixels, Styled, div, svg};

use crate::theme;

/// The padlock File Explorer puts on a BitLocker drive that is locked (#623): a small lock on a
/// rounded patch of the surface colour, over the drive icon's bottom-right corner. `icon` is the
/// size of the drive icon `visual` was drawn at.
pub(crate) fn with_lock_badge(visual: AnyElement, icon: Pixels) -> AnyElement {
    let size = (icon * 0.62).max(theme::scaled_px(9.));
    let layer = |path: Icon, color: gpui::Rgba| {
        svg()
            .absolute()
            .top_0()
            .left_0()
            .size(size)
            .path(path.path())
            .text_color(color)
    };
    div()
        .relative()
        .flex_none()
        .child(visual)
        .child(
            div()
                .absolute()
                .right(gpui::px(-3.))
                .bottom(gpui::px(-3.))
                .size(size)
                .child(layer(Icon::LinkBadgeFill, theme::surface()))
                .child(layer(Icon::Lock, theme::text())),
        )
        .into_any_element()
}

/// [`tinted`] for a drive's icon: with the lock when the drive at `root` is a locked BitLocker
/// drive.
pub(crate) fn drive_icon(
    icon: Icon,
    size: Pixels,
    color: impl Into<Hsla>,
    root: &std::path::Path,
) -> AnyElement {
    let visual = tinted(icon, size, color);
    if crate::locked_drives::is_locked(root) {
        with_lock_badge(visual, size)
    } else {
        visual
    }
}

/// The icon the archive opened as the folder `path` has as a file in the list (a zip's own, a
/// 7z's...); `None` for any other folder. A look at the path's first bytes for those.
pub(crate) fn archive_look(path: &Path) -> Option<Look> {
    if !arke_core::archive_path::in_archive(path) {
        return None;
    }
    let place = ArchivePath::from_path(path).filter(ArchivePath::is_root)?;
    let archive = place.archive();
    let ext = archive.extension()?.to_string_lossy().to_lowercase();
    Some(Look::of(kind_for_extension(&ext), &ext))
}

/// [`tinted`] for the place `path`: an archive opened as a folder shows the icon its file has in
/// the list ([`archive_look`]), wherever it is shown.
pub(crate) fn place_visual(
    path: &Path,
    icon: Icon,
    size: Pixels,
    color: impl Into<Hsla>,
) -> AnyElement {
    match archive_look(path) {
        Some(look) => crate::file_icons::icon(look, size),
        None => tinted(icon, size, color),
    }
}

/// What the folder `path` shows as, for [`tinted`]: an archive opened as one keeps its own icon.
pub(crate) fn folder_glyph(path: &Path) -> Icon {
    if arke_core::archive_path::is_archive_root(path) {
        Icon::Zip
    } else {
        Icon::Folder
    }
}

/// A place icon in its own color, like the known folders in File Explorer and Files: a soft
/// tinted fill under the line, both from [`theme::place_tint`]. A plain folder is the amber
/// folder, an archive opened as one ([`folder_glyph`]) the file list's archive; any other icon is a
/// plain line in `color`. For the sidebar, Home and Ctrl+T; menus and settings keep one-color line
/// icons.
pub(crate) fn tinted(icon: Icon, size: Pixels, color: impl Into<Hsla>) -> AnyElement {
    if icon == Icon::Folder {
        return crate::explorer::kind_icon(FileKind::Folder, size);
    }
    if icon == Icon::Zip {
        return crate::explorer::kind_icon(FileKind::Archive, size);
    }
    let layer = |icon: Icon, color: Hsla| {
        svg()
            .absolute()
            .top_0()
            .left_0()
            .size(size)
            .path(icon.path())
            .text_color(color)
    };
    match (theme::place_tint(icon), icon.tint_layer()) {
        (Some((line, fill)), Some(under)) => div()
            .relative()
            .size(size)
            .flex_none()
            .child(layer(under, fill.into()))
            .child(layer(icon, line.into()))
            .into_any_element(),
        _ => svg()
            .path(icon.path())
            .size(size)
            .flex_none()
            .text_color(color)
            .into_any_element(),
    }
}
