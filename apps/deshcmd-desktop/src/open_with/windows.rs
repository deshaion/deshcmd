use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

use deshcmd_ui::{OpenWithApplication, OpenWithSystemChooser};
use windows::Win32::Foundation::{ERROR_CANCELLED, ERROR_NO_ASSOCIATION, S_OK};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx, IDataObject,
};
use windows::Win32::UI::Shell::{
    ASSOC_FILTER_NONE, BHID_DataObject, IAssocHandler, IShellItem, OAIF_EXEC, OPENASINFO,
    SHAssocEnumHandlers, SHCreateItemFromParsingName, SHOpenWithDialog,
};
use windows::core::{PCWSTR, PWSTR};

use super::check_file;

pub(super) fn system_chooser() -> Option<OpenWithSystemChooser> {
    Some(choose_another)
}

pub(super) fn applications(path: &Path) -> Result<Vec<OpenWithApplication>, String> {
    check_file(path)?;
    let _com = ComApartment::initialize()?;
    let handlers = handlers(path).map_err(|error| error.to_string())?;
    let mut ids = HashSet::new();
    Ok(handlers
        .into_iter()
        .filter_map(|handler| {
            // Returned strings are owned by the caller and allocated by COM.
            let id = take_string(unsafe { handler.GetName().ok()? })?;
            let name = take_string(unsafe { handler.GetUIName().ok()? })?;
            ids.insert(id.clone()).then(|| OpenWithApplication {
                name: name.to_string_lossy().into_owned(),
                id,
            })
        })
        .collect())
}

pub(super) fn launch(path: &Path, id: &OsStr) -> Result<(), String> {
    check_file(path)?;
    let _com = ComApartment::initialize()?;
    let handler = handlers(path)
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|handler| {
            // Each successful GetName transfers a COM-allocated string to this caller.
            unsafe { handler.GetName().ok() }
                .and_then(take_string)
                .as_deref()
                == Some(id)
        })
        .ok_or("The selected application is no longer available.")?;
    let path = wide(path.as_os_str());
    // The path buffer is NUL-terminated and COM stays initialized for all of these interfaces.
    unsafe {
        let item: IShellItem =
            SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None::<&IBindCtx>)
                .map_err(|error| error.to_string())?;
        let data: IDataObject = item
            .BindToHandler(None::<&IBindCtx>, &BHID_DataObject)
            .map_err(|error| error.to_string())?;
        handler
            .Invoke(&data)
            .map_err(|error| format!("Could not open with the selected application: {error}"))
    }
}

fn choose_another(path: &Path) -> Result<(), String> {
    check_file(path)?;
    let _com = ComApartment::initialize()?;
    let path = wide(path.as_os_str());
    let info = OPENASINFO {
        pcszFile: PCWSTR(path.as_ptr()),
        oaifInFlags: OAIF_EXEC,
        ..Default::default()
    };
    // The OPENASINFO and its path are valid for the complete modal call.
    match unsafe { SHOpenWithDialog(None, &info) } {
        Ok(()) => Ok(()),
        Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => Ok(()),
        Err(error) => Err(format!("System app chooser: {error}")),
    }
}

fn handlers(path: &Path) -> windows::core::Result<Vec<IAssocHandler>> {
    let Some(extension) = path.extension() else {
        return Ok(Vec::new());
    };
    let mut suffix = OsString::from(".");
    suffix.push(extension);
    let suffix = wide(&suffix);
    // The caller initialized COM and suffix points to a NUL-terminated extension.
    let enumeration = match unsafe {
        SHAssocEnumHandlers(PCWSTR(suffix.as_ptr()), ASSOC_FILTER_NONE)
    } {
        Err(error) if error.code() == ERROR_NO_ASSOCIATION.to_hresult() => return Ok(Vec::new()),
        result => result?,
    };
    let mut handlers = Vec::new();
    loop {
        let mut next = [None];
        let mut fetched = 0;
        // The one-slot array receives at most one owned interface pointer.
        unsafe { enumeration.Next(&mut next, Some(&mut fetched))? };
        let [Some(handler)] = next else { break };
        handlers.push(handler);
    }
    handlers.sort_by_key(|handler| {
        // IsRecommended returns S_FALSE (also a successful HRESULT) for other candidates.
        unsafe { handler.IsRecommended() != S_OK }
    });
    Ok(handlers)
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

fn take_string(value: PWSTR) -> Option<OsString> {
    if value.is_null() {
        return None;
    }
    // The Windows Shell returns a NUL-terminated string allocated with CoTaskMemAlloc.
    unsafe {
        let string = OsString::from_wide(value.as_wide());
        CoTaskMemFree(Some(value.0.cast()));
        (!string.is_empty()).then_some(string)
    }
}

struct ComApartment;

impl ComApartment {
    fn initialize() -> Result<Self, String> {
        // DeshCmd calls this on its background worker. Balance successful initialization on it.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map(|()| Self)
            .map_err(|error| error.to_string())
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        // The guard is scoped to the same worker and outlives the COM interfaces.
        unsafe { CoUninitialize() };
    }
}
