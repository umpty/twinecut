//! Between the system, the window and the jobs.

#![expect(
    clippy::needless_pass_by_value,
    reason = "commands and handlers of tauri take their arguments by value"
)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tauri::{
    AppHandle, DragDropEvent, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder,
    WindowEvent,
};
use tauri_plugin_dialog::DialogExt;

use crate::bundle::{self, Packing, Way};
use crate::inside::{Inside, Rows};
use crate::jobs::{self, Answer, Change, Choices, Job, Jobs, LookError, Wish};
use crate::memory;
use crate::menu;
use crate::reveal::reveal;

const MAIN: &str = "main";
/// Work that is done sooner is never seen.
const PATIENCE: Duration = Duration::from_millis(400);
/// So long the window shows that everything went well, before it goes.
const FAREWELL: Duration = Duration::from_millis(900);

/// The longest that quitting waits for the jobs to remove what they have begun.
const QUIT_WAIT: Duration = Duration::from_secs(10);

/// Set while the process is on its way out, when nobody listens to the window any more.
static QUITTING: AtomicBool = AtomicBool::new(false);

struct Desk {
    jobs: Jobs,
    inside: Mutex<Option<Inside>>,
    packing: Mutex<Option<Packing>>,
    choices: Mutex<Choices>,
    /// Whether the user opened the application itself, so that it stays.
    stays: Mutex<bool>,
    /// Files that macOS brought before the application was ready. `None` from then on.
    early: Mutex<Option<Vec<PathBuf>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Desk {
    fn choices(&self) -> Choices {
        lock(&self.choices).clone()
    }
}

/// Everything that the window needs to draw itself.
#[derive(Serialize)]
struct Snapshot {
    jobs: Vec<Job>,
    choices: Choices,
    inside: Option<About>,
    packing: Option<bundle::About>,
    /// Whether Explorer has the entry to pack. Only Windows has this.
    menu: Option<bool>,
}

#[derive(Clone, Serialize)]
struct About {
    name: String,
    format: String,
    files: usize,
    bytes: u64,
}

impl About {
    fn of(inside: &Inside) -> Self {
        let name = inside.file.file_name().unwrap_or_default();
        Self {
            name: twinecut_core::names::shown(&name.to_string_lossy()),
            format: inside.format.clone(),
            files: inside.files,
            bytes: inside.bytes,
        }
    }
}

#[tauri::command]
fn snapshot(desk: State<'_, Desk>) -> Snapshot {
    Snapshot {
        jobs: desk.jobs.all(),
        choices: desk.choices(),
        inside: lock(&desk.inside).as_ref().map(About::of),
        packing: lock(&desk.packing).as_ref().map(Packing::about),
        menu: menu::is_on(),
    }
}

/// The page is drawn, so the window can be seen without a white flash.
#[tauri::command]
fn ready(app: AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN) {
        // A window that is already gone does not have to be shown.
        drop(window.show());
        drop(window.set_focus());
    }
}

#[tauri::command]
fn answer(desk: State<'_, Desk>, id: u32, answer: Answer) {
    let choices = desk.choices();
    desk.jobs.answer(id, answer, &choices);
}

#[tauri::command]
fn forget(desk: State<'_, Desk>, id: u32) {
    desk.jobs.forget(id);
}

#[tauri::command]
fn show(app: AppHandle, desk: State<'_, Desk>, id: u32) -> Result<(), String> {
    let path = desk.jobs.result(id).ok_or("it is not there any more")?;
    reveal(&app, &path)
}

#[tauri::command]
fn choose(app: AppHandle, desk: State<'_, Desk>, choices: Choices) -> Result<(), String> {
    let folder = app
        .path()
        .app_config_dir()
        .map_err(|error| error.to_string())?;
    memory::save(&folder, &choices).map_err(|error| error.to_string())?;
    *lock(&desk.choices) = choices;
    Ok(())
}

#[tauri::command]
async fn switch_menu(on: bool) -> Result<(), String> {
    menu::switch(on)
}

/// Lets the user pick archives, to unpack or to look into one.
#[tauri::command]
async fn pick(app: AppHandle, look: bool) {
    let files = if look {
        app.dialog()
            .file()
            .blocking_pick_file()
            .into_iter()
            .collect()
    } else {
        app.dialog()
            .file()
            .blocking_pick_files()
            .unwrap_or_default()
    };
    let files = files.into_iter().filter_map(|file| file.into_path().ok());
    if look {
        for file in files {
            look_into(&app, &file, None);
        }
    } else {
        unpack(&app, files);
    }
}

/// Lets the user pick what to pack. Without a choice the form comes with nothing in it.
#[tauri::command]
async fn pick_for_pack(app: AppHandle, folders: Option<bool>) {
    let picked = match folders {
        None => Vec::new(),
        Some(true) => app
            .dialog()
            .file()
            .blocking_pick_folders()
            .unwrap_or_default(),
        Some(false) => app
            .dialog()
            .file()
            .blocking_pick_files()
            .unwrap_or_default(),
    };
    let paths = picked.into_iter().filter_map(|file| file.into_path().ok());
    prepare_pack(&app, paths.collect());
}

/// Lets the user pick the folder that the archive goes into.
#[tauri::command]
async fn pick_place(app: AppHandle) {
    let picked = app.dialog().file().blocking_pick_folder();
    if let Some(folder) = picked.and_then(|folder| folder.into_path().ok()) {
        if let Some(packing) = lock(&app.state::<Desk>().packing).as_mut() {
            packing.put_into(folder);
        }
        prepare_pack(&app, Vec::new());
    }
}

#[tauri::command]
fn pack(desk: State<'_, Desk>, way: Way) -> Result<(), String> {
    let mut packing = lock(&desk.packing);
    let Some(chosen) = packing.as_ref() else {
        return Err("there is nothing to pack".to_owned());
    };
    let bundle = chosen.finish(way)?;
    *packing = None;
    drop(packing);
    desk.jobs.pack(bundle, &desk.choices());
    Ok(())
}

#[tauri::command]
fn close_pack(desk: State<'_, Desk>) {
    *lock(&desk.packing) = None;
}

/// Asks how to pack these, together with what was chosen before.
fn prepare_pack(app: &AppHandle, paths: Vec<PathBuf>) {
    let about = {
        let desk = app.state::<Desk>();
        let mut packing = lock(&desk.packing);
        let packing = packing.get_or_insert_with(Packing::new);
        packing.add(paths);
        packing.about()
    };
    // Without a window nobody listens, and the window asks for a snapshot when it comes.
    drop(app.emit("packing", about));
    open_window(app);
}

#[tauri::command]
async fn look_again(app: AppHandle, file: PathBuf, password: String) {
    look_into(&app, &file, Some(password));
}

#[derive(Clone, Serialize)]
struct Refused {
    file: PathBuf,
    name: String,
    why: LookError,
}

fn look_into(app: &AppHandle, file: &Path, password: Option<String>) {
    let desk = app.state::<Desk>();
    let result = jobs::look(file, desk.jobs.reader(), password.as_deref());
    let told = match result {
        Ok(listing) => {
            let inside = Inside::new(file.to_owned(), listing);
            let about = About::of(&inside);
            *lock(&desk.inside) = Some(inside);
            app.emit("inside", about)
        }
        Err(why) => {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            app.emit(
                "refused",
                Refused {
                    file: file.to_owned(),
                    name: twinecut_core::names::shown(&name),
                    why,
                },
            )
        }
    };
    // Without a window nobody listens, and the window asks for a snapshot when it comes.
    drop(told);
    open_window(app);
}

#[tauri::command]
fn folder(desk: State<'_, Desk>, path: String) -> Rows {
    lock(&desk.inside)
        .as_ref()
        .map_or_else(Rows::default, |inside| inside.folder(&path))
}

#[tauri::command]
fn find(desk: State<'_, Desk>, letters: String) -> Rows {
    lock(&desk.inside)
        .as_ref()
        .map_or_else(Rows::default, |inside| inside.find(&letters))
}

#[tauri::command]
fn close_inside(desk: State<'_, Desk>) {
    *lock(&desk.inside) = None;
}

/// Takes items out of the archive that is looked into, or everything when none is named.
#[tauri::command]
async fn take(app: AppHandle, only: Vec<String>, elsewhere: bool) {
    let into = if elsewhere {
        let picked = app.dialog().file().blocking_pick_folder();
        let Some(folder) = picked.and_then(|folder| folder.into_path().ok()) else {
            return;
        };
        Some(folder)
    } else {
        None
    };
    let desk = app.state::<Desk>();
    let wish = lock(&desk.inside).as_ref().map(|inside| Wish {
        into,
        only,
        password: inside.password.clone(),
        // The names that were chosen are the ones that were shown.
        charset: Some(inside.charset),
        file: inside.file.clone(),
    });
    if let Some(wish) = wish {
        desk.jobs.start(wish, &desk.choices());
    }
}

fn unpack(app: &AppHandle, files: impl IntoIterator<Item = PathBuf>) {
    let desk = app.state::<Desk>();
    let choices = desk.choices();
    for file in files {
        let id = desk.jobs.start(Wish::all_of(file), &choices);
        show_when_slow(app, id);
    }
}

/// Files that the system wants opened, by a double click or from the command line.
fn open_files(app: &AppHandle, files: Vec<PathBuf>) {
    let look_first = app.state::<Desk>().choices().look_first;
    match files.as_slice() {
        [file] if look_first => {
            let (app, file) = (app.clone(), file.clone());
            std::thread::spawn(move || look_into(&app, &file, None));
        }
        _ => unpack(app, files),
    }
}

fn open_window(app: &AppHandle) {
    let app = app.clone();
    let handle = app.clone();
    // Windows can only be made where the events are handled.
    drop(handle.run_on_main_thread(move || {
        if let Some(window) = app.get_webview_window(MAIN) {
            drop(window.unminimize());
            drop(window.set_focus());
            return;
        }
        let window = WebviewWindowBuilder::new(&app, MAIN, WebviewUrl::default())
            .title("twinecut")
            .inner_size(640.0, 440.0)
            .min_inner_size(420.0, 320.0)
            .visible(false)
            .build();
        if window.is_err() {
            app.exit(1);
        }
    }));
}

/// Hears about every change of a job.
fn changed(app: &AppHandle, change: Change<'_>) {
    if QUITTING.load(Ordering::SeqCst) {
        return;
    }
    let job = match change {
        Change::Now(job) => job,
        Change::Gone(id) => {
            drop(app.emit("gone", id));
            return leave(app.clone());
        }
    };
    drop(app.emit("job", job));
    if job.state.needs_attention() {
        open_window(app);
        return;
    }
    if job.state.is_over() {
        let desk = app.state::<Desk>();
        if desk.choices().show_result
            && let Some(path) = desk.jobs.result(job.id)
        {
            // The files are there also when nothing can show them.
            drop(reveal(app, &path));
        }
        leave(app.clone());
    }
}

/// Goes away when all work is done and there is nothing to read.
fn leave(app: AppHandle) {
    std::thread::spawn(move || {
        if app.get_webview_window(MAIN).is_some() {
            std::thread::sleep(FAREWELL);
        }
        let desk = app.state::<Desk>();
        let nothing_left = desk
            .jobs
            .all()
            .iter()
            .all(|job| job.state.is_over() && !job.state.needs_attention());
        let is_asking = lock(&desk.inside).is_some() || lock(&desk.packing).is_some();
        if nothing_left && !is_asking && !*lock(&desk.stays) {
            app.exit(0);
        }
    });
}

/// Shows a window for work that takes long enough to be seen.
fn show_when_slow(app: &AppHandle, id: u32) {
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(PATIENCE);
        let jobs = app.state::<Desk>().jobs.all();
        if jobs.iter().any(|job| job.id == id && !job.state.is_over()) {
            open_window(&app);
        }
    });
}

/// The program that reads archives lies next to this one.
fn reader() -> PathBuf {
    let name = format!("twinecut{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .and_then(|program| program.parent().map(|folder| folder.join(&name)))
        .unwrap_or_else(|| PathBuf::from(name))
}

/// With this argument the menus of Windows and Linux start the program for what is to be packed.
const PACK: &str = "--pack";

fn wants_pack(arguments: &[String]) -> bool {
    arguments.get(1).is_some_and(|argument| argument == PACK)
}

fn files_of(arguments: impl IntoIterator<Item = String>, folder: &Path) -> Vec<PathBuf> {
    arguments
        .into_iter()
        .skip(1)
        .filter(|argument| !argument.starts_with('-'))
        .map(|argument| folder.join(argument))
        .collect()
}

pub(crate) fn run() {
    let builder = tauri::Builder::default();
    #[cfg(not(target_os = "linux"))]
    let builder = builder.plugin(tauri_plugin_opener::init());
    // Windows starts the program once for every file that was selected.
    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(
        |app, arguments, folder| {
            let to_pack = wants_pack(&arguments);
            let files = files_of(arguments, Path::new(&folder));
            if to_pack {
                prepare_pack(app, files);
            } else if files.is_empty() {
                *lock(&app.state::<Desk>().stays) = true;
                open_window(app);
            } else {
                open_files(app, files);
            }
        },
    ));
    let app = builder
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            snapshot,
            ready,
            answer,
            forget,
            show,
            choose,
            pick,
            look_again,
            folder,
            find,
            close_inside,
            take,
            pick_for_pack,
            pick_place,
            pack,
            close_pack,
            switch_menu
        ])
        .on_window_event(|window, event| {
            if let WindowEvent::DragDrop(event) = event {
                let app = window.app_handle();
                match event {
                    DragDropEvent::Enter { .. } => drop(app.emit("drag", true)),
                    DragDropEvent::Leave => drop(app.emit("drag", false)),
                    DragDropEvent::Drop { paths, .. } => {
                        drop(app.emit("drag", false));
                        if bundle::are_archives(paths) {
                            unpack(app, paths.clone());
                        } else {
                            prepare_pack(app, paths.clone());
                        }
                    }
                    _ => {}
                }
            }
        })
        .build(tauri::generate_context!());
    let Ok(app) = app else {
        std::process::exit(1);
    };
    // Not in the setup of the builder: macOS can bring files before that runs.
    let Ok(folder) = app.path().app_config_dir() else {
        std::process::exit(1);
    };
    let handle_of_jobs = app.handle().clone();
    app.manage(Desk {
        jobs: Jobs::new(reader(), move |change| changed(&handle_of_jobs, change)),
        inside: Mutex::new(None),
        packing: Mutex::new(None),
        choices: Mutex::new(memory::load(&folder)),
        stays: Mutex::new(false),
        early: Mutex::new(Some(Vec::new())),
    });
    app.run(handle);
}

/// Opens what was given at the start, or a window when that is nothing.
fn begin(app: &AppHandle) {
    let desk = app.state::<Desk>();
    let here = std::env::current_dir().unwrap_or_default();
    let arguments: Vec<String> = std::env::args_os()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    #[cfg(target_os = "macos")]
    {
        let app = app.clone();
        twinecut_system::services::offer_packing(move |paths| prepare_pack(&app, paths));
    }
    let to_pack = wants_pack(&arguments);
    let mut files = files_of(arguments, &here);
    files.extend(lock(&desk.early).take().unwrap_or_default());
    if to_pack {
        prepare_pack(app, files);
        return;
    }
    if !files.is_empty() {
        open_files(app, files);
        return;
    }
    if !cfg!(target_os = "macos") {
        *lock(&desk.stays) = true;
        open_window(app);
        return;
    }
    // There the files can also come a moment after the start.
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(PATIENCE);
        let desk = app.state::<Desk>();
        let is_asking = lock(&desk.inside).is_some() || lock(&desk.packing).is_some();
        let is_idle = desk.jobs.all().is_empty() && !is_asking;
        let mut stays = lock(&desk.stays);
        if is_idle && !*stays {
            *stays = true;
            drop(stays);
            open_window(&app);
        }
    });
}

fn handle(app: &AppHandle, event: RunEvent) {
    match event {
        #[cfg(target_os = "macos")]
        RunEvent::Opened { urls } => {
            let files: Vec<PathBuf> = urls
                .iter()
                .filter_map(|url| url.to_file_path().ok())
                .collect();
            if let Some(early) = lock(&app.state::<Desk>().early).as_mut() {
                early.extend(files);
                return;
            }
            if !files.is_empty() {
                open_files(app, files);
            }
        }
        RunEvent::Ready => begin(app),
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => {
            *lock(&app.state::<Desk>().stays) = true;
            open_window(app);
        }
        RunEvent::ExitRequested {
            code: None, api, ..
        } => {
            // The last window was closed while something is still going on.
            let desk = app.state::<Desk>();
            let busy = desk.jobs.all().iter().any(|job| !job.state.is_over());
            if busy {
                api.prevent_exit();
                let app = app.clone();
                std::thread::spawn(move || {
                    app.state::<Desk>().jobs.stop_and_wait(QUIT_WAIT);
                    app.exit(0);
                });
            }
        }
        RunEvent::Exit => {
            QUITTING.store(true, Ordering::SeqCst);
            app.state::<Desk>().jobs.stop_and_wait(QUIT_WAIT);
        }
        _ => {}
    }
}
