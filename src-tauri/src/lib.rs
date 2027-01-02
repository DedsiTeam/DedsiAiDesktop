mod agents;
mod canvas;
mod cli;
mod code_viewer;
mod files;
mod git;
mod images;
#[cfg(target_os = "macos")]
mod macos;
mod mcp;
mod quota;
mod storage;
mod terminal;
mod todos;
mod tray;
mod worktree;

use agents::acp::AcpAdapter;
use agents::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use storage::{Project, Storage};
use tauri::{Emitter, Manager, RunEvent, State};

struct AiJobs {
    channels: std::sync::Mutex<HashMap<(String, String), tokio::sync::mpsc::UnboundedSender<AgentEvent>>>,
}

impl AiJobs {
    fn new() -> Self {
        Self { channels: std::sync::Mutex::new(HashMap::new()) }
    }

    fn register(&self, agent: &str, session_id: &str) -> tokio::sync::mpsc::UnboundedReceiver<AgentEvent> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        self.channels.lock().unwrap().insert((agent.to_owned(), session_id.to_owned()), tx);
        rx
    }

    fn unregister(&self, agent: &str, session_id: &str) {
        self.channels.lock().unwrap().remove(&(agent.to_owned(), session_id.to_owned()));
    }

    fn intercept(&self, event: &SessionEvent) -> bool {
        let guard = self.channels.lock().unwrap();
        if let Some(tx) = guard.get(&(event.agent.clone(), event.session_id.clone())) {
            let _ = tx.send(event.event.clone());
            true
        } else {
            false
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct EmittedSessionEvent {
    #[serde(flatten)]
    inner: SessionEvent,
    seq: u64,
}

struct PendingHandoff {
    agent: String,
    remote_id: String,
    snapshot: Value,
    buffered: Vec<EmittedSessionEvent>,
    created_at: Instant,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionHandoffPayload {
    snapshot: Value,
    buffered: Vec<EmittedSessionEvent>,
    last_seq: u64,
}

struct HandoffStore {
    seq: AtomicU64,
    next_id: AtomicU64,
    pending: std::sync::Mutex<HashMap<String, PendingHandoff>>,
}

impl HandoffStore {
    fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            next_id: AtomicU64::new(1),
            pending: std::sync::Mutex::new(HashMap::new()),
        }
    }

    fn stamp(&self, event: SessionEvent) -> EmittedSessionEvent {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        EmittedSessionEvent { inner: event, seq }
    }

    fn stage(&self, agent: String, remote_id: String, snapshot: Value) -> String {
        let id = format!("hf-{}", self.next_id.fetch_add(1, Ordering::SeqCst));
        let mut guard = self.pending.lock().unwrap();
        let now = Instant::now();
        guard.retain(|_, item| now.duration_since(item.created_at) < Duration::from_secs(60));
        guard.insert(
            id.clone(),
            PendingHandoff {
                agent,
                remote_id,
                snapshot,
                buffered: Vec::new(),
                created_at: now,
            },
        );
        id
    }

    fn record(&self, event: &EmittedSessionEvent) {
        let mut guard = self.pending.lock().unwrap();
        for item in guard.values_mut() {
            if item.agent == event.inner.agent && item.remote_id == event.inner.session_id {
                item.buffered.push(event.clone());
            }
        }
    }

    fn take(&self, transfer_id: &str) -> Option<SessionHandoffPayload> {
        let mut guard = self.pending.lock().unwrap();
        let item = guard.remove(transfer_id)?;
        let last_seq = item
            .buffered
            .last()
            .map(|e| e.seq)
            .unwrap_or_else(|| self.seq.load(Ordering::SeqCst));
        Some(SessionHandoffPayload {
            snapshot: item.snapshot,
            buffered: item.buffered,
            last_seq,
        })
    }
}

struct AppState {
    storage: Storage,
    agents: HashMap<String, Arc<dyn AgentAdapter>>,
    mcp: Arc<mcp::McpCatalog>,
    ai_jobs: Arc<AiJobs>,
    handoffs: Arc<HandoffStore>,
    ai_scratch: std::path::PathBuf,
}

impl AppState {
    fn agent(&self, id: &str) -> Result<Arc<dyn AgentAdapter>, String> {
        self.agents.get(id).cloned().ok_or_else(|| format!("暂不支持 {id}"))
    }
}

type CmdResult<T> = Result<T, String>;

fn saved_project_paths(state: &AppState) -> CmdResult<Vec<String>> {
    state
        .storage
        .projects()
        .map(|projects| projects.into_iter().map(|project| project.path).collect())
        .map_err(err)
}

#[tauri::command]
async fn git_overview(state: State<'_, AppState>, repos: Vec<git::RepoRef>) -> CmdResult<Vec<git::RepoStatus>> {
    let allowed = saved_project_paths(&state)?;
    Ok(git::overview(&allowed, repos).await)
}

#[tauri::command]
async fn git_diff(state: State<'_, AppState>, project: String, cwd: String, path: String, staged: bool) -> CmdResult<String> {
    let allowed = saved_project_paths(&state)?;
    git::diff(&allowed, &project, &cwd, &path, staged).await
}

#[tauri::command]
async fn git_stage(state: State<'_, AppState>, project: String, cwd: String, paths: Vec<String>) -> CmdResult<git::RepoStatus> {
    let allowed = saved_project_paths(&state)?;
    git::stage(&allowed, &project, &cwd, paths).await
}

#[tauri::command]
async fn git_unstage(state: State<'_, AppState>, project: String, cwd: String, paths: Vec<String>) -> CmdResult<git::RepoStatus> {
    let allowed = saved_project_paths(&state)?;
    git::unstage(&allowed, &project, &cwd, paths).await
}

#[tauri::command]
async fn git_commit(state: State<'_, AppState>, project: String, cwd: String, message: String) -> CmdResult<git::RepoStatus> {
    let allowed = saved_project_paths(&state)?;
    git::commit(&allowed, &project, &cwd, &message).await
}

#[tauri::command]
async fn git_checkout(state: State<'_, AppState>, project: String, cwd: String, branch: String) -> CmdResult<git::RepoStatus> {
    let allowed = saved_project_paths(&state)?;
    git::checkout(&allowed, &project, &cwd, &branch).await
}

#[tauri::command]
async fn git_pull(state: State<'_, AppState>, project: String, cwd: String) -> CmdResult<git::RepoStatus> {
    let allowed = saved_project_paths(&state)?;
    git::pull(&allowed, &project, &cwd).await
}

#[tauri::command]
async fn git_push(state: State<'_, AppState>, project: String, cwd: String) -> CmdResult<git::RepoStatus> {
    let allowed = saved_project_paths(&state)?;
    git::push(&allowed, &project, &cwd).await
}

#[tauri::command]
async fn git_discard(state: State<'_, AppState>, project: String, cwd: String, paths: Vec<String>, staged: bool) -> CmdResult<git::RepoStatus> {
    let allowed = saved_project_paths(&state)?;
    git::discard(&allowed, &project, &cwd, paths, staged).await
}

#[tauri::command]
async fn git_create_branch(state: State<'_, AppState>, project: String, cwd: String, branch: String, base: Option<String>) -> CmdResult<git::RepoStatus> {
    let allowed = saved_project_paths(&state)?;
    git::create_branch(&allowed, &project, &cwd, &branch, base.as_deref()).await
}

#[tauri::command]
async fn git_delete_branch(state: State<'_, AppState>, project: String, cwd: String, branch: String) -> CmdResult<git::RepoStatus> {
    let allowed = saved_project_paths(&state)?;
    git::delete_branch(&allowed, &project, &cwd, &branch).await
}

#[tauri::command]
async fn git_fetch(state: State<'_, AppState>, project: String, cwd: String) -> CmdResult<git::RepoStatus> {
    let allowed = saved_project_paths(&state)?;
    git::fetch(&allowed, &project, &cwd).await
}

#[tauri::command]
async fn git_history(state: State<'_, AppState>, project: String, cwd: String) -> CmdResult<Vec<git::GitCommit>> {
    let allowed = saved_project_paths(&state)?;
    git::history(&allowed, &project, &cwd).await
}

#[tauri::command]
async fn git_commit_diff(state: State<'_, AppState>, project: String, cwd: String, hash: String) -> CmdResult<String> {
    let allowed = saved_project_paths(&state)?;
    git::commit_diff(&allowed, &project, &cwd, &hash).await
}

fn err(e: anyhow::Error) -> String {
    e.to_string()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Bootstrap {
    workspace: Option<Value>,
    projects: Vec<Project>,
    available: Vec<String>,
}

#[tauri::command]
fn bootstrap(state: State<AppState>) -> CmdResult<Bootstrap> {
    Ok(Bootstrap {
        workspace: state.storage.get("workspace").map_err(err)?,
        projects: state.storage.projects().map_err(err)?,
        available: state.agents.keys().cloned().collect(),
    })
}

#[tauri::command]
fn save_workspace(state: State<AppState>, workspace: Value) -> CmdResult<()> {
    state.storage.set("workspace", &workspace).map_err(err)
}

fn native_separators(path: &str) -> String {
    if cfg!(windows) { path.replace('/', "\\") } else { path.to_owned() }
}

fn clean_dir_path(path: &str) -> String {
    let trimmed = path.trim().trim_matches('"');
    let mut clean = native_separators(trimmed);
    // 保留根目录：Windows 的 C:\ 和 Unix 的 /。
    let root_len = if cfg!(windows) { 3 } else { 1 };
    while clean.len() > root_len && clean.ends_with(std::path::MAIN_SEPARATOR) {
        clean.pop();
    }
    clean
}

fn validate_project_name(raw: &str) -> CmdResult<&str> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("请输入项目名称".to_owned());
    }
    if name == "." || name == ".." {
        return Err("项目名称不能为 . 或 ..".to_owned());
    }
    if name.ends_with('.') {
        return Err("项目名称不能以 . 结尾".to_owned());
    }
    const FORBIDDEN: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];
    if name.chars().any(|c| c.is_control() || FORBIDDEN.contains(&c)) {
        return Err("项目名称不能包含路径分隔符或非法字符".to_owned());
    }
    Ok(name)
}

fn create_project_dir(parent_dir: &str, name: &str) -> CmdResult<(String, String)> {
    let project_name = validate_project_name(name)?;
    let clean_parent = clean_dir_path(parent_dir);
    let parent = Path::new(&clean_parent);
    if clean_parent.is_empty() || !parent.is_absolute() || !parent.is_dir() {
        return Err(format!("存放目录不存在：{clean_parent}"));
    }
    let target = parent.join(project_name);
    if target.exists() {
        return Err(format!("目标目录已存在：{}", target.display()));
    }
    std::fs::create_dir(&target).map_err(|e| format!("创建项目目录失败：{e}"))?;
    let clean_target = clean_dir_path(&target.to_string_lossy());
    Ok((clean_target, project_name.to_owned()))
}

#[tauri::command]
fn create_project(state: State<AppState>, parent_dir: String, name: String) -> CmdResult<Project> {
    let (clean_target, project_name) = create_project_dir(&parent_dir, &name)?;
    let project = Project { path: clean_target, name: project_name };
    state.storage.touch_project(&project).map_err(err)?;
    Ok(project)
}

#[tauri::command]
fn add_project(state: State<AppState>, path: String) -> CmdResult<Project> {
    let clean = clean_dir_path(&path);
    let p = Path::new(&clean);
    if !p.is_absolute() || !p.is_dir() {
        return Err(format!("目录不存在：{clean}"));
    }
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| clean.clone());
    let existing = state.storage.projects().map_err(err)?;
    let project = existing
        .into_iter()
        .find(|x| x.path.eq_ignore_ascii_case(&clean))
        .unwrap_or(Project { path: clean, name });
    state.storage.touch_project(&project).map_err(err)?;
    Ok(project)
}

#[tauri::command]
fn remove_project(state: State<AppState>, path: String) -> CmdResult<()> {
    let clean = native_separators(path.trim().trim_matches('"'));
    state.storage.remove_project(&clean).map_err(err)
}

#[tauri::command]
async fn list_project_files(cwd: String, query: String) -> CmdResult<Vec<String>> {
    tauri::async_runtime::spawn_blocking(move || files::list_project_files(Path::new(&cwd), &query))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn agent_defaults(state: State<'_, AppState>, agent: String) -> CmdResult<SessionConfig> {
    state.agent(&agent)?.defaults().await.map_err(err)
}

#[tauri::command]
async fn list_sessions(state: State<'_, AppState>, agent: String, cwd: String) -> CmdResult<Vec<SessionSummary>> {
    state.agent(&agent)?.list_sessions(&cwd).await.map_err(err)
}

#[tauri::command]
async fn create_session(
    state: State<'_, AppState>,
    agent: String,
    cwd: String,
    project: Option<String>,
) -> CmdResult<OpenedSession> {
    // 项目路径用来匹配 MCP 作用范围。worktree 会话的 cwd 和项目路径可能不同。
    let project = project.filter(|value| !value.is_empty()).unwrap_or_else(|| cwd.clone());
    state.agent(&agent)?.create_session(&cwd, &project).await.map_err(err)
}

#[tauri::command]
async fn load_session(
    state: State<'_, AppState>,
    agent: String,
    id: String,
    cwd: String,
    project: Option<String>,
) -> CmdResult<OpenedSession> {
    let project = project.filter(|value| !value.is_empty()).unwrap_or_else(|| cwd.clone());
    state.agent(&agent)?.load_session(&id, &cwd, &project).await.map_err(err)
}

/// 返回应用级 MCP 列表。
#[tauri::command]
fn list_mcp(state: State<AppState>) -> CmdResult<Vec<mcp::McpServer>> {
    Ok(state.mcp.list())
}

/// 保存 MCP 列表，保存后下次打开会话生效。
#[tauri::command]
fn save_mcp(state: State<AppState>, servers: Vec<mcp::McpServer>) -> CmdResult<Vec<mcp::McpServer>> {
    state.mcp.save(&state.storage, servers).map_err(err)
}

/// 检查各连接器当前是否可用。
#[tauri::command]
async fn mcp_status(state: State<'_, AppState>) -> CmdResult<Vec<mcp::McpStatus>> {
    let servers = state.mcp.list();
    Ok(mcp::probe(&servers).await)
}

#[tauri::command]
async fn send_prompt(
    state: State<'_, AppState>,
    agent: String,
    id: String,
    text: String,
    images: Vec<ImageInput>,
) -> CmdResult<Option<String>> {
    state.agent(&agent)?.prompt(&id, text, images).await.map_err(err)
}

#[tauri::command]
async fn ai_complete(state: State<'_, AppState>, agent: String, prompt: String) -> CmdResult<String> {
    let prompt = prompt.trim().to_owned();
    if prompt.is_empty() {
        return Err("请输入提示词内容".into());
    }
    let adapter = state.agent(&agent)?;
    std::fs::create_dir_all(&state.ai_scratch).map_err(|e| e.to_string())?;
    let cwd = state.ai_scratch.to_string_lossy().into_owned();
    let opened = adapter.create_session(&cwd, &cwd).await.map_err(err)?;
    let session_id = opened.id;
    let mut rx = state.ai_jobs.register(&agent, &session_id);

    let send_res = adapter.prompt(&session_id, prompt, Vec::new()).await;
    let result: Result<String, String> = match send_res {
        Err(e) => Err(err(e)),
        Ok(_) => {
            let mut output = String::new();
            let mut turn_error: Option<String> = None;
            let collect = async {
                while let Some(ev) = rx.recv().await {
                    match ev {
                        AgentEvent::Text { text } => output.push_str(&text),
                        AgentEvent::Permission { request_id, options, .. } => {
                            let reject = options
                                .iter()
                                .find(|o| o.kind.starts_with("reject"))
                                .or_else(|| options.last())
                                .map(|o| o.id.clone());
                            if let Some(opt_id) = reject {
                                let _ = adapter.respond_permission(&request_id, &opt_id).await;
                            }
                        }
                        AgentEvent::Question { request_id, .. } | AgentEvent::PlanApproval { request_id, .. } => {
                            let _ = adapter.respond_interaction(&request_id, InteractionReply::Skip).await;
                        }
                        AgentEvent::TurnEnd { error, .. } => {
                            turn_error = error;
                            break;
                        }
                        _ => {}
                    }
                }
            };
            match tokio::time::timeout(std::time::Duration::from_secs(90), collect).await {
                Ok(()) => {
                    let trimmed = output.trim().to_owned();
                    if !trimmed.is_empty() {
                        Ok(trimmed)
                    } else if let Some(e) = turn_error {
                        Err(e)
                    } else {
                        Err("AI 未返回有效内容".into())
                    }
                }
                Err(_) => {
                    let _ = adapter.cancel(&session_id).await;
                    Err("AI 生成超时，请重试".into())
                }
            }
        }
    };

    state.ai_jobs.unregister(&agent, &session_id);
    let _ = adapter.delete_session(&session_id, &cwd).await;
    result
}

#[tauri::command]
async fn revert_turn(state: State<'_, AppState>, agent: String, id: String, turn: String) -> CmdResult<()> {
    state.agent(&agent)?.revert_turn(&id, &turn).await.map_err(err)
}

#[tauri::command]
async fn cancel_prompt(state: State<'_, AppState>, agent: String, id: String) -> CmdResult<()> {
    state.agent(&agent)?.cancel(&id).await.map_err(err)
}

#[tauri::command]
async fn compact_session(state: State<'_, AppState>, agent: String, id: String) -> CmdResult<()> {
    state.agent(&agent)?.compact_session(&id).await.map_err(err)
}

#[tauri::command]
async fn review_session(state: State<'_, AppState>, agent: String, id: String, instructions: String) -> CmdResult<()> {
    state.agent(&agent)?.review_session(&id, &instructions).await.map_err(err)
}

#[tauri::command]
async fn respond_permission(
    state: State<'_, AppState>,
    agent: String,
    request_id: String,
    option_id: String,
) -> CmdResult<()> {
    state.agent(&agent)?.respond_permission(&request_id, &option_id).await.map_err(err)
}

#[tauri::command]
async fn respond_interaction(
    state: State<'_, AppState>,
    agent: String,
    request_id: String,
    reply: InteractionReply,
) -> CmdResult<()> {
    state.agent(&agent)?.respond_interaction(&request_id, reply).await.map_err(err)
}

#[tauri::command]
async fn set_model(state: State<'_, AppState>, agent: String, id: String, model: String) -> CmdResult<SessionConfig> {
    state.agent(&agent)?.set_model(&id, &model).await.map_err(err)
}

#[tauri::command]
async fn set_mode(state: State<'_, AppState>, agent: String, id: String, mode: String) -> CmdResult<SessionConfig> {
    state.agent(&agent)?.set_mode(&id, &mode).await.map_err(err)
}

#[tauri::command]
async fn set_effort(state: State<'_, AppState>, agent: String, id: String, effort: String) -> CmdResult<SessionConfig> {
    state.agent(&agent)?.set_effort(&id, &effort).await.map_err(err)
}

#[tauri::command]
async fn set_permission(
    state: State<'_, AppState>,
    agent: String,
    id: String,
    permission: String,
) -> CmdResult<SessionConfig> {
    state.agent(&agent)?.set_permission(&id, &permission).await.map_err(err)
}

#[tauri::command]
async fn rename_session(
    state: State<'_, AppState>,
    agent: String,
    id: String,
    cwd: String,
    title: String,
) -> CmdResult<()> {
    state.agent(&agent)?.rename_session(&id, &cwd, &title).await.map_err(err)
}

#[tauri::command]
async fn delete_session(state: State<'_, AppState>, agent: String, id: String, cwd: String) -> CmdResult<()> {
    state.agent(&agent)?.delete_session(&id, &cwd).await.map_err(err)
}

#[tauri::command]
async fn agent_quota(agent: String) -> quota::Quota {
    quota::fetch(&agent).await
}

fn reveal_path(path: &Path) -> CmdResult<()> {
    if !path.exists() {
        return Err(format!("文件不存在：{}", path.display()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let native = path.to_string_lossy().replace('/', "\\");
        if path.is_dir() {
            std::process::Command::new("explorer")
                .arg(&native)
                .spawn()
                .map_err(|e| e.to_string())?;
        } else {
            // Reveal in Explorer instead of executing arbitrary files.
            std::process::Command::new("explorer")
                .raw_arg(format!("/select,\"{native}\""))
                .spawn()
                .map_err(|e| e.to_string())?;
        }
    }
    #[cfg(target_os = "macos")]
    macos::reveal(path)?;
    Ok(())
}

#[tauri::command]
fn open_path(path: String) -> CmdResult<()> {
    let path = Path::new(path.trim());
    if !path.is_absolute() {
        return Err("只能打开本地路径".into());
    }
    reveal_path(path)
}

#[tauri::command]
fn open_link(url: String) -> CmdResult<()> {
    let parsed = tauri::Url::parse(&url).map_err(|e| e.to_string())?;
    if parsed.scheme() == "file" {
        if parsed.host_str().is_some_and(|h| !h.is_empty() && h != "localhost") {
            return Err("只能打开本地文件".into());
        }
        let path = parsed.to_file_path().map_err(|_| "无效的文件路径".to_string())?;
        return reveal_path(&path);
    }
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("只能打开网页链接".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", parsed.as_str()])
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    macos::open_url(parsed.as_str())?;
    Ok(())
}

#[cfg(windows)]
fn disable_webview_menu(app: &tauri::App) {
    let Some(window) = app.get_webview_window("main") else { return };
    let _ = window.with_webview(|webview| unsafe {
        let Ok(core) = webview.controller().CoreWebView2() else { return };
        let Ok(settings) = core.Settings() else { return };
        let _ = settings.SetAreDefaultContextMenusEnabled(false);
        if !cfg!(debug_assertions) {
            let _ = settings.SetAreDevToolsEnabled(false);
        }
    });
}

#[cfg(not(windows))]
fn disable_webview_menu(_app: &tauri::App) {}

/// Windows drops toasts unless the app identity is registered for this user.
#[cfg(windows)]
fn register_toast_identity(app: &tauri::App) {
    use std::os::windows::ffi::OsStrExt;
    let id = app.config().identifier.clone();
    let name = app.config().product_name.clone().unwrap_or_else(|| "DedsiAiCodingDesktop".into());
    let wide: Vec<u16> = std::ffi::OsStr::new(&id).encode_wide().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(wide.as_ptr());
    }
    if let Ok((key, _)) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .create_subkey(format!(r"Software\Classes\AppUserModelId\{id}"))
    {
        let _ = key.set_value("DisplayName", &name);
    }
}

#[cfg(windows)]
#[link(name = "shell32")]
unsafe extern "system" {
    fn SetCurrentProcessExplicitAppUserModelID(app_id: *const u16) -> i32;
}

#[cfg(not(windows))]
fn register_toast_identity(_app: &tauri::App) {}

#[tauri::command]
fn todo_list(state: State<AppState>) -> CmdResult<Vec<todos::TodoItem>> {
    todos::list(&state.storage).map_err(err)
}

#[tauri::command]
fn todo_create(state: State<AppState>, input: todos::TodoCreateInput) -> CmdResult<todos::TodoItem> {
    todos::create(&state.storage, input).map_err(err)
}

#[tauri::command]
fn todo_update(state: State<AppState>, input: todos::TodoUpdateInput) -> CmdResult<todos::TodoItem> {
    todos::update(&state.storage, input).map_err(err)
}

#[tauri::command]
fn todo_delete(state: State<AppState>, id: String) -> CmdResult<bool> {
    todos::delete(&state.storage, &id).map_err(err)
}

#[tauri::command]
fn todo_delete_done(state: State<AppState>) -> CmdResult<usize> {
    todos::delete_done(&state.storage).map_err(err)
}

#[tauri::command]
fn canvas_list_folders(state: State<AppState>) -> CmdResult<Vec<canvas::CanvasFolder>> {
    canvas::list_folders(&state.storage).map_err(err)
}

#[tauri::command]
fn canvas_save_folder(
    state: State<AppState>,
    id: Option<String>,
    name: String,
    parent_id: Option<String>,
) -> CmdResult<String> {
    canvas::save_folder(&state.storage, id, name, parent_id).map_err(err)
}

#[tauri::command]
fn canvas_delete_folder_cascade(state: State<AppState>, folder_ids: Vec<String>) -> CmdResult<()> {
    canvas::delete_folder_cascade(&state.storage, folder_ids).map_err(err)
}

#[tauri::command]
fn canvas_list(state: State<AppState>) -> CmdResult<Vec<canvas::CanvasDocument>> {
    canvas::list_canvases(&state.storage).map_err(err)
}

#[tauri::command]
fn canvas_save(
    state: State<AppState>,
    id: Option<String>,
    title: String,
    description: String,
    folder_id: Option<String>,
) -> CmdResult<String> {
    canvas::save_canvas(&state.storage, id, title, description, folder_id).map_err(err)
}

#[tauri::command]
fn canvas_delete_many(state: State<AppState>, ids: Vec<String>) -> CmdResult<()> {
    canvas::delete_canvases(&state.storage, ids).map_err(err)
}

#[tauri::command]
fn canvas_load_content(state: State<AppState>, id: String) -> CmdResult<canvas::CanvasContent> {
    canvas::load_content(&state.storage, &id).map_err(err)
}

#[tauri::command]
fn canvas_save_content(
    state: State<AppState>,
    id: String,
    view: canvas::CanvasView,
    items: Vec<Value>,
) -> CmdResult<()> {
    canvas::save_content(&state.storage, &id, view, items).map_err(err)
}

#[tauri::command]
fn canvas_save_export(path: String, content: String, is_base64: bool) -> CmdResult<()> {
    canvas::save_export_file(&path, &content, is_base64).map_err(err)
}

#[tauri::command]
fn code_list_dir(root: String, rel: String) -> CmdResult<Vec<code_viewer::CodeTreeEntry>> {
    code_viewer::list_dir(Path::new(&root), &rel)
}

#[tauri::command]
fn code_read_file(root: String, rel: String) -> CmdResult<code_viewer::CodeFileContent> {
    code_viewer::read_file(Path::new(&root), &rel)
}

#[tauri::command]
fn code_find_definitions(root: String, current_file: String, symbol: String) -> CmdResult<Vec<code_viewer::CodeSymbolLocation>> {
    code_viewer::find_definitions(Path::new(&root), &current_file, &symbol)
}

fn url_encode_param(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn fnv1a_64(input: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn pane_window_label(agent: &str, project_path: &str, worktree_path: Option<&str>) -> String {
    let norm = |value: &str| value.replace('\\', "/").trim_end_matches('/').to_lowercase();
    let key = format!(
        "{}|{}|{}",
        agent.trim().to_lowercase(),
        norm(project_path),
        worktree_path.map(norm).unwrap_or_default()
    );
    format!("pane-{:016x}", fnv1a_64(&key))
}

fn build_sub_window(
    app: &tauri::AppHandle,
    label: &str,
    query: String,
    title: &str,
    width: f64,
    height: f64,
    min_width: f64,
    min_height: f64,
) -> CmdResult<()> {
    let window = tauri::WebviewWindowBuilder::new(app, label, tauri::WebviewUrl::App(query.into()))
        .title(title)
        .inner_size(width, height)
        .min_inner_size(min_width, min_height)
        .center()
        .background_color(tauri::window::Color(0xf5, 0xf5, 0xf5, 0xff))
        .build()
        .map_err(|e| e.to_string())?;
    let _ = window.show();
    let _ = window.set_focus();
    Ok(())
}

#[tauri::command]
fn open_code_window(app: tauri::AppHandle, cwd: String, title: String) -> CmdResult<()> {
    if let Some(existing) = app.get_webview_window("code-viewer") {
        let _ = existing.destroy();
    }
    let query = format!(
        "index.html?mode=code&cwd={}&title={}",
        url_encode_param(&cwd),
        url_encode_param(&title)
    );
    let win_title = if title.trim().is_empty() {
        "代码查看器".to_owned()
    } else {
        format!("{} — 代码查看器", title.trim())
    };
    build_sub_window(&app, "code-viewer", query, &win_title, 1440.0, 900.0, 960.0, 640.0)
}

#[tauri::command]
fn open_pane_window(
    app: tauri::AppHandle,
    state: State<AppState>,
    agent: String,
    project_path: String,
    worktree_path: Option<String>,
    session_id: Option<String>,
    session_snapshot: Option<Value>,
    title: String,
) -> CmdResult<()> {
    let clean_worktree = worktree_path.filter(|value| !value.trim().is_empty());
    let clean_session = session_id.filter(|value| !value.trim().is_empty());
    let label = pane_window_label(&agent, &project_path, clean_worktree.as_deref());
    if let Some(existing) = app.get_webview_window(&label) {
        let _ = existing.unminimize();
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }
    let transfer_id = match (clean_session.as_ref(), session_snapshot) {
        (Some(remote_id), Some(snapshot)) => Some(state.handoffs.stage(agent.clone(), remote_id.clone(), snapshot)),
        _ => None,
    };
    let mut query = format!(
        "index.html?mode=pane&agent={}&project={}",
        url_encode_param(&agent),
        url_encode_param(&project_path)
    );
    if let Some(worktree) = clean_worktree {
        query.push_str("&worktree=");
        query.push_str(&url_encode_param(&worktree));
    }
    if let Some(session) = clean_session {
        query.push_str("&session=");
        query.push_str(&url_encode_param(&session));
    }
    if let Some(transfer) = transfer_id {
        query.push_str("&transfer=");
        query.push_str(&url_encode_param(&transfer));
    }
    let win_title = if title.trim().is_empty() {
        "DedsiAiCodingDesktop".to_owned()
    } else {
        title.trim().to_owned()
    };
    build_sub_window(&app, &label, query, &win_title, 1180.0, 820.0, 640.0, 520.0)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DockPanePayload {
    agent: String,
    project_path: String,
    worktree_path: Option<String>,
    session_id: Option<String>,
    #[serde(default)]
    session_snapshot: Option<Value>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DockPaneEvent {
    agent: String,
    project_path: String,
    worktree_path: Option<String>,
    session_id: Option<String>,
    transfer_id: Option<String>,
}

#[tauri::command]
fn dock_pane_to_main(
    app: tauri::AppHandle,
    state: State<AppState>,
    window: tauri::WebviewWindow,
    payload: DockPanePayload,
) -> CmdResult<()> {
    let clean_session = payload.session_id.filter(|value| !value.trim().is_empty());
    let transfer_id = match (clean_session.as_ref(), payload.session_snapshot) {
        (Some(remote_id), Some(snapshot)) => {
            Some(state.handoffs.stage(payload.agent.clone(), remote_id.clone(), snapshot))
        }
        _ => None,
    };
    tray::show_main(&app);
    app.emit_to(
        "main",
        "dock-pane",
        DockPaneEvent {
            agent: payload.agent,
            project_path: payload.project_path,
            worktree_path: payload.worktree_path,
            session_id: clean_session,
            transfer_id,
        },
    )
    .map_err(|e| e.to_string())?;
    if window.label() != "main" {
        let _ = window.destroy();
    }
    Ok(())
}

#[tauri::command]
fn take_session_handoff(state: State<AppState>, transfer_id: String) -> CmdResult<Option<SessionHandoffPayload>> {
    Ok(state.handoffs.take(&transfer_id))
}

#[tauri::command]
fn close_code_window(app: tauri::AppHandle) -> CmdResult<()> {
    tray::show_main(&app);
    Ok(())
}

#[tauri::command]
fn read_image_data_url(path: String) -> CmdResult<String> {
    canvas::read_image_data_url(&path).map_err(err)
}

#[tauri::command]
fn read_text_file(path: String) -> CmdResult<String> {
    std::fs::read_to_string(&path).map_err(|e| format!("读取文件失败: {e}"))
}

#[tauri::command]
fn write_text_file(path: String, content: String) -> CmdResult<()> {
    let target = Path::new(&path);
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
        }
    }
    std::fs::write(target, content.as_bytes()).map_err(|e| format!("写入文件失败: {e}"))
}

#[tauri::command]
fn read_subagent_activity(
    conversation_id: String,
    log_path: Option<String>,
) -> CmdResult<agents::subagent::SubagentActivity> {
    agents::subagent::read_subagent_activity(&conversation_id, log_path.as_deref()).map_err(err)
}

#[tauri::command]
fn reveal_main(app: tauri::AppHandle) {
    tray::show_main(&app);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(target_os = "macos")]
    macos::inherit_shell_path();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| tray::show_main(app)))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .manage(terminal::Terminals::default())
        .on_page_load(|webview, payload| {
            // A reloaded page cannot reuse the old IPC channels.
            if webview.label() == "main" && matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
                webview.state::<terminal::Terminals>().shutdown();
            }
        })
        .setup(|app| {
            let dir = match std::env::var_os("DEDSI_DATA_DIR") {
                Some(d) => d.into(),
                None => app.path().app_data_dir()?,
            };
            let storage = Storage::open(&dir.join("dedsi.db"))?;
            let mcp = Arc::new(mcp::McpCatalog::load(&storage)?);

            let handle = app.handle().clone();
            let ai_jobs = Arc::new(AiJobs::new());
            let ai_jobs_sink = ai_jobs.clone();
            let handoffs = Arc::new(HandoffStore::new());
            let handoffs_sink = handoffs.clone();
            let sink: EventSink = Arc::new(move |event| {
                if ai_jobs_sink.intercept(&event) {
                    return;
                }
                let stamped = handoffs_sink.stamp(event);
                handoffs_sink.record(&stamped);
                let _ = handle.emit("agent-event", stamped);
            });
            let mut agents: HashMap<String, Arc<dyn AgentAdapter>> = HashMap::new();
            if agents::grok::find_executable().is_some() {
                let prefs = agents::acp::PermissionStore::open(dir.join("grok-permissions.json"));
                agents.insert(
                    "grok".into(),
                    Arc::new(
                        AcpAdapter::new(agents::grok::Grok, sink.clone())
                            .with_permissions(prefs)
                            .with_mcp(mcp.clone()),
                    ),
                );
            }
            if agents::agy::find_executable().is_some() {
                agents.insert(
                    "agy".into(),
                    Arc::new(agents::agy::AgyAdapter::new(sink.clone(), dir.join("agy-defaults.json"), mcp.clone())),
                );
            }
            if agents::codex::find_executable().is_some() {
                agents.insert("codex".into(), Arc::new(agents::codex::CodexAdapter::new(sink, mcp.clone())));
            }
            let ai_scratch = dir.join("ai-scratch");
            app.manage(AppState { storage, agents, mcp, ai_jobs, handoffs, ai_scratch });
            // 开发版窗口标题带 Dev，避免和安装版看混。
            if let (Some(window), Some(name)) = (app.get_webview_window("main"), app.config().product_name.clone()) {
                let _ = window.set_title(&name);
            }
            tray::setup(app)?;
            disable_webview_menu(app);
            register_toast_identity(app);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            bootstrap,
            cli::cli_version,
            cli::cli_update_available,
            cli::update_cli,
            terminal::terminal_open,
            terminal::terminal_write,
            terminal::terminal_resize,
            terminal::terminal_ack,
            terminal::terminal_close,
            save_workspace,
            worktree::worktree_info,
            worktree::check_worktree,
            worktree::create_worktree,
            git_overview,
            git_diff,
            git_stage,
            git_unstage,
            git_commit,
            git_checkout,
            git_pull,
            git_push,
            git_discard,
            git_create_branch,
            git_delete_branch,
            git_fetch,
            git_history,
            git_commit_diff,
            create_project,
            add_project,
            remove_project,
            list_project_files,
            images::preview_image,
            agent_defaults,
            list_sessions,
            create_session,
            load_session,
            list_mcp,
            save_mcp,
            mcp_status,
            send_prompt,
            ai_complete,
            cancel_prompt,
            revert_turn,
            compact_session,
            review_session,
            respond_permission,
            respond_interaction,
            set_model,
            set_mode,
            set_effort,
            set_permission,
            rename_session,
            delete_session,
            agent_quota,
            open_link,
            open_path,
            reveal_main,
            todo_list,
            todo_create,
            todo_update,
            todo_delete,
            todo_delete_done,
            canvas_list_folders,
            canvas_save_folder,
            canvas_delete_folder_cascade,
            canvas_list,
            canvas_save,
            canvas_delete_many,
            canvas_load_content,
            canvas_save_content,
            canvas_save_export,
            code_list_dir,
            code_read_file,
            code_find_definitions,
            open_code_window,
            open_pane_window,
            dock_pane_to_main,
            take_session_handoff,
            close_code_window,
            read_image_data_url,
            read_text_file,
            write_text_file,
            read_subagent_activity
        ])
        .build(tauri::generate_context!())
        .expect("failed to build DedsiAiCodingDesktop")
        .run(|app, event| {
            match event {
                RunEvent::WindowEvent { label, event: tauri::WindowEvent::CloseRequested { api, .. }, .. } => {
                    if label == "main" {
                        if let Some(window) = app.get_webview_window(&label) {
                            api.prevent_close();
                            let _ = window.hide();
                        }
                    } else if label == "code-viewer" {
                        // Allow code viewer window to close independently without affecting main window.
                    }
                }
                RunEvent::WindowEvent { label, event: tauri::WindowEvent::Destroyed, .. } if label == "main" => {
                    app.state::<terminal::Terminals>().shutdown();
                    for agent in app.state::<AppState>().agents.values() {
                        agent.shutdown();
                    }
                    app.exit(0);
                }
                // 关闭窗口后应用仍在后台，点击程序坞图标时重新显示。
                #[cfg(target_os = "macos")]
                RunEvent::Reopen { .. } => tray::show_main(app),
                RunEvent::Exit => {
                    app.state::<terminal::Terminals>().shutdown();
                    for agent in app.state::<AppState>().agents.values() {
                        agent.shutdown();
                    }
                    drop(app.remove_tray_by_id(tray::TRAY_ID));
                    app.cleanup_before_exit();
                    std::process::exit(0);
                }
                _ => {}
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_chinese_and_english_project_dirs() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("dedsi-create-project-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let parent = base.to_string_lossy().to_string();

        let (cn_path, cn_name) = create_project_dir(&parent, "  我的新项目 ").unwrap();
        assert_eq!(cn_name, "我的新项目");
        assert!(Path::new(&cn_path).is_dir());

        let (en_path, en_name) = create_project_dir(&parent, "my-app_01").unwrap();
        assert_eq!(en_name, "my-app_01");
        assert!(Path::new(&en_path).is_dir());

        assert!(create_project_dir(&parent, "我的新项目").is_err());
        assert!(create_project_dir(&parent, "").is_err());
        assert!(create_project_dir(&parent, "a/b").is_err());
        assert!(create_project_dir(&parent, "..").is_err());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn handoff_buffers_events_and_tracks_sequence() {
        let store = HandoffStore::new();
        let before = store.stamp(SessionEvent {
            agent: "codex".into(),
            session_id: "s1".into(),
            event: AgentEvent::Text { text: "before".into() },
        });
        store.record(&before);

        let transfer_id = store.stage("codex".into(), "s1".into(), serde_json::json!({ "id": "codex:s1" }));

        let matching = store.stamp(SessionEvent {
            agent: "codex".into(),
            session_id: "s1".into(),
            event: AgentEvent::Text { text: "during".into() },
        });
        store.record(&matching);

        let other = store.stamp(SessionEvent {
            agent: "codex".into(),
            session_id: "s2".into(),
            event: AgentEvent::Text { text: "other".into() },
        });
        store.record(&other);

        let taken = store.take(&transfer_id).expect("handoff should exist");
        assert_eq!(taken.buffered.len(), 1);
        assert_eq!(taken.buffered[0].seq, matching.seq);
        assert_eq!(taken.last_seq, matching.seq);
        assert!(store.take(&transfer_id).is_none());
    }
}
