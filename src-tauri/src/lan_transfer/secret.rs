use super::wire::Identity;
use crate::shell::atomic_write::atomic_write_private;
use std::{fs, io, path::Path, ptr};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
};

pub(super) fn open(path: &Path) -> Result<Identity, String> {
    match fs::read(path) {
        Ok(mut data) => {
            let decrypted = dpapi(&mut data, false).map_err(|_| "无法解锁本机设备密钥")?;
            serde_json::from_slice(decrypted.as_bytes()).map_err(|_| "本机设备密钥已损坏".into())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let identity = Identity::new()?;
            let mut data = serde_json::to_vec(&identity).map_err(|_| "无法生成设备密钥")?;
            let encrypted = dpapi(&mut data, true);
            data.fill(0);
            let encrypted = encrypted.map_err(|_| "无法保护本机设备密钥")?;
            atomic_write_private(path, encrypted.as_bytes()).map_err(|_| "无法保存本机设备密钥")?;
            Ok(identity)
        }
        Err(_) => Err("无法读取本机设备密钥".into()),
    }
}
// DPAPI protects files for the current Windows user without requiring an account in XLink.
fn dpapi(data: &mut [u8], protect: bool) -> io::Result<Blob> {
    if data.is_empty() || data.len() > 64 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid key length",
        ));
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_mut_ptr(),
    };
    let mut output = Blob(CRYPT_INTEGER_BLOB::default());
    let success = unsafe {
        if protect {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output.0,
            )
        } else {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output.0,
            )
        }
    };
    if success != 0 && !output.0.pbData.is_null() {
        Ok(output)
    } else {
        Err(io::Error::last_os_error())
    }
}
struct Blob(CRYPT_INTEGER_BLOB);
impl Blob {
    fn as_bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.0.pbData, self.0.cbData as usize) }
    }
}
impl Drop for Blob {
    fn drop(&mut self) {
        if !self.0.pbData.is_null() {
            unsafe {
                std::ptr::write_bytes(self.0.pbData, 0, self.0.cbData as usize);
                LocalFree(self.0.pbData.cast());
            }
        }
    }
}
