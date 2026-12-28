// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! Enhanced Metafiles (EMF) as pictures: Office documents embed diagrams and screenshots as
//! vector metafiles, which Windows draws and the `image` crate cannot decode (it knows no EMF).
//! GDI plays the metafile into a 32-bit bitmap here, on white paper, as Office prints it.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteEnhMetaFile, DeleteObject, ENHMETAHEADER, GdiFlush, GetEnhMetaFileHeader,
    HENHMETAFILE, PlayEnhMetaFile, SelectObject, SetEnhMetaFileBits,
};

/// Draws metafile `emf` into an RGBA bitmap whose longest side is at most `max_side` (its own
/// bounds, scaled to fit, never enlarged), on white. `None` when Windows can't read it.
pub fn rasterize(emf: &[u8], max_side: u32) -> Option<image::RgbaImage> {
    if max_side == 0 {
        return None;
    }
    // SAFETY: the system copies the caller's metafile bytes; the handle is deleted below
    // however this goes.
    let handle: HENHMETAFILE = unsafe { SetEnhMetaFileBits(emf) };
    if handle.is_invalid() {
        return None;
    }
    let drawn = draw(handle, max_side);
    // SAFETY: the handle was made above, and nothing uses it after this.
    let _ = unsafe { DeleteEnhMetaFile(Some(handle)) };
    drawn
}

/// Draws the metafile `handle` at the size that fits `max_side`.
fn draw(handle: HENHMETAFILE, max_side: u32) -> Option<image::RgbaImage> {
    let mut header = ENHMETAHEADER::default();
    // SAFETY: the handle is a metafile, and the header is a valid out buffer of its own size.
    let written = unsafe {
        GetEnhMetaFileHeader(
            handle,
            std::mem::size_of::<ENHMETAHEADER>() as u32,
            Some(&raw mut header),
        )
    };
    if written == 0 {
        return None;
    }
    // The bounds are in the reference device's pixels.
    let natural_w = (header.rclBounds.right - header.rclBounds.left).max(1);
    let natural_h = (header.rclBounds.bottom - header.rclBounds.top).max(1);
    let max = max_side as f32;
    let scale = (max / natural_w as f32).min(max / natural_h as f32).min(1.);
    let width = ((natural_w as f32 * scale).round() as i32).max(1);
    let height = ((natural_h as f32 * scale).round() as i32).max(1);

    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: a 32-bit top-down DIB as `info` describes it, with no DC of its own; `bits` is a
    // valid out pointer.
    let Ok(bitmap) = (unsafe {
        CreateDIBSection(
            None,
            &raw const info,
            DIB_RGB_COLORS,
            &raw mut bits,
            None,
            0,
        )
    }) else {
        return None;
    };
    // SAFETY: a memory DC of this thread, deleted before returning.
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        // SAFETY: the bitmap was made above and nothing uses it.
        let _ = unsafe { DeleteObject(bitmap.into()) };
        return None;
    }
    // SAFETY: the DC is this thread's, and the bitmap is the DIB made above.
    let previous = unsafe { SelectObject(dc, bitmap.into()) };
    let mut drawn = None;
    if !bits.is_null() {
        // SAFETY: bits points to width * height * 4 bytes, the DIB's own pixel buffer.
        let pixels = unsafe {
            std::slice::from_raw_parts_mut(bits.cast::<u8>(), (width * height * 4) as usize)
        };
        // White paper under the drawing, which a metafile expects.
        pixels.fill(0xFF);
        let area = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        // SAFETY: the DC is valid with the DIB selected, and the metafile handle is live.
        if unsafe { PlayEnhMetaFile(dc, handle, &raw const area) }.as_bool() {
            // SAFETY: waits for GDI to finish writing the DIB before it is read.
            let _ = unsafe { GdiFlush() };
            // The DIB is BGRA, the picture RGBA. GDI leaves alpha 0 where it drew; what it drew
            // is over the white paper filled above, so all of it is opaque.
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
                pixel[3] = 255;
            }
            drawn = image::RgbaImage::from_raw(
                width.cast_unsigned(),
                height.cast_unsigned(),
                pixels.to_vec(),
            );
        }
    }
    // SAFETY: puts the DC's original object back.
    let _ = unsafe { SelectObject(dc, previous) };
    // SAFETY: the bitmap was made above, and nothing uses it any more.
    let _ = unsafe { DeleteObject(bitmap.into()) };
    // SAFETY: the DC was made above, and nothing uses it any more.
    unsafe {
        let _ = DeleteDC(dc);
    }
    drawn
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Gdi::{
        CloseEnhMetaFile, CreateEnhMetaFileW, CreateSolidBrush, GetEnhMetaFileBits, Rectangle,
    };

    /// A metafile GDI itself records (a solid rectangle) draws back as that rectangle, its
    /// colors right way round, no larger than asked.
    #[test]
    fn a_metafile_draws_its_picture() {
        // 200 red, 100 green, 30 blue.
        let color = COLORREF(0x001E_64C8);
        let frame = RECT {
            left: 0,
            top: 0,
            right: 1000,
            bottom: 1000,
        };
        // SAFETY: GDI objects of this thread, each deleted below.
        let reference = unsafe { CreateCompatibleDC(None) };
        assert!(!reference.is_invalid(), "a reference DC");
        // SAFETY: a metafile recorded into the reference DC, closed below.
        let recording =
            unsafe { CreateEnhMetaFileW(Some(reference), None, Some(&raw const frame), None) };
        assert!(!recording.is_invalid(), "a metafile to record into");
        // SAFETY: a solid brush of this thread, deleted below.
        let brush = unsafe { CreateSolidBrush(color) };
        // SAFETY: both handles are live; the brush is put back below.
        let previous = unsafe { SelectObject(recording, brush.into()) };
        // SAFETY: the recording DC is live.
        let _ = unsafe { Rectangle(recording, 0, 0, 1000, 1000) };
        // SAFETY: puts back what the DC had before the brush.
        unsafe { SelectObject(recording, previous) };
        // SAFETY: closes the recording; the handle below is the metafile it made.
        let handle = unsafe { CloseEnhMetaFile(recording) };
        // SAFETY: asks the metafile's size, then reads it into a buffer of that size.
        let size = unsafe { GetEnhMetaFileBits(handle, None) };
        let mut bytes = vec![0; size as usize];
        // SAFETY: the buffer is the size just asked for.
        let copied = unsafe { GetEnhMetaFileBits(handle, Some(&mut bytes)) };
        assert_eq!(copied, size);
        // SAFETY: the metafile handle was made above, and nothing uses it after.
        let _ = unsafe { DeleteEnhMetaFile(Some(handle)) };
        // SAFETY: the brush was made above, and is selected in nowhere now.
        let _ = unsafe { DeleteObject(brush.into()) };
        // SAFETY: the reference DC was made above, and nothing uses it after.
        let _ = unsafe { DeleteDC(reference) };

        let drawn = rasterize(&bytes, 100).expect("the metafile draws");
        assert!(
            drawn.width() <= 100 && drawn.height() <= 100,
            "no larger than asked: {:?}",
            drawn.dimensions()
        );
        assert_eq!(drawn.width(), 100);
        assert_eq!(drawn.height(), 100);
        let center = drawn.get_pixel(50, 50);
        assert_eq!(center.0, [200, 100, 30, 255], "the rectangle's own color");
    }

    /// Bytes that aren't a metafile draw nothing, rather than failing.
    #[test]
    fn what_is_not_a_metafile_draws_nothing() {
        assert!(rasterize(b"not a picture", 1200).is_none());
        assert!(rasterize(&[], 1200).is_none());
        assert!(rasterize(b"not a picture", 0).is_none());
    }
}
