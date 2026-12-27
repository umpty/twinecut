//! Shows a file in the program with which the user looks at files.

use std::path::Path;

use tauri::AppHandle;

#[cfg(not(target_os = "linux"))]
pub(crate) fn reveal(app: &AppHandle, path: &Path) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .reveal_item_in_dir(path)
        .map_err(|error| error.to_string())
}

/// Asks the program for files that is on the bus, and otherwise opens the folder.
#[cfg(target_os = "linux")]
pub(crate) fn reveal(_: &AppHandle, path: &Path) -> Result<(), String> {
    use gio::prelude::{FileExt, ToVariant};
    const NAME: &str = "org.freedesktop.FileManager1";
    const PATIENCE: i32 = 3000;
    let uri = gio::File::for_path(path).uri().to_string();
    let shown = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).and_then(|bus| {
        bus.call_sync(
            Some(NAME),
            "/org/freedesktop/FileManager1",
            NAME,
            "ShowItems",
            Some(&(vec![uri], "").to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            PATIENCE,
            gio::Cancellable::NONE,
        )
    });
    if shown.is_ok() {
        return Ok(());
    }
    let folder = path.parent().unwrap_or(path);
    let uri = gio::File::for_path(folder).uri();
    gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE)
        .map_err(|error| error.to_string())
}
