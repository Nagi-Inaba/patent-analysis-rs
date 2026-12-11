use std::fs::File;
use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
use std::path::Path;
use std::ptr::{from_mut, null_mut};

use windows_sys::Win32::Security::{
    Cryptography::{CERT_NAME_ATTR_TYPE, CertGetNameStringW, szOID_COMMON_NAME},
    WinTrust::{
        WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
        WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_DISABLE_MD2_MD4, WTD_STATEACTION_CLOSE,
        WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvCertFromChain,
        WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
    },
};

fn node_publisher(state: windows_sys::Win32::Foundation::HANDLE) -> bool {
    // The provider owns the signer and certificate until the trust state closes.
    unsafe {
        let provider = WTHelperProvDataFromStateData(state);
        if provider.is_null() {
            return false;
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
        if signer.is_null() {
            return false;
        }
        let Some(certificate) = WTHelperGetProvCertFromChain(signer, 0).as_ref() else {
            return false;
        };
        let mut name = [0_u16; 128];
        let length = CertGetNameStringW(
            certificate.pCert,
            CERT_NAME_ATTR_TYPE,
            0,
            szOID_COMMON_NAME.cast(),
            name.as_mut_ptr(),
            name.len() as u32,
        ) as usize;
        (2..=name.len()).contains(&length)
            && name[..length - 1]
                .iter()
                .copied()
                .eq("OpenJS Foundation".encode_utf16())
    }
}

pub(super) fn trusted_node(path: &Path, file: &File) -> bool {
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        hFile: file.as_raw_handle(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_DISABLE_MD2_MD4,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // WinVerifyTrust takes live pointers to the locked file and its NUL-terminated name.
    let verified = unsafe { WinVerifyTrust(null_mut(), &mut action, from_mut(&mut data).cast()) };
    let trusted = verified == 0 && node_publisher(data.hWVTStateData);
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe { WinVerifyTrust(null_mut(), &mut action, from_mut(&mut data).cast()) };
    trusted
}
