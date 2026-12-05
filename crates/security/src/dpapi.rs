use allmount_core::{AllmountError, Result};
use std::path::Path;

#[cfg(windows)]
mod imp {
    use allmount_core::{AllmountError, Result};
    use std::ptr;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    pub fn protect_bytes(plaintext: &[u8]) -> Result<Vec<u8>> {
        if plaintext.is_empty() {
            return Ok(Vec::new());
        }
        let mut input = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(plaintext.len())
                .map_err(|_| AllmountError::Security("secret too large for DPAPI".into()))?,
            pbData: plaintext.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };

        // SAFETY: input points to valid slice memory for the duration of CryptProtectData;
        // output buffer is allocated by Windows and freed via LocalFree below.
        let ok = unsafe {
            CryptProtectData(
                &mut input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };

        if let Err(err) = ok {
            return Err(AllmountError::Security(format!(
                "DPAPI CryptProtectData failed: {err}"
            )));
        }

        let bytes = unsafe {
            let slice = std::slice::from_raw_parts(output.pbData, output.cbData as usize);
            let vec = slice.to_vec();
            let _ = LocalFree(Some(HLOCAL(output.pbData as *mut core::ffi::c_void)));
            vec
        };
        Ok(bytes)
    }

    pub fn unprotect_bytes(ciphertext: &[u8]) -> Result<Vec<u8>> {
        if ciphertext.is_empty() {
            return Ok(Vec::new());
        }
        let mut input = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(ciphertext.len())
                .map_err(|_| AllmountError::Security("ciphertext too large for DPAPI".into()))?,
            pbData: ciphertext.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };

        // SAFETY: input points to valid slice memory; output is freed via LocalFree below.
        let ok = unsafe {
            CryptUnprotectData(
                &mut input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };

        if let Err(err) = ok {
            return Err(AllmountError::Security(format!(
                "DPAPI CryptUnprotectData failed: {err}"
            )));
        }

        let bytes = unsafe {
            let slice = std::slice::from_raw_parts(output.pbData, output.cbData as usize);
            let vec = slice.to_vec();
            let _ = LocalFree(Some(HLOCAL(output.pbData as *mut core::ffi::c_void)));
            vec
        };
        Ok(bytes)
    }
}

#[cfg(not(windows))]
mod imp {
    use allmount_core::{AllmountError, Result};

    pub fn protect_bytes(_plaintext: &[u8]) -> Result<Vec<u8>> {
        Err(AllmountError::Platform(
            "DPAPI is only available on Windows; platform secret store pending".into(),
        ))
    }

    pub fn unprotect_bytes(_ciphertext: &[u8]) -> Result<Vec<u8>> {
        Err(AllmountError::Platform(
            "DPAPI is only available on Windows; platform secret store pending".into(),
        ))
    }
}

pub fn save_sealed_secret(secrets_dir: &Path, key: &str, plaintext: &[u8]) -> Result<()> {
    validate_secret_key(key)?;
    std::fs::create_dir_all(secrets_dir)?;
    let sealed = imp::protect_bytes(plaintext)?;
    let path = secrets_dir.join(format!("{key}.dpapi"));
    std::fs::write(path, sealed)?;
    Ok(())
}

pub fn load_sealed_secret(secrets_dir: &Path, key: &str) -> Result<Option<Vec<u8>>> {
    validate_secret_key(key)?;
    let path = secrets_dir.join(format!("{key}.dpapi"));
    if !path.exists() {
        return Ok(None);
    }
    let ciphertext = std::fs::read(path)?;
    let plaintext = imp::unprotect_bytes(&ciphertext)?;
    Ok(Some(plaintext))
}

pub fn delete_sealed_secret(secrets_dir: &Path, key: &str) -> Result<()> {
    validate_secret_key(key)?;
    let path = secrets_dir.join(format!("{key}.dpapi"));
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

fn validate_secret_key(key: &str) -> Result<()> {
    if key.is_empty()
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(AllmountError::InvalidInput(format!(
            "invalid secret key '{key}'"
        )));
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn dpapi_roundtrip() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("allmount_dpapi_test_{nanos}"));
        let payload = b"telegram_api_hash_secret_payload";

        save_sealed_secret(&dir, "test_key", payload).expect("save failed");
        let loaded = load_sealed_secret(&dir, "test_key")
            .expect("load failed")
            .expect("missing secret");
        assert_eq!(loaded, payload);

        delete_sealed_secret(&dir, "test_key").expect("delete failed");
        assert!(load_sealed_secret(&dir, "test_key").unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
