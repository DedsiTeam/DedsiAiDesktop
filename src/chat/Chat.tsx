import { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import { ListTree } from "lucide-react";
import { AGENTS, projectName, sessionCwd } from "../agents";
import { useStore } from "../store";
import { isInteraction, type ChatItem, type Session } from "../types";
import { Button, Collapsible, EmptyState, Indicator } from "../ui";
import { ChatItemView } from "./ChatItemView";
import { Composer } from "./Composer";
import { SubagentCard } from "./SubagentCard";
import { parseSubagentTool, type SubagentMeta } from "./subagent";

type ChatBlock =
  | { kind: "item"; item: ChatItem }
  | { kind: "process"; id: string; items: ChatItem[] }
  | { kind: "subagent"; id: string; item: Extract<ChatItem, { kind: "tool" }>; meta: SubagentMeta };

function isProcessItem(item: ChatItem) {
  return item.kind === "thought" || item.kind === "tool";
}

function groupChatItems(items: ChatItem[]): ChatBlock[] {
  const blocks: ChatBlock[] = [];
  for (const item of items) {
    const subagent = parseSubagentTool(item);
    if (subagent && item.kind === "tool") {
      blocks.push({ kind: "subagent", id: item.id, item, meta: subagent });
      continue;
    }
    const last = blocks[blocks.length - 1];
    if (isProcessItem(item) && last?.kind === "process") {
      last.items.push(item);
      continue;
    }
    if (isProcessItem(item)) {
      blocks.push({ kind: "process", id: item.id, items: [item] });
      continue;
    }
    blocks.push({ kind: "item", item });
  }
  return blocks;
}

function ProcessGroup({ items, sessionId }: { items: ChatItem[]; sessionId: string }) {
  if (items.length === 1) return <ChatItemView item={items[0]} sessionId={sessionId} />;
  const running = items.some(
    (item) => (item.kind === "tool" && item.status === "running") || (item.kind === "thought" && item.streaming),
  );
  const failed = items.filter((item) => item.kind === "tool" && item.status === "failed").length;
  return (
    <Collapsible
      icon={<ListTree size={13} />}
      title={running ? `进行中 · ${items.length} 步` : `过程 · ${items.length} 步`}
      extra={running ? <Indicator variant="loading" /> : failed > 0 ? <span className="muted">{failed} 失败</span> : undefined}
    >
      <div className="process-steps">
        {items.map((item) => (
          <ChatItemView key={item.id} item={item} sessionId={sessionId} />
        ))}
      </div>
    </Collapsible>
  );
}

export function Chat({ session, paneId }: { session: Session; paneId: string }) {
  const { send, loadSession, recall } = useStore.getState();
  const chatRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const restoreRef = useRef<((item: { text: string; images: string[] }) => void) | null>(null);
  const pendingLaunchRef = useRef<{ x: number; y: number; prevUserId?: string } | null>(null);
  const stick = useRef(true);

  useEffect(() => {
    const el = scrollRef.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [session.items, session.status]);

  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => {
      if (stick.current) el.scrollTop = el.scrollHeight;
    });
    ro.observe(el);
    if (el.firstElementChild) ro.observe(el.firstElementChild);
    return () => ro.disconnect();
  }, [session.loaded, session.items.length > 0]);

  const onScroll = () => {
    const el = scrollRef.current;
    if (el) stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
  };

  let lastUserItem: Extract<ChatItem, { kind: "user" }> | undefined;
  for (let i = session.items.length - 1; i >= 0; i--) {
    const it = session.items[i];
    if (it.kind === "user") {
      lastUserItem = it;
      break;
    }
  }

  useEffect(() => {
    pendingLaunchRef.current = null;
  }, [session.id]);

  useLayoutEffect(() => {
    const origin = pendingLaunchRef.current;
    if (!origin || !lastUserItem || lastUserItem.id === origin.prevUserId) return;
    pendingLaunchRef.current = null;
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;

    const scroll = scrollRef.current;
    if (!scroll) return;
    if (stick.current) scroll.scrollTop = scroll.scrollHeight;

    const node = scroll.querySelector<HTMLElement>(`[data-msg-id="${CSS.escape(lastUserItem.id)}"]`);
    if (!node) return;
    const target = node.getBoundingClientRect();
    const rawDx = origin.x - target.left;
    const rawDy = origin.y - target.top;
    const dx = rawDx < 0 ? Math.max(-280, Math.min(rawDx, -24)) : Math.min(80, rawDx);
    const dy = Math.max(28, Math.min(rawDy, 220));

    node.animate(
      [
        { transform: `translate3d(${dx}px, ${dy}px, 0) scale(0.92)`, opacity: 0.25 },
        { transform: "translate3d(0, 0, 0) scale(1)", opacity: 1 },
      ],
      {
        duration: 520,
        easing: "cubic-bezier(0.16, 1, 0.3, 1)",
      },
    );

    const actions = node.querySelector<HTMLElement>(".msg-actions-user");
    actions?.animate(
      [
        { opacity: 0 },
        { opacity: 0, offset: 0.55 },
        { opacity: 1 },
      ],
      { duration: 520, easing: "ease-out" },
    );
  }, [lastUserItem?.id]);

  const submit = (text: string, images: string[]) => {
    stick.current = true;
    if (session.status !== "running" && session.status !== "waiting") {
      const field = chatRef.current?.querySelector<HTMLElement>(".composer textarea");
      const rect = field?.getBoundingClientRect();
      if (rect) {
        pendingLaunchRef.current = { x: rect.left + 12, y: rect.top + 8, prevUserId: lastUserItem?.id };
      }
    }
    void send(session.id, text, images);
  };
  const canRecallLast =
    session.loaded &&
    !!lastUserItem &&
    (session.status === "idle" || session.status === "done" || session.activePrompt === lastUserItem.id);

  const recallLabel = session.recalling
    ? "正在撤回…"
    : session.agent === "codex" || !session.remoteId
      ? "撤回并重新编辑（不还原文件）"
      : session.activePrompt === lastUserItem?.id
        ? "停止并重新编辑（保留历史记录）"
        : "撤回并重新编辑（保留历史记录）";

  const handleRecall = useCallback(
    (item: Extract<ChatItem, { kind: "user" }>) => {
      if (recall(session.id, item.id)) restoreRef.current?.(item);
    },
    [recall, session.id],
  );

  const last = session.items[session.items.length - 1];
  const pending =
    session.status === "running" &&
    (!last ||
      last.kind === "user" ||
      (last.kind === "tool" && last.status !== "running") ||
      (isInteraction(last) && !!last.decision));

  return (
    <div className="chat" ref={chatRef}>
      <div className="chat-scroll" ref={scrollRef} onScroll={onScroll}>
        {!session.loaded ? (
          <div className="chat-empty">
            {session.loadError ? (
              <EmptyState title="会话加载失败" description={session.loadError}>
                <Button onClick={() => loadSession(session.id)}>重试</Button>
              </EmptyState>
            ) : (
              <div className="chat-pending">
                <Indicator variant="loading" />
                正在加载会话…
              </div>
            )}
          </div>
        ) : session.items.length === 0 ? (
          <div className="chat-empty">
            <EmptyState
              title={AGENTS[session.agent].name}
              description={`在 ${projectName(sessionCwd(session))} 中开始新会话`}
            />
          </div>
        ) : (
          <div className="chat-items">
            {groupChatItems(session.items).map((block) =>
              block.kind === "process" ? (
                <ProcessGroup key={block.id} items={block.items} sessionId={session.id} />
              ) : block.kind === "subagent" ? (
                <SubagentCard
                  key={block.id}
                  item={block.item}
                  meta={block.meta}
                  sessionId={session.id}
                  sessionStatus={session.status}
                />
              ) : (
                <ChatItemView
                  key={block.item.id}
                  item={block.item}
                  sessionId={session.id}
                  onRecall={canRecallLast && block.item.id === lastUserItem?.id ? handleRecall : undefined}
                  recallLabel={recallLabel}
                  recalling={session.recalling}
                />
              ),
            )}
            {pending && (
              <div className="chat-pending">
                <Indicator variant="loading" />
                处理中…
              </div>
            )}
          </div>
        )}
      </div>
      <Composer paneId={paneId} session={session} onSend={submit} restoreRef={restoreRef} />
    </div>
  );
}
