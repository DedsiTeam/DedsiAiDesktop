import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import type { AgentEvent, AgentId, InteractionReply, McpServer, McpStatus, Project, Quota, Session, SessionConfig, SlashCommand } from "./types";

export interface SessionSummary {
  id: string;
  title: string;
  updatedAt: number;
}

export interface OpenedSession {
  id: string;
  config: SessionConfig;
  history: AgentEvent[];
  commands: SlashCommand[];
}

export interface SessionEvent {
  agent: AgentId;
  sessionId: string;
  event: AgentEvent;
  seq?: number;
}

export interface ImageInput {
  mimeType: string;
  data: string;
}

export interface WorktreeInfo {
  trees: { path: string; branch: string }[];
  branches: string[];
  head: string;
}

export interface GitRepoRef {
  project: string;
  cwd: string;
}

export interface GitFile {
  path: string;
  origPath: string | null;
  staged: boolean;
  unstaged: boolean;
  untracked: boolean;
  status: string;
}

export interface GitCommit {
  hash: string;
  short: string;
  subject: string;
  author: string;
  time: number;
}

export interface GitRepoStatus {
  project: string;
  cwd: string;
  ok: boolean;
  error: string | null;
  unmanaged: boolean;
  branch: string;
  detached: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  dirty: number;
  branches: string[];
  files: GitFile[];
}

export interface TodoItemRecord {
  id: string;
  title: string;
  contentHtml: string;
  contentText: string;
  priority: 0 | 1 | 2;
  status: 0 | 1 | 2;
  createdAt: string;
  dueDate: string | null;
  completedAt: string | null;
}

export interface TodoCreatePayload {
  title: string;
  contentHtml: string;
  contentText: string;
  priority: 0 | 1 | 2;
  status: 0 | 1 | 2;
  dueDate: string | null;
}

export interface TodoUpdatePayload {
  id: string;
  title: string;
  contentHtml: string;
  contentText: string;
  priority: 0 | 1 | 2;
  status: 0 | 1 | 2;
  dueDate: string | null;
  completedAt: string | null;
}

export interface CanvasFolderRecord {
  id: string;
  name: string;
  canvasCount: number;
  parentId: string | null;
}

export interface CanvasDocumentRecord {
  id: string;
  title: string;
  description: string;
  updatedAt: number;
  folderId: string | null;
  folderName: string | null;
}

export interface CanvasViewRecord {
  x: number;
  y: number;
  zoom: number;
}

export interface CanvasContentRecord {
  view: CanvasViewRecord;
  items: unknown[];
}

export interface CodeTreeEntry {
  name: string;
  path: string;
  isDir: boolean;
  ext: string;
}

export interface CodeFileContent {
  path: string;
  content: string;
  size: number;
  binary: boolean;
  truncated: boolean;
}

export interface CodeSymbolLocation {
  path: string;
  line: number;
  column: number;
  kind: string;
  preview: string;
}

export interface DockPanePayload {
  agent: AgentId;
  projectPath: string;
  worktreePath: string | null;
  sessionId: string | null;
  sessionSnapshot?: Session | null;
}

export interface DockPaneEvent {
  agent: AgentId;
  projectPath: string;
  worktreePath: string | null;
  sessionId: string | null;
  transferId: string | null;
}

export interface SessionHandoffPayload {
  snapshot: Session;
  buffered: SessionEvent[];
  lastSeq: number;
}

export interface OpenPaneWindowPayload extends DockPanePayload {
  title: string;
}

export interface SubagentStep {
  id: string;
  kind: "thought" | "tool" | "message";
  tool: "read" | "edit" | "run" | "search" | "other";
  title: string;
  status: "running" | "done" | "failed";
  input: string;
  output: string;
  createdAt: string | null;
}

export interface SubagentActivity {
  conversationId: string;
  status: "starting" | "running" | "done" | "error";
  stepCount: number;
  failedCount: number;
  currentAction: string | null;
  lastReply: string | null;
  updatedAt: number | null;
  steps: SubagentStep[];
}

export const backend = {
  cliVersion: (agent: AgentId) => invoke<string | null>("cli_version", { agent }),
  cliUpdateAvailable: (agent: AgentId, current: string) =>
    invoke<string | null>("cli_update_available", { agent, current }),
  updateCli: (agent: AgentId) => invoke<void>("update_cli", { agent }),
  worktreeInfo: (project: string) => invoke<WorktreeInfo>("worktree_info", { project }),
  checkWorktree: (project: string, path: string) => invoke<void>("check_worktree", { project, path }),
  createWorktree: (project: string, branch: string, base: string | null) =>
    invoke<string>("create_worktree", { project, branch, base }),
  gitOverview: (repos: GitRepoRef[]) => invoke<GitRepoStatus[]>("git_overview", { repos }),
  gitDiff: (project: string, cwd: string, path: string, staged: boolean) =>
    invoke<string>("git_diff", { project, cwd, path, staged }),
  gitStage: (project: string, cwd: string, paths: string[]) =>
    invoke<GitRepoStatus>("git_stage", { project, cwd, paths }),
  gitUnstage: (project: string, cwd: string, paths: string[]) =>
    invoke<GitRepoStatus>("git_unstage", { project, cwd, paths }),
  gitCommit: (project: string, cwd: string, message: string) =>
    invoke<GitRepoStatus>("git_commit", { project, cwd, message }),
  gitCheckout: (project: string, cwd: string, branch: string) =>
    invoke<GitRepoStatus>("git_checkout", { project, cwd, branch }),
  gitPull: (project: string, cwd: string) => invoke<GitRepoStatus>("git_pull", { project, cwd }),
  gitPush: (project: string, cwd: string) => invoke<GitRepoStatus>("git_push", { project, cwd }),
  gitDiscard: (project: string, cwd: string, paths: string[], staged: boolean) =>
    invoke<GitRepoStatus>("git_discard", { project, cwd, paths, staged }),
  gitCreateBranch: (project: string, cwd: string, branch: string, base: string) =>
    invoke<GitRepoStatus>("git_create_branch", { project, cwd, branch, base }),
  gitDeleteBranch: (project: string, cwd: string, branch: string) =>
    invoke<GitRepoStatus>("git_delete_branch", { project, cwd, branch }),
  gitFetch: (project: string, cwd: string) => invoke<GitRepoStatus>("git_fetch", { project, cwd }),
  gitHistory: (project: string, cwd: string) => invoke<GitCommit[]>("git_history", { project, cwd }),
  gitCommitDiff: (project: string, cwd: string, hash: string) => invoke<string>("git_commit_diff", { project, cwd, hash }),
  bootstrap: () =>
    invoke<{ workspace: unknown; projects: Project[]; available: AgentId[] }>("bootstrap"),
  saveWorkspace: (workspace: unknown) => invoke<void>("save_workspace", { workspace }),
  createProject: (parentDir: string, name: string) => invoke<Project>("create_project", { parentDir, name }),
  addProject: (path: string) => invoke<Project>("add_project", { path }),
  removeProject: (path: string) => invoke<void>("remove_project", { path }),
  previewImage: (cwd: string, path: string) => invoke<string | null>("preview_image", { cwd, path }),
  listProjectFiles: (cwd: string, query: string) => invoke<string[]>("list_project_files", { cwd, query }),
  defaults: (agent: AgentId) => invoke<SessionConfig>("agent_defaults", { agent }),
  listSessions: (agent: AgentId, cwd: string) => invoke<SessionSummary[]>("list_sessions", { agent, cwd }),
  createSession: (agent: AgentId, cwd: string, project: string) =>
    invoke<OpenedSession>("create_session", { agent, cwd, project }),
  loadSession: (agent: AgentId, id: string, cwd: string, project: string) =>
    invoke<OpenedSession>("load_session", { agent, id, cwd, project }),
  listMcp: () => invoke<McpServer[]>("list_mcp"),
  saveMcp: (servers: McpServer[]) => invoke<McpServer[]>("save_mcp", { servers }),
  mcpStatus: () => invoke<McpStatus[]>("mcp_status"),
  send: (agent: AgentId, id: string, text: string, images: ImageInput[]) =>
    invoke<string | null>("send_prompt", { agent, id, text, images }),
  aiComplete: (agent: AgentId, prompt: string) =>
    invoke<string>("ai_complete", { agent, prompt }),
  revertTurn: (agent: AgentId, id: string, turn: string) =>
    invoke<void>("revert_turn", { agent, id, turn }),
  cancel: (agent: AgentId, id: string) => invoke<void>("cancel_prompt", { agent, id }),
  compact: (agent: AgentId, id: string) => invoke<void>("compact_session", { agent, id }),
  review: (agent: AgentId, id: string, instructions: string) => invoke<void>("review_session", { agent, id, instructions }),
  respond: (agent: AgentId, requestId: string, optionId: string) =>
    invoke<void>("respond_permission", { agent, requestId, optionId }),
  reply: (agent: AgentId, requestId: string, reply: InteractionReply) =>
    invoke<void>("respond_interaction", { agent, requestId, reply }),
  setModel: (agent: AgentId, id: string, model: string) =>
    invoke<SessionConfig>("set_model", { agent, id, model }),
  setMode: (agent: AgentId, id: string, mode: string) => invoke<SessionConfig>("set_mode", { agent, id, mode }),
  setEffort: (agent: AgentId, id: string, effort: string) =>
    invoke<SessionConfig>("set_effort", { agent, id, effort }),
  setPermission: (agent: AgentId, id: string, permission: string) =>
    invoke<SessionConfig>("set_permission", { agent, id, permission }),
  rename: (agent: AgentId, id: string, cwd: string, title: string) =>
    invoke<void>("rename_session", { agent, id, cwd, title }),
  remove: (agent: AgentId, id: string, cwd: string) => invoke<void>("delete_session", { agent, id, cwd }),
  quota: (agent: AgentId) => invoke<Quota>("agent_quota", { agent }),
  openLink: (url: string) => invoke<void>("open_link", { url }),
  openPath: (path: string) => invoke<void>("open_path", { path }),
  reveal: () => invoke<void>("reveal_main"),
  onEvent: (handler: (e: SessionEvent) => void) => listen<SessionEvent>("agent-event", (e) => handler(e.payload)),
  onDockPane: (handler: (payload: DockPaneEvent) => void) =>
    listen<DockPaneEvent>("dock-pane", (e) => handler(e.payload)),
  pickFolder: async (title = "选择项目目录") => {
    const picked = await open({ directory: true, multiple: false, title });
    return typeof picked === "string" ? picked : null;
  },
  pickImage: async () => {
    const picked = await open({
      directory: false,
      multiple: false,
      title: "选择图片",
      filters: [{ name: "图片", extensions: ["png", "jpg", "jpeg", "gif", "webp"] }],
    });
    return typeof picked === "string" ? picked : null;
  },
  pickMarkdown: async () => {
    const picked = await open({
      directory: false,
      multiple: false,
      title: "打开 Markdown 文件",
      filters: [{ name: "Markdown", extensions: ["md", "markdown", "mdx", "txt"] }],
    });
    return typeof picked === "string" ? picked : null;
  },
  pickJson: async (title = "选择 JSON 文件") => {
    const picked = await open({
      directory: false,
      multiple: false,
      title,
      filters: [{ name: "JSON", extensions: ["json"] }],
    });
    return typeof picked === "string" ? picked : null;
  },
  saveFile: async (title: string, defaultPath: string, filterName: string, extensions: string[]) => {
    const picked = await save({
      title,
      defaultPath,
      filters: [{ name: filterName, extensions }],
    });
    return typeof picked === "string" ? picked : null;
  },
  readTextFile: (path: string) => invoke<string>("read_text_file", { path }),
  writeTextFile: (path: string, content: string) => invoke<void>("write_text_file", { path, content }),
  readImageDataUrl: (path: string) => invoke<string>("read_image_data_url", { path }),
  todoList: () => invoke<TodoItemRecord[]>("todo_list"),
  todoCreate: (input: TodoCreatePayload) => invoke<TodoItemRecord>("todo_create", { input }),
  todoUpdate: (input: TodoUpdatePayload) => invoke<TodoItemRecord>("todo_update", { input }),
  todoDelete: (id: string) => invoke<boolean>("todo_delete", { id }),
  todoDeleteDone: () => invoke<number>("todo_delete_done"),
  canvasListFolders: () => invoke<CanvasFolderRecord[]>("canvas_list_folders"),
  canvasSaveFolder: (id: string | null, name: string, parentId: string | null) =>
    invoke<string>("canvas_save_folder", { id, name, parentId }),
  canvasDeleteFolderCascade: (folderIds: string[]) =>
    invoke<void>("canvas_delete_folder_cascade", { folderIds }),
  canvasList: () => invoke<CanvasDocumentRecord[]>("canvas_list"),
  canvasSave: (id: string | null, title: string, description: string, folderId: string | null) =>
    invoke<string>("canvas_save", { id, title, description, folderId }),
  canvasDeleteMany: (ids: string[]) => invoke<void>("canvas_delete_many", { ids }),
  canvasLoadContent: (id: string) => invoke<CanvasContentRecord>("canvas_load_content", { id }),
  canvasSaveContent: (id: string, view: CanvasViewRecord, items: unknown[]) =>
    invoke<void>("canvas_save_content", { id, view, items }),
  canvasSaveExport: (path: string, content: string, isBase64: boolean) =>
    invoke<void>("canvas_save_export", { path, content, isBase64 }),
  codeListDir: (root: string, rel = "") => invoke<CodeTreeEntry[]>("code_list_dir", { root, rel }),
  codeReadFile: (root: string, rel: string) => invoke<CodeFileContent>("code_read_file", { root, rel }),
  codeFindDefinitions: (root: string, currentFile: string, symbol: string) =>
    invoke<CodeSymbolLocation[]>("code_find_definitions", { root, currentFile, symbol }),
  openCodeWindow: (cwd: string, title: string) => invoke<void>("open_code_window", { cwd, title }),
  openPaneWindow: (payload: OpenPaneWindowPayload) => invoke<void>("open_pane_window", { ...payload }),
  dockPaneToMain: (payload: DockPanePayload) => invoke<void>("dock_pane_to_main", { payload }),
  takeSessionHandoff: (transferId: string) => invoke<SessionHandoffPayload | null>("take_session_handoff", { transferId }),
  closeCodeWindow: () => invoke<void>("close_code_window"),
  readSubagentActivity: (conversationId: string, logPath?: string | null) =>
    invoke<SubagentActivity>("read_subagent_activity", { conversationId, logPath: logPath ?? null }),
};

export function toImageInput(dataUrl: string): ImageInput {
  const comma = dataUrl.indexOf(",");
  return { mimeType: dataUrl.slice(5, dataUrl.indexOf(";")), data: dataUrl.slice(comma + 1) };
}
