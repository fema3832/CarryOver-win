use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use eframe::egui;
use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, DrawIconEx, DI_NORMAL, HICON};

#[link(name = "shell32")]
extern "system" {
    fn ExtractIconExW(
        file: PCWSTR,
        index: i32,
        large: *mut HICON,
        small: *mut HICON,
        count: u32,
    ) -> u32;
}

use crate::util::expand_percent;

const SIZE: i32 = 32;

pub fn window_icon() -> egui::IconData {
    egui::IconData {
        rgba: include_bytes!("../assets/icon-64.rgba").to_vec(),
        width: 64,
        height: 64,
    }
}

pub fn image(spec: &str) -> Option<egui::ColorImage> {
    let (path, index) = parse_icon_spec(spec)?;
    if !path.is_file() {
        return None;
    }
    let pixels = read_icon(&path, index)?;
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [SIZE as usize, SIZE as usize],
        &pixels,
    ))
}

pub fn parse_icon_spec(raw: &str) -> Option<(PathBuf, i32)> {
    let expanded = expand_percent(raw.trim());
    let text = expanded.trim();
    if text.is_empty() {
        return None;
    }
    let (file, index) = split_spec(text);
    let path = PathBuf::from(file.trim().trim_matches('"'));
    (!path.as_os_str().is_empty()).then_some((path, index))
}

fn split_spec(text: &str) -> (String, i32) {
    if let Some(rest) = text.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            let file = rest[..end].to_string();
            let after = rest[end + 1..].trim().trim_start_matches(',').trim();
            let index = after.parse::<i32>().unwrap_or(0);
            return (file, index);
        }
    }
    if let Some((file, index)) = text.rsplit_once(',') {
        if let Ok(index) = index.trim().parse::<i32>() {
            return (file.trim().trim_matches('"').to_string(), index);
        }
    }
    (text.trim_matches('"').to_string(), 0)
}

fn read_icon(path: &Path, index: i32) -> Option<Vec<u8>> {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let mut large = HICON::default();
        let mut small = HICON::default();
        let _count = ExtractIconExW(PCWSTR(wide.as_ptr()), index, &mut large, &mut small, 1);
        let chosen = if !large.is_invalid() {
            large
        } else if !small.is_invalid() {
            small
        } else {
            return None;
        };
        let pixels = raster(chosen, SIZE);
        if !large.is_invalid() {
            let _ = DestroyIcon(large);
        }
        if !small.is_invalid() && small.0 != large.0 {
            let _ = DestroyIcon(small);
        }
        pixels
    }
}

unsafe fn raster(icon: HICON, size: i32) -> Option<Vec<u8>> {
    let screen = GetDC(None);
    if screen.is_invalid() {
        return None;
    }
    let mem = CreateCompatibleDC(Some(screen));
    if mem.is_invalid() {
        let _ = ReleaseDC(None, screen);
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let dib = match CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
        Ok(dib) if !dib.is_invalid() && !bits.is_null() => dib,
        _ => {
            let _ = DeleteDC(mem);
            let _ = ReleaseDC(None, screen);
            return None;
        }
    };
    let old = SelectObject(mem, HBITMAP(dib.0).into());
    let _ = DrawIconEx(mem, 0, 0, icon, size, size, 0, None, DI_NORMAL);
    let mut pixels = vec![0u8; (size * size * 4) as usize];
    std::ptr::copy_nonoverlapping(bits.cast::<u8>(), pixels.as_mut_ptr(), pixels.len());
    SelectObject(mem, old);
    let _ = DeleteObject(dib.into());
    let _ = DeleteDC(mem);
    let _ = ReleaseDC(None, screen);
    Some(to_rgba(pixels))
}

fn to_rgba(mut pixels: Vec<u8>) -> Vec<u8> {
    let opaque = pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let b = pixel[0];
        let g = pixel[1];
        let r = pixel[2];
        let a = if opaque { 255 } else { pixel[3] };
        if a == 0 {
            pixel.copy_from_slice(&[0, 0, 0, 0]);
            continue;
        }
        pixel[0] = unpremultiply(r, a);
        pixel[1] = unpremultiply(g, a);
        pixel[2] = unpremultiply(b, a);
        pixel[3] = a;
    }
    pixels
}

fn unpremultiply(channel: u8, alpha: u8) -> u8 {
    if alpha == 255 {
        channel
    } else {
        ((u16::from(channel) * 255) / u16::from(alpha)) as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quoted_icon_index() {
        let (path, index) = parse_icon_spec(r#""C:\Program Files\App\app.exe",2"#).expect("spec");
        assert_eq!(path, PathBuf::from(r"C:\Program Files\App\app.exe"));
        assert_eq!(index, 2);
    }

    #[test]
    fn splits_plain_icon_index() {
        let (path, index) = parse_icon_spec(r"C:\App\app.exe,0").expect("spec");
        assert_eq!(path, PathBuf::from(r"C:\App\app.exe"));
        assert_eq!(index, 0);
    }
}
