//! Data encrypted by Windows: only this user on this PC can read it.
use anyhow::{Context, Result};
use windows::Win32::{
    Foundation::{LocalFree, HLOCAL},
    Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB},
};

pub fn protect(s: &str) -> Result<String> {
    let b = crypt(s.as_bytes(), |i, o| unsafe {
        CryptProtectData(i, windows::core::PCWSTR::null(), None, None, None, 0, o)
    })?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn unprotect(s: &str) -> Result<String> {
    let b = s
        .as_bytes()
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
        .collect::<Option<Vec<u8>>>()
        .context("damaged data")?;
    let b = crypt(&b, |i, o| unsafe {
        CryptUnprotectData(i, None, None, None, None, 0, o)
    })?;
    Ok(String::from_utf8(b)?)
}

fn crypt(
    data: &[u8],
    f: impl FnOnce(*const CRYPT_INTEGER_BLOB, *mut CRYPT_INTEGER_BLOB) -> windows::core::Result<()>,
) -> Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    f(&input, &mut out).context("Windows could not use the encrypted data")?;
    unsafe {
        let b = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        Ok(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_stored_encrypted() {
        let p = protect("private").unwrap();
        assert!(!p.contains("private") && !p.contains("70726976617465"));
        assert_eq!(unprotect(&p).unwrap(), "private");
        assert!(unprotect("zz").is_err() && unprotect("ñ").is_err());
    }
}
