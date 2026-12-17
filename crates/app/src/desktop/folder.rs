//! The Windows windows to choose a folder or a file.

use std::path::PathBuf;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog,
    IFileDialog, IFileOpenDialog, IFileSaveDialog, SIGDN_FILESYSPATH,
};
use windows::core::{HSTRING, Interface, w};

/// Asks for a folder, over the window `owner`. Blocks until the user picks one or cancels, so
/// call it from its own thread (the window runs its own message loop).
pub fn pick(owner: Option<isize>, title: &str) -> Option<PathBuf> {
    // SAFETY: COM is set up and torn down on this thread; every pointer comes from COM.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> windows::core::Result<PathBuf> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
            dialog.SetTitle(&HSTRING::from(title))?;
            dialog.Show(owner.map(|h| HWND(h as *mut _)))?;
            let item = dialog.GetResult()?;
            let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = PathBuf::from(name.to_string()?);
            CoTaskMemFree(Some(name.0 as *const _));
            Ok(path)
        })();
        if init.is_ok() {
            CoUninitialize();
        }
        result.ok()
    }
}

/// Asks where to save a backup (.zip).
pub fn save_zip(owner: Option<isize>, title: &str, name: &str) -> Option<PathBuf> {
    file_dialog(owner, title, Some(name))
}

/// Asks for a backup (.zip) to open.
pub fn open_zip(owner: Option<isize>, title: &str) -> Option<PathBuf> {
    file_dialog(owner, title, None)
}

fn file_dialog(owner: Option<isize>, title: &str, save_as: Option<&str>) -> Option<PathBuf> {
    // SAFETY: as in `pick`.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> windows::core::Result<PathBuf> {
            let dialog: IFileDialog = match save_as {
                Some(_) => CoCreateInstance::<_, IFileSaveDialog>(
                    &FileSaveDialog,
                    None,
                    CLSCTX_INPROC_SERVER,
                )?
                .cast()?,
                None => CoCreateInstance::<_, IFileOpenDialog>(
                    &FileOpenDialog,
                    None,
                    CLSCTX_INPROC_SERVER,
                )?
                .cast()?,
            };
            let filters = [COMDLG_FILTERSPEC {
                pszName: w!("Copia de Echo Music (*.zip)"),
                pszSpec: w!("*.zip"),
            }];
            dialog.SetFileTypes(&filters)?;
            dialog.SetDefaultExtension(w!("zip"))?;
            let mut options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM;
            if let Some(name) = save_as {
                options |= FOS_OVERWRITEPROMPT;
                dialog.SetFileName(&HSTRING::from(name))?;
            }
            dialog.SetOptions(options)?;
            dialog.SetTitle(&HSTRING::from(title))?;
            dialog.Show(owner.map(|h| HWND(h as *mut _)))?;
            let item = dialog.GetResult()?;
            let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = PathBuf::from(name.to_string()?);
            CoTaskMemFree(Some(name.0 as *const _));
            Ok(path)
        })();
        if init.is_ok() {
            CoUninitialize();
        }
        result.ok()
    }
}
