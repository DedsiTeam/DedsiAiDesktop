use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const MAX_DETAIL: usize = 3000;
const MAX_STEPS: usize = 120;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentStep {
    pub id: String,
    pub kind: String,
    pub tool: String,
    pub title: String,
    pub status: String,
    pub input: String,
    pub output: String,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentActivity {
    pub conversation_id: String,
    pub status: String,
    pub step_count: usize,
    pub failed_count: usize,
    pub current_action: Option<String>,
    pub last_reply: Option<String>,
    pub updated_at: Option<i64>,
    pub steps: Vec<SubagentStep>,
}

fn check_conversation_id(id: &str) -> Result<()> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        bail!("无效的子智能体 ID");
    }
    Ok(())
}

fn brain_logs_dir(conversation_id: &str) -> PathBuf {
    super::acp::home_dir()
        .join(".gemini")
        .join("antigravity-cli")
        .join("brain")
        .join(conversation_id)
        .join(".system_generated")
        .join("logs")
}

fn uri_to_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("file://") {
        let decoded = percent_decode(rest);
        #[cfg(windows)]
        let decoded = decoded.strip_prefix('/').unwrap_or(&decoded).to_owned();
        return Some(PathBuf::from(decoded));
    }
    Some(PathBuf::from(trimmed))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn resolve_log_file(conversation_id: &str, log_path: Option<&str>) -> Option<PathBuf> {
    let default_dir = brain_logs_dir(conversation_id);
    let mut candidates = Vec::new();
    if let Some(raw) = log_path {
        if let Some(p) = uri_to_path(raw) {
            if let Some(dir) = p.parent() {
                candidates.push(dir.join("transcript_full.jsonl"));
            }
            candidates.push(p);
        }
    }
    candidates.push(default_dir.join("transcript_full.jsonl"));
    candidates.push(default_dir.join("transcript.jsonl"));
    candidates.into_iter().find(|p| p.is_file())
}

fn truncate(s: &str, limit: usize) -> String {
    if s.len() <= limit {
        return s.to_owned();
    }
    let mut end = limit;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

fn clean_generic_content(raw: &str) -> String {
    let mut lines = raw.lines().peekable();
    while let Some(line) = lines.peek() {
        if line.starts_with("Created At:")
            || line.starts_with("Completed At:")
            || line.starts_with("Duration:")
        {
            lines.next();
        } else {
            break;
        }
    }
    let rest: Vec<&str> = lines.collect();
    rest.join("\n").trim().to_owned()
}

fn classify_tool(name: &str) -> &'static str {
    match name {
        "read_file" | "view_file" | "view_file_outline" | "view_code_item" => "read",
        "write_file" | "edit_file" | "multi_replace_file_content" | "replace_file_content" | "write_to_file" => "edit",
        "run_command" | "command_status" | "send_command_input" => "run",
        "grep_search" | "find_by_name" | "list_dir" | "search_web" | "read_url_content" => "search",
        _ => "other",
    }
}

fn str_arg<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| args.get(*k)?.as_str()).filter(|s| !s.trim().is_empty())
}

fn shorten_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let parts: Vec<&str> = normalized.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() <= 3 {
        return path.to_owned();
    }
    parts[parts.len() - 3..].join("/")
}

fn summarize_tool_call(name: &str, args: &Value) -> (String, String) {
    let title = match name {
        "read_file" | "view_file" => str_arg(args, &["Path", "AbsolutePath", "path"])
            .map(|p| format!("读取 {}", shorten_path(p)))
            .unwrap_or_else(|| "读取文件".into()),
        "write_file" | "write_to_file" => str_arg(args, &["Path", "TargetFile", "path"])
            .map(|p| format!("写入 {}", shorten_path(p)))
            .unwrap_or_else(|| "写入文件".into()),
        "edit_file" | "replace_file_content" | "multi_replace_file_content" => {
            str_arg(args, &["Path", "TargetFile", "path"])
                .map(|p| format!("编辑 {}", shorten_path(p)))
                .unwrap_or_else(|| "编辑文件".into())
        }
        "run_command" => str_arg(args, &["toolSummary"])
            .map(|s| format!("执行 {s}"))
            .or_else(|| str_arg(args, &["CommandLine", "command"]).map(|c| format!("执行 {}", truncate(c.lines().next().unwrap_or(c), 72))))
            .unwrap_or_else(|| "执行命令".into()),
        "grep_search" => str_arg(args, &["Query", "query"])
            .map(|q| format!("搜索 {q}"))
            .unwrap_or_else(|| "搜索代码".into()),
        "find_by_name" => str_arg(args, &["Pattern", "SearchDirectory"])
            .map(|p| format!("查找 {p}"))
            .unwrap_or_else(|| "查找文件".into()),
        "list_dir" => str_arg(args, &["DirectoryPath", "path"])
            .map(|p| format!("查看目录 {}", shorten_path(p)))
            .unwrap_or_else(|| "查看目录".into()),
        "search_web" => str_arg(args, &["query", "Query"])
            .map(|q| format!("网页搜索 {q}"))
            .unwrap_or_else(|| "网页搜索".into()),
        "send_message" => "向主智能体汇报结果".into(),
        "generate_image" => str_arg(args, &["ImageName"])
            .map(|n| format!("生成图片 {n}"))
            .unwrap_or_else(|| "生成图片".into()),
        "invoke_subagent" => str_arg(args, &["Role", "TypeName"])
            .map(|r| format!("派发子智能体 {r}"))
            .unwrap_or_else(|| "派发子智能体".into()),
        other => other.to_owned(),
    };

    let input = if let Some(cmd) = str_arg(args, &["CommandLine", "command"]) {
        truncate(cmd, MAX_DETAIL)
    } else if let Some(msg) = (name == "send_message").then(|| str_arg(args, &["Message"])).flatten() {
        truncate(msg, MAX_DETAIL)
    } else if let Some(path) = str_arg(args, &["Path", "AbsolutePath", "TargetFile", "DirectoryPath", "path"]) {
        path.to_owned()
    } else if args.is_object() && !args.as_object().is_some_and(|m| m.is_empty()) {
        serde_json::to_string_pretty(args).map(|s| truncate(&s, MAX_DETAIL)).unwrap_or_default()
    } else {
        String::new()
    };

    (title, input)
}

fn file_mtime_ms(path: &Path) -> Option<i64> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    let dur = modified.duration_since(UNIX_EPOCH).ok()?;
    Some(dur.as_millis() as i64)
}

pub fn read_subagent_activity(conversation_id: &str, log_path: Option<&str>) -> Result<SubagentActivity> {
    check_conversation_id(conversation_id)?;
    let Some(file) = resolve_log_file(conversation_id, log_path) else {
        return Ok(SubagentActivity {
            conversation_id: conversation_id.to_owned(),
            status: "starting".into(),
            step_count: 0,
            failed_count: 0,
            current_action: Some("正在启动子智能体…".into()),
            last_reply: None,
            updated_at: None,
            steps: Vec::new(),
        });
    };

    let updated_at = file_mtime_ms(&file);
    let raw = std::fs::read_to_string(&file).map_err(|e| anyhow!("读取子智能体日志失败: {e}"))?;

    let mut steps: Vec<SubagentStep> = Vec::new();
    let mut pending_tool_indices: Vec<usize> = Vec::new();
    let mut next_pending = 0usize;
    let mut last_reply: Option<String> = None;
    let mut last_event_was_final_planner = false;
    let mut last_event_status = String::new();
    let mut sent_message_to_parent = false;
    let mut tool_count = 0usize;
    let mut failed_count = 0usize;

    for (line_idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let kind = obj["type"].as_str().unwrap_or_default();
        let status = obj["status"].as_str().unwrap_or_default();
        let created_at = obj["created_at"].as_str().map(str::to_owned);
        let step_index = obj["step_index"].as_u64().unwrap_or(line_idx as u64);

        last_event_status = status.to_owned();

        match kind {
            "PLANNER_RESPONSE" => {
                // Any leftover pending tool calls from an earlier planner response are settled once the model responds again.
                for &idx in &pending_tool_indices[next_pending..] {
                    if let Some(st) = steps.get_mut(idx) {
                        if st.status == "running" {
                            st.status = "done".into();
                        }
                    }
                }
                pending_tool_indices.clear();
                next_pending = 0;

                if let Some(thinking) = obj["thinking"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    steps.push(SubagentStep {
                        id: format!("thought-{step_index}"),
                        kind: "thought".into(),
                        tool: "other".into(),
                        title: "思考过程".into(),
                        status: "done".into(),
                        input: String::new(),
                        output: truncate(thinking, MAX_DETAIL),
                        created_at: created_at.clone(),
                    });
                }

                let tool_calls = obj["tool_calls"].as_array().cloned().unwrap_or_default();
                if !tool_calls.is_empty() {
                    last_event_was_final_planner = false;
                    for (tc_idx, tc) in tool_calls.iter().enumerate() {
                        let name = tc["name"].as_str().unwrap_or("tool");
                        let args = &tc["args"];
                        let (title, input) = summarize_tool_call(name, args);
                        if name == "send_message" {
                            if let Some(msg) = str_arg(args, &["Message"]) {
                                last_reply = Some(truncate(msg, MAX_DETAIL));
                            }
                            sent_message_to_parent = true;
                        }
                        tool_count += 1;
                        let step_idx = steps.len();
                        steps.push(SubagentStep {
                            id: format!("tool-{step_index}-{tc_idx}"),
                            kind: "tool".into(),
                            tool: classify_tool(name).into(),
                            title,
                            status: "running".into(),
                            input,
                            output: String::new(),
                            created_at: created_at.clone(),
                        });
                        pending_tool_indices.push(step_idx);
                    }
                } else {
                    if let Some(content) = obj["content"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        if last_reply.is_none() || !sent_message_to_parent {
                            last_reply = Some(truncate(content, MAX_DETAIL));
                        }
                        steps.push(SubagentStep {
                            id: format!("msg-{step_index}"),
                            kind: "message".into(),
                            tool: "other".into(),
                            title: "子智能体回复".into(),
                            status: "done".into(),
                            input: String::new(),
                            output: truncate(content, MAX_DETAIL),
                            created_at,
                        });
                    }
                    last_event_was_final_planner = status == "DONE";
                }
            }
            "GENERIC" => {
                last_event_was_final_planner = false;
                let cleaned = obj["content"].as_str().map(clean_generic_content).unwrap_or_default();
                let step_status = match status {
                    "ERROR" | "FAILED" => {
                        failed_count += 1;
                        "failed"
                    }
                    "DONE" => "done",
                    _ => "running",
                };
                if next_pending < pending_tool_indices.len() {
                    let target = pending_tool_indices[next_pending];
                    next_pending += 1;
                    if let Some(st) = steps.get_mut(target) {
                        st.status = step_status.into();
                        if !cleaned.is_empty() {
                            st.output = truncate(&cleaned, MAX_DETAIL);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let has_running_tool = steps.iter().any(|s| s.kind == "tool" && s.status == "running");
    let overall_status = if last_event_was_final_planner && !has_running_tool {
        "done"
    } else if last_event_status == "ERROR" && !has_running_tool && steps.is_empty() {
        "error"
    } else {
        "running"
    };

    let current_action = steps
        .iter()
        .rev()
        .find(|s| s.kind == "tool" && s.status == "running")
        .or_else(|| steps.iter().rev().find(|s| s.kind == "tool"))
        .map(|s| s.title.clone())
        .or_else(|| {
            if overall_status == "done" {
                Some("已完成任务".into())
            } else {
                Some("正在思考…".into())
            }
        });

    if steps.len() > MAX_STEPS {
        let drop = steps.len() - MAX_STEPS;
        steps.drain(0..drop);
    }

    Ok(SubagentActivity {
        conversation_id: conversation_id.to_owned(),
        status: overall_status.into(),
        step_count: tool_count,
        failed_count,
        current_action,
        last_reply,
        updated_at,
        steps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_subagent_transcript_steps_and_reply() {
        let stamp = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("dedsi-subagent-test-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("transcript_full.jsonl");
        let content = [
            r#"{"step_index":0,"source":"SYSTEM","type":"SYSTEM_MESSAGE","status":"DONE"}"#,
            r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","thinking":"先读 schema 文件","tool_calls":[{"name":"read_file","args":{"Path":"/repo/docs/schema.sql"}},{"name":"run_command","args":{"CommandLine":"dotnet build","toolSummary":"Build Core project"}}]}"#,
            r#"{"step_index":2,"source":"MODEL","type":"GENERIC","status":"DONE","content":"Created At: 2027-01-02T21:00:00+08:00\nCompleted At: 2027-01-02T21:00:01+08:00\nCREATE TABLE users();"}"#,
            r#"{"step_index":3,"source":"MODEL","type":"GENERIC","status":"ERROR","content":"Created At: 2027-01-02T21:00:01+08:00\nBuild failed"}"#,
            r#"{"step_index":4,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"send_message","args":{"Recipient":"parent-1","Message":"已完成建表并修复编译"}}]}"#,
            r#"{"step_index":5,"source":"MODEL","type":"GENERIC","status":"DONE","content":"Message sent"}"#,
            r#"{"step_index":6,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","content":"All done."}"#,
        ]
        .join("\n");
        std::fs::write(&log, content).unwrap();

        let uri = format!("file://{}", log.to_string_lossy());
        let act = read_subagent_activity("abc-123", Some(&uri)).unwrap();
        assert_eq!(act.status, "done");
        assert_eq!(act.step_count, 3);
        assert_eq!(act.failed_count, 1);
        assert_eq!(act.last_reply.as_deref(), Some("已完成建表并修复编译"));
        assert!(act.steps.iter().any(|s| s.kind == "thought" && s.output.contains("先读 schema")));
        assert!(act.steps.iter().any(|s| s.title.contains("读取") && s.status == "done"));
        assert!(act.steps.iter().any(|s| s.title.contains("执行 Build Core project") && s.status == "failed"));

        assert!(read_subagent_activity("../bad", None).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
