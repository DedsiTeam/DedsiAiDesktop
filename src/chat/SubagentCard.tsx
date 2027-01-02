import { memo, useCallback, useEffect, useRef, useState } from "react";
import {
  Bot,
  Brain,
  Check,
  ChevronRight,
  FileText,
  MessageSquareText,
  PencilLine,
  RefreshCw,
  Search,
  Terminal,
  Wrench,
  X,
} from "lucide-react";
import { backend, type SubagentActivity, type SubagentStep } from "../backend";
import { sessionCwd } from "../agents";
import { useStore } from "../store";
import type { ChatItem, SessionStatus } from "../types";
import { Badge, CodeBlock, Collapsible, CopyButton, DiffView, IconButton, Indicator, Markdown, cx, parseDiff } from "../ui";
import type { SubagentMeta } from "./subagent";

const STEP_ICON = {
  read: FileText,
  edit: PencilLine,
  run: Terminal,
  search: Search,
  other: Wrench,
};

const POLL_INTERVAL_MS = 1200;

const openLink = (href: string) => {
  const task = /^(https?|file):\/\//i.test(href) ? backend.openLink(href) : backend.openPath(href);
  void task.catch((e) => useStore.getState().setError(String(e)));
};

function SubagentStepRow({ step, basePath }: { step: SubagentStep; basePath?: string | null }) {
  if (step.kind === "thought") {
    return (
      <Collapsible icon={<Brain size={12} />} title="思考过程">
        <p className="thought">{step.output}</p>
      </Collapsible>
    );
  }

  if (step.kind === "message") {
    return (
      <Collapsible icon={<MessageSquareText size={12} />} title={step.title}>
        <div className="subagent-step-markdown">
          <Markdown basePath={basePath} onLink={openLink}>
            {step.output}
          </Markdown>
        </div>
      </Collapsible>
    );
  }

  const Icon = STEP_ICON[step.tool] ?? Wrench;
  const extra =
    step.status === "running" ? (
      <Indicator variant="loading" />
    ) : step.status === "failed" ? (
      <X size={12} className="subagent-step-error" />
    ) : (
      <Check size={12} className="muted" />
    );

  const outputDiff = Boolean(step.output && parseDiff(step.output));
  const inputDiff = Boolean(step.input && parseDiff(step.input));

  return (
    <Collapsible icon={<Icon size={12} />} title={step.title} extra={extra}>
      <div className="tool-detail">
        {step.input && !outputDiff && (inputDiff ? <DiffView text={step.input} basePath={basePath} /> : <CodeBlock>{step.input}</CodeBlock>)}
        {step.output && (outputDiff ? <DiffView text={step.output} basePath={basePath} /> : <CodeBlock>{step.output}</CodeBlock>)}
        {!step.input && !step.output && <span className="muted">暂无详情</span>}
      </div>
    </Collapsible>
  );
}

export const SubagentCard = memo(function SubagentCard({
  item,
  meta,
  sessionId,
  sessionStatus,
}: {
  item: Extract<ChatItem, { kind: "tool" }>;
  meta: SubagentMeta;
  sessionId: string;
  sessionStatus: SessionStatus;
}) {
  const projectPath = useStore((s) => {
    const session = s.sessions[sessionId];
    return session ? sessionCwd(session) : undefined;
  });

  const [open, setOpen] = useState(false);
  const [activity, setActivity] = useState<SubagentActivity | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const inFlight = useRef(false);

  const fetchActivity = useCallback(
    async (manual = false) => {
      if (!meta.conversationId || inFlight.current) return;
      inFlight.current = true;
      if (manual) setRefreshing(true);
      try {
        const next = await backend.readSubagentActivity(meta.conversationId, meta.logPath);
        setActivity(next);
        setLoadError(null);
      } catch (e) {
        setLoadError(e instanceof Error ? e.message : String(e));
      } finally {
        inFlight.current = false;
        if (manual) setRefreshing(false);
      }
    },
    [meta.conversationId, meta.logPath],
  );

  useEffect(() => {
    if (!meta.conversationId) return;
    void fetchActivity(false);
  }, [meta.conversationId, meta.logPath, sessionStatus, fetchActivity]);

  const shouldPoll =
    Boolean(meta.conversationId) &&
    sessionStatus === "running" &&
    (!activity || activity.status === "starting" || activity.status === "running");

  useEffect(() => {
    if (!shouldPoll) return;
    const timer = window.setInterval(() => {
      void fetchActivity(false);
    }, POLL_INTERVAL_MS);
    return () => window.clearInterval(timer);
  }, [shouldPoll, fetchActivity]);

  const rawStatus =
    item.status === "failed"
      ? "error"
      : !meta.conversationId
        ? item.status === "running"
          ? "starting"
          : "done"
        : activity?.status ?? (sessionStatus === "running" ? "starting" : "done");

  const effectiveStatus =
    sessionStatus !== "running" && (rawStatus === "running" || rawStatus === "starting")
      ? "done"
      : rawStatus;

  const isRunning = effectiveStatus === "running" || effectiveStatus === "starting";
  const stepCount = activity?.stepCount ?? 0;
  const failedCount = activity?.failedCount ?? 0;
  const subtitle =
    loadError ||
    activity?.currentAction ||
    (effectiveStatus === "starting"
      ? "正在启动子智能体…"
      : effectiveStatus === "error"
        ? "子智能体执行失败"
        : "已完成任务");

  return (
    <div className={cx("subagent-card", isRunning && "is-running", effectiveStatus === "error" && "is-error")}>
      <div
        className="subagent-card__head"
        role="button"
        tabIndex={0}
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            setOpen((v) => !v);
          }
        }}
      >
        <div className="subagent-card__icon">
          <Bot size={15} />
        </div>
        <div className="subagent-card__main">
          <div className="subagent-card__title-row">
            <span className="subagent-card__role">{meta.role}</span>
            {meta.typeName && meta.typeName !== meta.role && <Badge>{meta.typeName}</Badge>}
            {meta.model && meta.model !== "inherit" && <Badge>{meta.model}</Badge>}
            {meta.workspace && meta.workspace !== "inherit" && <Badge>{meta.workspace}</Badge>}
          </div>
          <div className="subagent-card__subtitle" title={subtitle}>
            {subtitle}
          </div>
        </div>
        <div className="subagent-card__meta">
          {stepCount > 0 && (
            <span className="subagent-card__stat">
              {stepCount} 步{failedCount > 0 ? ` · ${failedCount} 失败` : ""}
            </span>
          )}
          <span className={cx("subagent-card__status", `is-${effectiveStatus}`)}>
            {isRunning ? (
              <>
                <Indicator variant="loading" />
                <span>{effectiveStatus === "starting" ? "启动中" : "运行中"}</span>
              </>
            ) : effectiveStatus === "error" ? (
              <>
                <X size={12} />
                <span>失败</span>
              </>
            ) : (
              <>
                <Check size={12} />
                <span>已完成</span>
              </>
            )}
          </span>
          <ChevronRight size={14} className={cx("subagent-card__chevron", open && "is-open")} />
        </div>
      </div>

      {open && (
        <div className="subagent-card__body">
          {meta.prompt && (
            <Collapsible icon={<MessageSquareText size={12} />} title="派发任务说明">
              <div className="subagent-card__prompt">{meta.prompt}</div>
            </Collapsible>
          )}

          {activity && activity.steps.length > 0 ? (
            <div className="subagent-card__steps">
              {activity.steps.map((step) => (
                <SubagentStepRow key={step.id} step={step} basePath={projectPath} />
              ))}
            </div>
          ) : (
            <div className="subagent-card__empty">
              {loadError
                ? `读取进度失败：${loadError}`
                : isRunning
                  ? "子智能体正在初始化，稍后将显示执行步骤…"
                  : item.output
                    ? <CodeBlock>{item.output}</CodeBlock>
                    : "暂无子智能体执行步骤"}
            </div>
          )}

          {activity?.lastReply && (
            <div className="subagent-card__reply">
              <div className="subagent-card__reply-head">子智能体汇报</div>
              <Markdown basePath={projectPath} onLink={openLink}>
                {activity.lastReply}
              </Markdown>
            </div>
          )}

          {meta.conversationId && (
            <div className="subagent-card__foot">
              <span className="subagent-card__cid" title={meta.conversationId}>
                会话 ID: {meta.conversationId.slice(0, 8)}
              </span>
              <div className="subagent-card__foot-actions">
                <CopyButton label="复制子会话 ID" text={meta.conversationId} />
                <IconButton
                  size="sm"
                  label="刷新子智能体进度"
                  icon={<RefreshCw size={12} className={cx(refreshing && "is-spinning")} />}
                  disabled={refreshing}
                  onClick={() => void fetchActivity(true)}
                />
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
});
