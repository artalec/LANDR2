//! Захват экрана: снимок RGBA → (опционально) уменьшение → JPEG.
//!
//! Платформенная часть спрятана в `platform`. На Windows/macOS используется
//! крейт `xcap`. На прочих ОС модуль собирается как заглушка, чтобы код можно
//! было проверять `cargo check` на любой машине.

use anyhow::{anyhow, Result};
use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageEncoder};

/// Один готовый к отправке кадр.
pub struct Grab {
    pub width: u32,
    pub height: u32,
    /// JPEG-данные.
    pub jpeg: Vec<u8>,
    /// Дешёвый «отпечаток» содержимого: нужен, чтобы не гнать одинаковые кадры.
    pub sig: u64,
}

pub struct Capturer {
    inner: platform::Capturer,
    rgb: Vec<u8>,
}

impl Capturer {
    pub fn new() -> Result<Self> {
        Ok(Self {
            inner: platform::Capturer::new()?,
            rgb: Vec::new(),
        })
    }

    /// Размер экрана в пикселях. Если ОС не отдаёт размер напрямую —
    /// определяем его по первому снятому кадру.
    pub fn size(&mut self) -> (u32, u32) {
        let (w, h) = self.inner.size();
        if w > 0 && h > 0 {
            return (w, h);
        }
        match self.inner.grab_rgba() {
            Ok((w, h, _)) => (w, h),
            Err(_) => (0, 0),
        }
    }

    /// Снять кадр, привести к ширине не больше `max_width`, сжать в JPEG.
    pub fn grab(&mut self, max_width: u32, quality: u8) -> Result<Grab> {
        let (sw, sh, rgba) = self.inner.grab_rgba()?;
        if sw == 0 || sh == 0 || rgba.len() < (sw as usize * sh as usize * 4) {
            return Err(anyhow!("capturer returned empty frame"));
        }
        let sig = signature(&rgba);

        // Целевой размер: не апскейлим, только уменьшаем.
        let (dw, dh) = target_size(sw, sh, max_width);

        self.rgb.clear();
        self.rgb.reserve(dw as usize * dh as usize * 3);
        scale_rgba_to_rgb(&rgba, sw, sh, dw, dh, &mut self.rgb);

        let mut jpeg = Vec::with_capacity(dw as usize * dh as usize / 8);
        let q = quality.clamp(10, 95);
        let enc = JpegEncoder::new_with_quality(&mut jpeg, q);
        enc.write_image(&self.rgb, dw, dh, ExtendedColorType::Rgb8)
            .map_err(|e| anyhow!("jpeg encode: {e}"))?;

        Ok(Grab {
            width: dw,
            height: dh,
            jpeg,
            sig,
        })
    }
}

/// Быстрый отпечаток: сэмплируем ~4096 точек содержимого (FNV-1a).
pub fn signature(rgba: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let step = (rgba.len() / 4096).max(4) & !3;
    let mut i = 0;
    while i < rgba.len() {
        h ^= rgba[i] as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
        i += step;
    }
    h
}

pub fn target_size(sw: u32, sh: u32, max_width: u32) -> (u32, u32) {
    if max_width == 0 || sw <= max_width || sh == 0 {
        return (sw.max(1), sh.max(1));
    }
    let dw = max_width;
    let dh = ((sh as u64 * dw as u64) / sw as u64).max(1) as u32;
    (dw, dh)
}

/// Уменьшение RGBA → RGB усреднением по блоку (быстро, без внешних зависимостей).
fn scale_rgba_to_rgb(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32, out: &mut Vec<u8>) {
    if sw == dw && sh == dh {
        let n = sw as usize * sh as usize * 4;
        out.extend(src[..n].chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
        return;
    }
    for dy in 0..dh {
        let y0 = (dy as u64 * sh as u64 / dh as u64) as u32;
        let y1 = (((dy as u64 + 1) * sh as u64 / dh as u64) as u32)
            .max(y0 + 1)
            .min(sh);
        for dx in 0..dw {
            let x0 = (dx as u64 * sw as u64 / dw as u64) as u32;
            let x1 = (((dx as u64 + 1) * sw as u64 / dw as u64) as u32)
                .max(x0 + 1)
                .min(sw);
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            for y in y0..y1 {
                let row = y as usize * sw as usize;
                for x in x0..x1 {
                    let i = (row + x as usize) * 4;
                    r += src[i] as u32;
                    g += src[i + 1] as u32;
                    b += src[i + 2] as u32;
                    n += 1;
                }
            }
            let n = n.max(1);
            out.push((r / n) as u8);
            out.push((g / n) as u8);
            out.push((b / n) as u8);
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub fn supported() -> bool {
    true
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn supported() -> bool {
    false
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
mod platform {
    use super::*;

    pub struct Capturer {
        monitor: xcap::Monitor,
    }

    impl Capturer {
        pub fn new() -> Result<Self> {
            let mut monitors = xcap::Monitor::all().map_err(|e| anyhow!("list monitors: {e}"))?;
            if monitors.is_empty() {
                return Err(anyhow!("no displays found"));
            }
            // Берём основной монитор, иначе первый попавшийся.
            let idx = monitors
                .iter()
                .position(|m| m.is_primary().unwrap_or(false))
                .unwrap_or(0);
            let monitor = monitors.swap_remove(idx);
            Ok(Self { monitor })
        }

        pub fn size(&self) -> (u32, u32) {
            let w = self.monitor.width().unwrap_or(0);
            let h = self.monitor.height().unwrap_or(0);
            (w, h)
        }

        /// Возвращает (ширина, высота, RGBA-буфер).
        /// Работаем через `dimensions()`/`into_raw()`, чтобы не зависеть от
        /// конкретной версии крейта `image`, которую использует `xcap`.
        pub fn grab_rgba(&mut self) -> Result<(u32, u32, Vec<u8>)> {
            let img = self
                .monitor
                .capture_image()
                .map_err(|e| anyhow!("capture failed: {e}"))?;
            let (w, h) = img.dimensions();
            let raw: Vec<u8> = img.into_raw();
            Ok((w, h, raw))
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod platform {
    use super::*;

    pub struct Capturer;

    impl Capturer {
        pub fn new() -> Result<Self> {
            Err(anyhow!(
                "захват экрана поддерживается только на Windows и macOS"
            ))
        }
        pub fn size(&self) -> (u32, u32) {
            (0, 0)
        }
        pub fn grab_rgba(&mut self) -> Result<(u32, u32, Vec<u8>)> {
            Err(anyhow!("unsupported platform"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_keeps_aspect() {
        assert_eq!(target_size(3840, 2160, 1920), (1920, 1080));
        assert_eq!(target_size(1280, 800, 1920), (1280, 800));
        assert_eq!(target_size(1000, 1000, 0), (1000, 1000));
    }

    #[test]
    fn scale_works() {
        let src = vec![255u8; 4 * 4 * 4];
        let mut out = Vec::new();
        scale_rgba_to_rgb(&src, 4, 4, 2, 2, &mut out);
        assert_eq!(out.len(), 2 * 2 * 3);
        assert!(out.iter().all(|v| *v == 255));
    }

    #[test]
    fn signature_changes() {
        let a = vec![0u8; 64 * 64 * 4];
        let mut b = a.clone();
        assert_eq!(signature(&a), signature(&b));
        b[100] = 9;
        // Изменения в сэмплируемых точках должны менять отпечаток.
        assert_ne!(signature(&vec![7u8; 64 * 64 * 4]), signature(&b));
    }
}
