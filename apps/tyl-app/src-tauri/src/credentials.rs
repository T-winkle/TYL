//! Official API secrets live in the OS credential store. Only the reference is persisted.
use crate::settings::Provider;

#[cfg(any(target_os = "macos", target_os = "windows"))]
const SERVICE: &str = "com.zzyjoy.tyl.translation";

pub fn store(provider: Provider, key: &str) -> Result<String, String> {
    let id = format!("{provider:?}-{}", uuid::Uuid::new_v4().simple());
    platform::write(&id, key).map_err(|_| "无法保存到系统凭据库，请检查访问权限")?;
    Ok(id)
}

pub async fn read(provider: Provider, id: &str) -> Result<String, String> {
    if !id.starts_with(&format!("{provider:?}-")) || !valid(id) {
        return Err("API 密钥不可用，请重新填写".into());
    }
    let id = id.to_owned();
    tokio::task::spawn_blocking(move || platform::read(&id))
        .await
        .ok()
        .and_then(Result::ok)
        .filter(|key| !key.is_empty())
        .ok_or_else(|| "API 密钥读取失败，请检查系统凭据或重新填写".into())
}

fn valid(id: &str) -> bool {
    id.split_once('-').is_some_and(|(name, token)| {
        name.bytes().all(|b| b.is_ascii_alphabetic()) && uuid::Uuid::try_parse(token).is_ok()
    })
}

pub fn remove(id: &str) {
    if valid(id) && platform::delete(id).is_err() {
        crate::logger::warn("[translate] 无法删除旧的系统凭据");
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::SERVICE;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    pub fn write(id: &str, key: &str) -> Result<(), ()> {
        set_generic_password(SERVICE, id, key.as_bytes()).map_err(|_| ())
    }
    pub fn read(id: &str) -> Result<String, ()> {
        String::from_utf8(get_generic_password(SERVICE, id).map_err(|_| ())?).map_err(|_| ())
    }
    pub fn delete(id: &str) -> Result<(), ()> {
        delete_generic_password(SERVICE, id).map_err(|_| ())
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::SERVICE;
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::Security::Credentials::*;

    fn target(id: &str) -> HSTRING {
        format!("{SERVICE}/{id}").into()
    }

    pub fn write(id: &str, key: &str) -> Result<(), ()> {
        let name = target(id);
        let entry = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(name.as_ptr().cast_mut()),
            CredentialBlobSize: key.len().try_into().map_err(|_| ())?,
            CredentialBlob: key.as_ptr().cast_mut(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // CredWrite copies the input before the borrowed name and blob expire.
        unsafe { CredWriteW(&entry, 0) }.map_err(|_| ())
    }

    pub fn read(id: &str) -> Result<String, ()> {
        let mut ptr = std::ptr::null_mut();
        unsafe {
            CredReadW(&target(id), CRED_TYPE_GENERIC, None, &mut ptr).map_err(|_| ())?;
            let entry = &*ptr;
            let bytes = if entry.CredentialBlob.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(entry.CredentialBlob, entry.CredentialBlobSize as usize)
                    .to_vec()
            };
            CredFree(ptr.cast());
            String::from_utf8(bytes).map_err(|_| ())
        }
    }

    pub fn delete(id: &str) -> Result<(), ()> {
        unsafe { CredDeleteW(&target(id), CRED_TYPE_GENERIC, None) }.map_err(|_| ())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    pub fn write(_: &str, _: &str) -> Result<(), ()> {
        Err(())
    }
    pub fn read(_: &str) -> Result<String, ()> {
        Err(())
    }
    pub fn delete(_: &str) -> Result<(), ()> {
        Err(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Uses an isolated temporary OS credential"]
    fn roundtrip() {
        let id = store(Provider::Deepl, "fixture-key").unwrap();
        let read = |provider| crate::runtime::handle().block_on(super::read(provider, &id));
        let key = read(Provider::Deepl);
        let other = read(Provider::Baidu);
        remove(&id);
        assert_eq!(key.unwrap(), "fixture-key");
        assert!(other.is_err());
        assert!(read(Provider::Deepl).is_err());
    }
}
