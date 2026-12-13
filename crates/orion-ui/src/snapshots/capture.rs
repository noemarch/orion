//! Foreground-window capture (Windows) and the pure PNG encode seam.
//!
//! The capture route used here is the `windows-sys` one: `GetForegroundWindow`
//! finds the focused window, a memory DC plus a 32-bpp DIB section is
//! transferred with `BitBlt` from the window's DC, `GetDIBits` reads the
//! BGRA bytes, and the pure [`encode_png`] seam turns RGBA into a PNG.

/// A captured window: RGBA bytes plus the pixel size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedWindow {
    pub rgba: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

/// Why a capture could not be produced.
#[derive(Debug)]
pub enum CaptureError {
    /// There is no foreground window.
    NoForegroundWindow,
    /// The window rectangle could not be read.
    BadWindowRect,
    /// The window rect was empty.
    EmptyWindow,
    /// The pixel transfer failed.
    TransferFailed,
    /// The PNG encode failed.
    Encode(EncodeError),
}

/// Why the PNG encode seam could not run.
#[derive(Debug)]
pub enum EncodeError {
    /// `rgba` does not hold exactly `width * height * 4` bytes.
    BadRgbaLength,
    /// The buffer could not become a `RgbaImage`.
    BadDimensions,
    /// The encoder failed.
    EncodeFailed,
}

/// Captures the foreground window as RGBA bytes. Windows only.
#[cfg(windows)]
pub fn capture_foreground_window() -> Result<CapturedWindow, CaptureError> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDIBits, GetWindowDC,
        SelectObject, SRCCOPY,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect};

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return Err(CaptureError::NoForegroundWindow);
        }
        // Validate the window through the windows-capture helper.
        let window = windows_capture::window::Window::from_raw_hwnd(hwnd);
        if !window.is_valid() {
            return Err(CaptureError::EmptyWindow);
        }
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return Err(CaptureError::BadWindowRect);
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if width <= 0 || height <= 0 {
            return Err(CaptureError::EmptyWindow);
        }

        let window_dc = GetWindowDC(hwnd);
        let mem_dc = CreateCompatibleDC(std::ptr::null_mut());
        // A 32-bpp, bottom-up DIB section sized to the window rect.
        let mut bmi: windows_sys::Win32::Graphics::Gdi::BITMAPINFO = std::mem::zeroed();
        let mut header: windows_sys::Win32::Graphics::Gdi::BITMAPINFOHEADER = std::mem::zeroed();
        header.biSize = 40;
        header.biWidth = width;
        header.biHeight = height;
        header.biPlanes = 1;
        header.biBitCount = 32;
        bmi.bmiHeader = header;
        let hbitmap = CreateDIBSection(
            mem_dc,
            &bmi,
            windows_sys::Win32::Graphics::Gdi::DIB_RGB_COLORS,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        );
        if hbitmap.is_null() {
            return Err(CaptureError::TransferFailed);
        }
        // The DIB section is the destination of the copy.
        let _ = SelectObject(mem_dc, hbitmap);
        // Copy the window's client area into the memory DC.
        let copied = windows_sys::Win32::Graphics::Gdi::BitBlt(
            mem_dc, 0, 0, width, height, window_dc, 0, 0, SRCCOPY,
        );
        if copied == 0 {
            return Err(CaptureError::TransferFailed);
        }
        // Read the DIB bits: BGRA, bottom-up rows.
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        let mut read_info = bmi;
        let read = GetDIBits(
            mem_dc,
            hbitmap,
            0,
            height as u32,
            pixels.as_mut_ptr() as *mut std::ffi::c_void,
            &mut read_info,
            0,
        );
        if read <= 0 {
            return Err(CaptureError::TransferFailed);
        }
        let _ = DeleteObject(hbitmap);
        let _ = DeleteDC(mem_dc);
        // BGRA bottom-up -> RGBA top-down.
        let mut rgba = vec![0u8; pixels.len()];
        for y in 0..height as usize {
            let src_y = height as usize - 1 - y;
            for x in 0..width as usize {
                let src = (src_y * width as usize + x) * 4;
                let dst = (y * width as usize + x) * 4;
                rgba[dst] = pixels[src + 2];
                rgba[dst + 1] = pixels[src + 1];
                rgba[dst + 2] = pixels[src];
                rgba[dst + 3] = pixels[src + 3];
            }
        }
        Ok(CapturedWindow {
            rgba,
            width: width as usize,
            height: height as usize,
        })
    }
}

/// Encodes `rgba` (width*height*4 bytes) as a PNG. Pure seam, testable.
#[cfg(windows)]
pub fn encode_png(rgba: &[u8], width: usize, height: usize) -> Result<Vec<u8>, EncodeError> {
    use image::{DynamicImage, RgbaImage};

    if rgba.len() != width.saturating_mul(height).saturating_mul(4) {
        return Err(EncodeError::BadRgbaLength);
    }
    let (width, height) = (
        u32::try_from(width).map_err(|_| EncodeError::BadDimensions)?,
        u32::try_from(height).map_err(|_| EncodeError::BadDimensions)?,
    );
    let image = DynamicImage::ImageRgba8(
        RgbaImage::from_raw(width, height, rgba.to_vec()).ok_or(EncodeError::BadDimensions)?,
    );
    let mut out = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|_| EncodeError::EncodeFailed)?;
    Ok(out.into_inner())
}

/// Captures the foreground window and encodes it as a PNG. Windows only.
#[cfg(windows)]
pub fn capture_foreground_window_png() -> Result<Vec<u8>, CaptureError> {
    let captured = capture_foreground_window()?;
    encode_png(&captured.rgba, captured.width, captured.height).map_err(CaptureError::Encode)
}

// Non-Windows stub: a typed unsupported error.
#[cfg(not(windows))]
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct UnsupportedError;

#[cfg(not(windows))]
pub fn capture_foreground_window() -> Result<CapturedWindow, UnsupportedError> {
    Err(UnsupportedError)
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_png_writes_png_magic_bytes_on_a_small_buffer() {
        let rgba = vec![0u8; 4 * 2 * 2];
        let png = encode_png(&rgba, 2, 2).expect("encode");
        assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n", "the PNG signature");
    }

    #[test]
    fn encode_png_rejects_a_rgba_buffer_with_the_wrong_length() {
        let err = encode_png(&[0u8; 4], 2, 2).expect_err("wrong length");
        assert!(matches!(err, EncodeError::BadRgbaLength));
    }
}
