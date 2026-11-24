//! Read-only recovery of direct JVM launches. A saved PID alone is never an identity.

use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, FILETIME, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    QueryFullProcessImageNameW, WaitForSingleObject,
};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pid: u32,
    creation_time: u64,
    image: PathBuf,
}

fn read_identity(pid: u32, handle: RawHandle) -> io::Result<ProcessIdentity> {
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let mut image = vec![0u16; 32_768];
    let mut length = image.len() as u32;
    // SAFETY: both APIs receive a live process handle and pointers into initialized output buffers.
    let success = unsafe {
        GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) != 0
            && QueryFullProcessImageNameW(handle, 0, image.as_mut_ptr(), &mut length) != 0
    };
    if !success {
        return Err(io::Error::last_os_error());
    }
    let image = PathBuf::from(std::ffi::OsString::from_wide(&image[..length as usize]));
    Ok(ProcessIdentity {
        pid,
        creation_time: (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime),
        image,
    })
}

impl ProcessIdentity {
    fn is_java(&self) -> bool {
        self.creation_time != 0
            && self.image.file_name().is_some_and(|name| {
                name.eq_ignore_ascii_case("java.exe") || name.eq_ignore_ascii_case("javaw.exe")
            })
    }

    pub(super) fn capture(child: &tokio::process::Child) -> io::Result<Option<Self>> {
        let Some((pid, handle)) = child.id().zip(child.raw_handle()) else {
            return Ok(None);
        };
        let identity = read_identity(pid, handle)?;
        Ok(identity.is_java().then_some(identity))
    }

    pub fn observe(&self) -> io::Result<Option<ObservedProcess>> {
        if self.pid == 0 || !self.is_java() {
            return Ok(None);
        }
        // SAFETY: the returned handle is owned by us on success. We request no termination rights.
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                self.pid,
            )
        };
        if handle.is_null() {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
                Ok(None)
            } else {
                Err(error)
            };
        }
        // SAFETY: the just-opened handle is unique and is closed by OwnedHandle exactly once.
        let process = ObservedProcess(unsafe { OwnedHandle::from_raw_handle(handle) });
        if !process.is_running()? || read_identity(self.pid, process.0.as_raw_handle())? != *self {
            return Ok(None);
        }
        Ok(Some(process))
    }
}

/// Observes the same kernel process object even if its numeric PID is later recycled.
pub struct ObservedProcess(OwnedHandle);

impl ObservedProcess {
    fn is_running(&self) -> io::Result<bool> {
        // SAFETY: the process handle stays valid for the duration of this non-blocking call.
        match unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => Ok(true),
            WAIT_OBJECT_0 => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }

    pub async fn wait(self) -> io::Result<()> {
        while self.is_running()? {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_rejects_wrappers_and_uninitialized_records() {
        let mut identity = ProcessIdentity {
            pid: 42,
            creation_time: 0,
            image: r"C:\java\bin\javaw.exe".into(),
        };
        assert!(!identity.is_java());
        identity.creation_time = 123;
        assert!(identity.is_java());
        identity.image = r"C:\Windows\System32\cmd.exe".into();
        assert!(identity.observe().unwrap().is_none());
    }
}
