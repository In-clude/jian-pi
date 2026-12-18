use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

pub fn integrity_rid_for_pid(pid: u32) -> Option<u32> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            CloseHandle(process);
            return None;
        }

        let mut length = 0u32;
        GetTokenInformation(
            token,
            TokenIntegrityLevel,
            std::ptr::null_mut(),
            0,
            &mut length,
        );
        let mut buffer = vec![0u8; length as usize];
        let ok = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            buffer.as_mut_ptr() as *mut _,
            length,
            &mut length,
        );

        let mut rid = None;
        if ok != 0 {
            let label = &*(buffer.as_ptr() as *const TOKEN_MANDATORY_LABEL);
            let sid = label.Label.Sid;
            let count = *GetSidSubAuthorityCount(sid);
            if count > 0 {
                rid = Some(*GetSidSubAuthority(sid, (count - 1) as u32));
            }
        }

        CloseHandle(token);
        CloseHandle(process);
        rid
    }
}

pub fn current_rid() -> Option<u32> {
    integrity_rid_for_pid(unsafe { GetCurrentProcessId() })
}

pub fn shell_rid() -> Option<u32> {
    unsafe {
        let hwnd = GetShellWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        integrity_rid_for_pid(pid)
    }
}

pub const MEDIUM_RID: u32 = 0x2000;

pub fn label(rid: u32) -> &'static str {
    match rid {
        0x0000 => "Untrusted",
        0x1000 => "Low",
        0x2000 => "Medium",
        0x2100 => "MediumPlus",
        0x3000 => "High",
        0x4000 => "System",
        0x5000 => "Protected",
        _ => "Unknown",
    }
}

pub fn current_is_low() -> bool {
    current_rid().is_some_and(|rid| rid < MEDIUM_RID)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_matches_mandatory_rid_constants() {
        assert_eq!(label(0x0000), "Untrusted");
        assert_eq!(label(0x1000), "Low");
        assert_eq!(label(MEDIUM_RID), "Medium");
        assert_eq!(label(0x2100), "MediumPlus");
        assert_eq!(label(0x3000), "High");
        assert_eq!(label(0x4000), "System");
        assert_eq!(label(0x5000), "Protected");
    }
}
