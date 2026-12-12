//! 3dtocgf: the program's one executable.
//!
//! With no arguments it opens the window: convert a model, compare it with its source side
//! by side, and run any of the program's commands from a form built from the same table the
//! MCP server lists. With `mcp` it serves the tools over standard input and output; with
//! any other arguments it runs that command line and exits with its code.
//!
//! It is a console program, so the command line prints and returns its exit code in any
//! shell. Opened from the file manager, it lets go of the console window made for it, so
//! only the window stays.

mod shot;

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::Manager;
use threedimensionstocgf::json::Value;
use threedimensionstocgf::mcp::Content;

/// Any supported model as binary glTF, sent to the page as raw bytes. Like every command that
/// reads or writes files, it runs away from the window's own thread, so the window never freezes.
#[tauri::command(async)]
fn load_model(path: String, animation: Option<String>, collection: Option<String>) -> Result<tauri::ipc::Response, String> {
    let animation = animation.filter(|a| !a.is_empty());
    let collection = collection.filter(|c| !c.is_empty());
    let (glb, _) = threedimensionstocgf::report::source_glb(Path::new(&path), animation.as_deref().map(Path::new), collection.as_deref()).map_err(|e| e.to_string())?;
    Ok(tauri::ipc::Response::new(glb))
}

#[derive(Serialize)]
struct Collection {
    name: String,
    objects: usize,
}

/// The collections of a .blend file that hold objects.
/// What a long read is doing now, or an empty line when none is running.
#[tauri::command]
fn progress() -> String {
    threedimensionstocgf::progress::get()
}

#[tauri::command(async)]
fn list_collections(path: String) -> Result<Vec<Collection>, String> {
    let (list, _) = threedimensionstocgf::report::collections(Path::new(&path)).map_err(|e| e.to_string())?;
    Ok(list.into_iter().map(|(name, objects)| Collection { name, objects }).collect())
}

#[derive(Serialize)]
struct Converted {
    files: Vec<String>,
    summary: String,
    warnings: Vec<String>,
}

#[tauri::command(async, rename_all = "camelCase")]
fn convert(
    input: String,
    output_folder: String,
    skeleton: Option<String>,
    bones: Option<String>,
    collection: Option<String>,
    texture_folder: Option<String>,
    height: Option<f32>,
) -> Result<Converted, String> {
    let path = |p: Option<String>| p.filter(|p| !p.is_empty()).map(std::path::PathBuf::from);
    let options = threedimensionstocgf::report::ConvertOptions { skeleton: path(skeleton), bones: path(bones), collection: collection.filter(|c| !c.is_empty()),
        texture_folder: texture_folder.filter(|c| !c.is_empty()),
        height: height.filter(|metres| *metres > 0.0 && metres.is_finite()),
        layers: None,
        materials: Vec::new(),
        body: None,
    };
    let c = threedimensionstocgf::report::convert(Path::new(&input), Path::new(&output_folder), &options).map_err(|e| e.to_string())?;
    Ok(Converted {
        files: c.files.iter().map(|f| f.display().to_string()).collect(),
        summary: c.summary(),
        warnings: c.warnings,
    })
}

#[derive(Serialize)]
struct FieldInfo {
    name: &'static str,
    kind: &'static str,
    description: &'static str,
    required: bool,
}

#[derive(Serialize)]
struct ToolInfo {
    name: &'static str,
    description: &'static str,
    fields: Vec<FieldInfo>,
}

/// Every command the program has, with its fields, from the same table the MCP server lists.
#[tauri::command]
fn tool_list() -> Vec<ToolInfo> {
    threedimensionstocgf::mcp::TOOLS
        .iter()
        .map(|t| ToolInfo {
            name: t.name,
            description: t.description,
            fields: t
                .arguments
                .iter()
                .map(|f| (f, true))
                .chain(t.optional.iter().map(|f| (f, false)))
                .map(|(&(name, kind, description), required)| FieldInfo { name, kind, description, required })
                .collect(),
        })
        .collect()
}

/// Run one command with its fields' text, as the MCP server would, away from the window's
/// own thread so the window stays responsive.
#[tauri::command(async)]
fn run_tool(name: String, arguments: std::collections::HashMap<String, String>) -> Result<String, String> {
    let pairs: Vec<(String, String)> = arguments.into_iter().collect();
    threedimensionstocgf::mcp::call(&name, &pairs)
}

/// `3dtocgf-data` beside the program, when that folder can be written; otherwise the web view
/// keeps its data in the user's own application data, as it would by default.
fn portable_data() -> Option<std::path::PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.join("3dtocgf-data");
    std::fs::create_dir_all(&dir).ok()?;
    let probe = dir.join(".write-test");
    std::fs::write(&probe, b"").ok()?;
    std::fs::remove_file(&probe).ok();
    Some(dir)
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    fn FreeConsole() -> i32;
}

/// When the console exists only for this program (it was opened from the file manager,
/// not from a shell), close it.
fn leave_own_console() {
    #[cfg(windows)]
    {
        let mut ids = [0u32; 2];
        // SAFETY: the list is a valid buffer of the length given.
        let sharing = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) };
        if sharing == 1 {
            // SAFETY: no handle of the console is held across this call.
            unsafe { FreeConsole() };
        }
    }
}

/// Answers the page has not yet given to the MCP server, by request number.
#[derive(Default, Clone)]
struct Waiting(Arc<Mutex<HashMap<u64, mpsc::Sender<String>>>>);

/// Whether the page has loaded and can answer the MCP server. A request sent before that
/// would be lost, so the server waits for it.
#[derive(Default, Clone)]
struct Ready(Arc<(Mutex<bool>, std::sync::Condvar)>);

impl Ready {
    /// Wait until the page is ready, at most `limit`; whether it is.
    fn wait(&self, limit: Duration) -> bool {
        let (ready, signal) = &*self.0;
        let guard = ready.lock().unwrap_or_else(|e| e.into_inner());
        let (guard, _) = signal.wait_timeout_while(guard, limit, |ready| !*ready).unwrap_or_else(|e| e.into_inner());
        *guard
    }
}

/// The page says it can answer the MCP server.
#[tauri::command]
fn ui_ready(ready: tauri::State<Ready>) {
    let (flag, signal) = &*ready.0;
    *flag.lock().unwrap_or_else(|e| e.into_inner()) = true;
    signal.notify_all();
}

/// The page's answer to one request of the MCP server.
#[tauri::command]
fn ui_reply(id: u64, result: String, waiting: tauri::State<Waiting>) {
    if let Some(sender) = waiting.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&id) {
        let _ = sender.send(result);
    }
}

/// The open window, driven by the MCP server while a person watches.
struct Driver {
    app: tauri::AppHandle,
    waiting: Waiting,
    ready: Ready,
    next: AtomicU64,
}

impl threedimensionstocgf::mcp::Window for Driver {
    fn call(&self, name: &str, arguments: &Value) -> Result<Vec<Content>, String> {
        let window = self.app.get_webview_window("main").ok_or("the window is closed")?;
        if name == "ui_screenshot" {
            #[cfg(windows)]
            let png = shot::window_png(window.hwnd().map_err(|e| e.to_string())?.0 as isize)?;
            #[cfg(target_os = "linux")]
            let png = {
                // The web view is used from the window's own thread, which this runs on.
                let (sender, receiver) = mpsc::channel();
                window
                    .with_webview(move |view| {
                        shot::webview_png(&view.inner(), move |png| {
                            let _ = sender.send(png);
                        });
                    })
                    .map_err(|e| e.to_string())?;
                receiver.recv_timeout(Duration::from_secs(30)).map_err(|_| "the window did not answer".to_string())??
            };
            #[cfg(not(any(windows, target_os = "linux")))]
            let png: Vec<u8> = return Err("pictures of the window are taken on Windows and Linux only".into());
            let mut text = format!("{} bytes of PNG", png.len());
            if let Some(out) = arguments.get("output").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                std::fs::write(out.trim(), &png).map_err(|e| format!("{out}: {e}"))?;
                text = format!("saved {out}; {text}");
            }
            return Ok(vec![Content::Text(text), Content::Image(png)]);
        }
        // A request sent before the page has loaded would be lost: wait for it first.
        if !self.ready.wait(Duration::from_secs(120)) {
            return Err("the window's page did not load within 120 s".into());
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::channel();
        self.waiting.0.lock().unwrap_or_else(|e| e.into_inner()).insert(id, sender);
        let script = format!(
            "window.__tocgf ? window.__tocgf.run({id}, {}, {}) : null",
            Value::text(name).write(),
            arguments.write()
        );
        window.eval(script).map_err(|e| e.to_string())?;
        // A run the page waits for (ui_wait, or a click with wait) may take long.
        let limit = if name == "ui_wait" || arguments.get("wait").and_then(Value::as_str) == Some("yes") { 3600 } else { 60 };
        let answer = receiver.recv_timeout(Duration::from_secs(limit));
        self.waiting.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        let answer = answer.map_err(|_| format!("the window's page did not answer within {limit} s"))?;
        let answer = threedimensionstocgf::json::parse(&answer).map_err(|e| e.to_string())?;
        if let Some(error) = answer.get("error").and_then(Value::as_str) {
            return Err(error.to_string());
        }
        Ok(vec![Content::Text(answer.get("ok").map(Value::write).unwrap_or_default())])
    }
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => {
            leave_own_console();
            window(false);
            std::process::ExitCode::SUCCESS
        }
        ["mcp", "--window"] | ["--window", "mcp"] => {
            window(true);
            std::process::ExitCode::SUCCESS
        }
        _ => threedimensionstocgf::cli::run(args),
    }
}

/// Open the window. With `served`, also serve MCP over standard input and output, with the
/// tools that drive the window; the program ends when that input ends.
fn window(served: bool) {
    let waiting = Waiting::default();
    let for_server = waiting.clone();
    let ready = Ready::default();
    let ready_for_server = ready.clone();
    tauri::Builder::default()
        .manage(waiting)
        .manage(ready)
        .setup(move |app| {
            // The window is made here rather than from the settings alone, so that the web
            // view keeps its data beside the program and the program stays portable.
            let config = app.config().app.windows.iter().find(|w| w.label == "main").cloned().ok_or("the settings have no main window")?;
            let mut window = tauri::WebviewWindowBuilder::from_config(app.handle(), &config)?;
            if let Some(dir) = portable_data() {
                window = window.data_directory(dir);
            }
            window.build()?;
            if served {
                let driver = Driver { app: app.handle().clone(), waiting: for_server.clone(), ready: ready_for_server.clone(), next: AtomicU64::new(1) };
                std::thread::spawn(move || {
                    if let Err(e) = threedimensionstocgf::mcp::serve_with(std::io::stdin().lock(), std::io::stdout(), Some(&driver)) {
                        eprintln!("3dtocgf: {e}");
                    }
                    driver.app.exit(0);
                });
            }
            Ok(())
        })
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![load_model, convert, list_collections, progress, tool_list, run_tool, ui_reply, ui_ready])
        .run(tauri::generate_context!())
        .expect("the window could not start");
}
