use std::path::{Path, PathBuf};

#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
fn to_wide_null(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

pub struct SingletonGuard {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
}

impl SingletonGuard {
    #[cfg(windows)]
    pub fn acquire() -> Result<Self, String> {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows_sys::Win32::System::Threading::CreateMutexW;

        let name = to_wide_null(std::ffi::OsStr::new("Global\\EasyAudioConverter_Mutex"));
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Ok(Self { handle });
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_ALREADY_EXISTS {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(handle);
            }
            return Err("程式已經在執行中，請勿重複開啟！".to_string());
        }
        Ok(Self { handle })
    }

    #[cfg(not(windows))]
    pub fn acquire() -> Result<Self, String> {
        Ok(Self {})
    }
}

#[cfg(windows)]
impl Drop for SingletonGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.handle);
            }
        }
    }
}

pub fn prevent_sleep() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Power::{
            SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
        };
        SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
    }
}

pub fn allow_sleep() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS};
        SetThreadExecutionState(ES_CONTINUOUS);
    }
}

pub fn check_disk_space(target_dir: &Path, required_bytes: u64) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let wide = to_wide_null(target_dir.as_os_str());
        let mut free_bytes: u64 = 0;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_bytes as *mut u64,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok != 0 {
            return free_bytes >= required_bytes;
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = (target_dir, required_bytes);
        true
    }
}

/// Copies creation, access, and modification timestamps from `src` to `dst`.
pub fn copy_file_times(src: &Path, dst: &Path) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, GetFileTime, SetFileTime, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ,
            FILE_SHARE_READ, FILE_WRITE_ATTRIBUTES, OPEN_EXISTING,
        };

        let src_w = to_wide_null(src.as_os_str());
        let src_h = CreateFileW(
            src_w.as_ptr(),
            FILE_GENERIC_READ,
            FILE_SHARE_READ,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        );
        if src_h == INVALID_HANDLE_VALUE {
            return;
        }

        let mut ctime = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut atime = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut mtime = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let got = GetFileTime(src_h, &mut ctime, &mut atime, &mut mtime);
        CloseHandle(src_h);
        if got == 0 {
            return;
        }

        let dst_w = to_wide_null(dst.as_os_str());
        let dst_h = CreateFileW(
            dst_w.as_ptr(),
            FILE_WRITE_ATTRIBUTES,
            0,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        );
        if dst_h == INVALID_HANDLE_VALUE {
            return;
        }
        SetFileTime(dst_h, &ctime, &atime, &mtime);
        CloseHandle(dst_h);
    }
    #[cfg(not(windows))]
    {
        let _ = (src, dst);
    }
}

pub fn show_toast(title: &str, message: &str) {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let esc = |s: &str| s.replace('"', "`\"").replace('$', "`$");
        let ps_script = format!(
            r#"[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null
$template = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02)
$texts = $template.GetElementsByTagName("text")
$texts[0].AppendChild($template.CreateTextNode("{}")) > $null
$texts[1].AppendChild($template.CreateTextNode("{}")) > $null
$toast = [Windows.UI.Notifications.ToastNotification]::new($template)
$notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier("影音轉檔工具")
$notifier.Show($toast)"#,
            esc(title),
            esc(message)
        );
        let _ = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps_script])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        unsafe {
            windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(0);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (title, message);
    }
}

pub fn get_desktop_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(p) = read_windows_desktop_registry() {
            return p;
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            return PathBuf::from(profile).join("Desktop");
        }
    }
    std::env::var("HOME")
        .map(|h| PathBuf::from(h).join("Desktop"))
        .unwrap_or_else(|_| PathBuf::from("."))
}

#[cfg(windows)]
fn read_windows_desktop_registry() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    };

    let subkey = to_wide_null(std::ffi::OsStr::new(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders",
    ));
    let val_name = to_wide_null(std::ffi::OsStr::new("Desktop"));
    let mut hkey: HKEY = std::ptr::null_mut();

    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let mut size = (buf.len() * 2) as u32;
        let res = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut u8,
            &mut size,
        );
        RegCloseKey(hkey);
        if res != 0 {
            return None;
        }
        let len = (size as usize / 2).saturating_sub(1);
        let raw = String::from_utf16_lossy(&buf[..len]);
        let expanded = if raw.contains("%USERPROFILE%") {
            let profile = std::env::var("USERPROFILE").unwrap_or_default();
            raw.replace("%USERPROFILE%", &profile)
        } else {
            raw
        };
        if expanded.is_empty() {
            None
        } else {
            Some(PathBuf::from(expanded))
        }
    }
}
