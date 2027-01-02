import type { ChatItem } from "../types";

export interface SubagentMeta {
  conversationId: string | null;
  logPath: string | null;
  role: string;
  typeName: string | null;
  model: string | null;
  workspace: string | null;
  prompt: string | null;
}

function parseJsonObject(text: string): Record<string, unknown> | null {
  const trimmed = text.trim();
  if (!trimmed.startsWith("{")) return null;
  try {
    const parsed = JSON.parse(trimmed);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

function readString(obj: Record<string, unknown> | null, ...keys: string[]): string | null {
  if (!obj) return null;
  for (const key of keys) {
    const value = obj[key];
    if (typeof value === "string" && value.trim()) return value.trim();
  }
  return null;
}

function extractOutputFields(output: string): { conversationId: string | null; logPath: string | null } {
  if (!output) return { conversationId: null, logPath: null };

  const jsonMatch = output.match(/\{[\s\S]*?"conversationId"\s*:[\s\S]*?\}/);
  if (jsonMatch) {
    const obj = parseJsonObject(jsonMatch[0]);
    const conversationId = readString(obj, "conversationId", "conversation_id");
    const logPath = readString(obj, "logAbsoluteUri", "logPath", "log_path");
    if (conversationId) return { conversationId, logPath };
  }

  const idMatch = output.match(/"conversationId"\s*:\s*"([a-zA-Z0-9-]+)"/);
  const logMatch = output.match(/"logAbsoluteUri"\s*:\s*"([^"]+)"/);
  return {
    conversationId: idMatch?.[1] ?? null,
    logPath: logMatch?.[1] ?? null,
  };
}

export function parseSubagentTool(item: ChatItem): SubagentMeta | null {
  if (item.kind !== "tool") return null;

  const inputObj = parseJsonObject(item.input);
  const roleFromInput = readString(inputObj, "Role", "role");
  const typeName = readString(inputObj, "TypeName", "typeName", "type_name");
  const prompt = readString(inputObj, "Prompt", "prompt");
  const model = readString(inputObj, "Model", "model");
  const workspace = readString(inputObj, "Workspace", "workspace");

  const { conversationId, logPath } = extractOutputFields(item.output);

  const looksLikeSubagentInput = Boolean((roleFromInput || typeName) && prompt);
  const looksLikeSubagentOutput =
    Boolean(conversationId) &&
    (/Created the following subagent/i.test(item.output) || Boolean(logPath));
  const looksLikeSubagentTitle = /invoke_subagent|subagent|子智能体/i.test(item.title);

  if (!looksLikeSubagentInput && !looksLikeSubagentOutput && !(looksLikeSubagentTitle && (prompt || conversationId))) {
    return null;
  }

  const role = roleFromInput || typeName || item.title || "子智能体";

  return {
    conversationId,
    logPath,
    role,
    typeName,
    model,
    workspace,
    prompt,
  };
}
