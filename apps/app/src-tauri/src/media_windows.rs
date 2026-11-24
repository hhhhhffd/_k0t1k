//! Native Windows actions for paths already validated by the media backend.
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::{CF_HDROP, DROPEFFECT_COPY, DROPEFFECT_MOVE};
use windows_sys::Win32::UI::Shell::{
    DROPFILES, OAIF_ALLOW_REGISTRATION, OAIF_EXEC, OPENASINFO, SHOpenWithDialog,
};

fn wide_path(path: &Path) -> Result<Vec<u16>, String> {
    let mut value: Vec<u16> = path.as_os_str().encode_wide().collect();
    // std::fs::canonicalize returns extended paths, which Shell UI does not consistently accept.
    let prefix: Vec<u16> = r"\\?\".encode_utf16().collect();
    let unc: Vec<u16> = r"UNC\".encode_utf16().collect();
    if value.starts_with(&prefix) {
        value.drain(..prefix.len());
        if value.starts_with(&unc) {
            value.splice(..unc.len(), [b'\\' as u16, b'\\' as u16]);
        }
    }
    if value.is_empty() || value.len() >= 32767 || value.contains(&0) {
        return Err("invalid media path length".into());
    }
    value.push(0);
    Ok(value)
}

pub fn open_with(hwnd: HWND, path: &Path) -> Result<(), String> {
    let path = wide_path(path)?;
    let info = OPENASINFO {
        pcszFile: path.as_ptr(),
        pcszClass: null(),
        oaifInFlags: OAIF_ALLOW_REGISTRATION | OAIF_EXEC,
    };
    let result = unsafe { SHOpenWithDialog(hwnd, &info) };
    if result < 0 {
        return Err(format!("Open with failed: HRESULT {result:#x}"));
    }
    Ok(())
}

struct Global(HGLOBAL);
impl Drop for Global {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                GlobalFree(self.0);
            }
        }
    }
}
impl Global {
    fn new(size: usize) -> Result<Self, String> {
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, size) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(Self(handle))
    }
    fn write(&self, data: &[u8]) -> Result<(), String> {
        let ptr = unsafe { GlobalLock(self.0) };
        if ptr.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast(), data.len());
            GlobalUnlock(self.0);
        }
        Ok(())
    }
    fn transfer(&mut self, format: u32) -> Result<(), String> {
        if unsafe { SetClipboardData(format, self.0) }.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        self.0 = null_mut();
        Ok(())
    }
}
struct Clipboard;
impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

/// A top-down BITMAPV5HEADER with explicit BGRA masks preserves the image alpha channel.
pub fn clipboard_image(hwnd: HWND, rgba: &[u8], width: u32, height: u32) -> Result<(), String> {
    const HEADER: usize = 124;
    const CF_DIBV5: u32 = 17;
    let mut dib = vec![0u8; HEADER + rgba.len()];
    dib[0..4].copy_from_slice(&(HEADER as u32).to_le_bytes());
    dib[4..8].copy_from_slice(&(width as i32).to_le_bytes());
    dib[8..12].copy_from_slice(&(-(height as i32)).to_le_bytes());
    dib[12..14].copy_from_slice(&1u16.to_le_bytes());
    dib[14..16].copy_from_slice(&32u16.to_le_bytes());
    dib[16..20].copy_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS
    dib[20..24].copy_from_slice(&(rgba.len() as u32).to_le_bytes());
    dib[40..44].copy_from_slice(&0x00ff0000u32.to_le_bytes());
    dib[44..48].copy_from_slice(&0x0000ff00u32.to_le_bytes());
    dib[48..52].copy_from_slice(&0x000000ffu32.to_le_bytes());
    dib[52..56].copy_from_slice(&0xff000000u32.to_le_bytes());
    dib[56..60].copy_from_slice(&0x73524742u32.to_le_bytes()); // LCS_sRGB
    for (src, dst) in rgba.chunks_exact(4).zip(dib[HEADER..].chunks_exact_mut(4)) {
        dst.copy_from_slice(&[src[2], src[1], src[0], src[3]]);
    }
    let mut data = Global::new(dib.len())?;
    data.write(&dib)?;
    if unsafe { OpenClipboard(hwnd) } == 0 { return Err(std::io::Error::last_os_error().to_string()); }
    let _clipboard = Clipboard;
    if unsafe { EmptyClipboard() } == 0 { return Err(std::io::Error::last_os_error().to_string()); }
    if let Err(error) = data.transfer(CF_DIBV5) {
        unsafe { EmptyClipboard(); }
        return Err(error);
    }
    Ok(())
}

pub fn clipboard(hwnd: HWND, path: &Path, cut: bool) -> Result<(), String> {
    let path = wide_path(path)?;
    let header_size = std::mem::size_of::<DROPFILES>();
    let mut bytes = vec![0u8; header_size + (path.len() + 1) * 2];
    let header = DROPFILES {
        pFiles: header_size as u32,
        pt: Default::default(),
        fNC: 0,
        fWide: 1,
    };
    unsafe {
        std::ptr::write_unaligned(bytes.as_mut_ptr().cast::<DROPFILES>(), header);
    }
    for (index, unit) in path.iter().enumerate() {
        bytes[header_size + index * 2..header_size + index * 2 + 2]
            .copy_from_slice(&unit.to_le_bytes());
    }
    let mut files = Global::new(bytes.len())?;
    files.write(&bytes)?;
    let mut effect = Global::new(4)?;
    effect.write(
        &(if cut {
            DROPEFFECT_MOVE
        } else {
            DROPEFFECT_COPY
        })
        .to_le_bytes(),
    )?;
    let format: Vec<u16> = "Preferred DropEffect\0".encode_utf16().collect();
    let format = unsafe { RegisterClipboardFormatW(format.as_ptr()) };
    if format == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    if unsafe { OpenClipboard(hwnd) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let _clipboard = Clipboard;
    if unsafe { EmptyClipboard() } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    if let Err(error) = effect
        .transfer(format)
        .and_then(|()| files.transfer(CF_HDROP as u32))
    {
        unsafe {
            EmptyClipboard();
        }
        return Err(error);
    }
    Ok(())
}
