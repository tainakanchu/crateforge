import { useCallback, useEffect, useRef, useState } from "react";
import type { Ref } from "react";
import * as activityApi from "../api/activity";
import * as playlistsApi from "../api/playlists";
import { useStore } from "../store/useStore";
import { useEscapeKey } from "../hooks/useEscapeKey";
import { useTauriEvent } from "../hooks/useTauriEvent";
import { ModalFrame } from "./modal/ModalFrame";
import { Icon } from "./Icon";
import {
  ACTIVITY_PAGE_SIZE,
  activityChangeHead,
  activityChangeValues,
  activitySourceLabel,
  appendActivityPage,
  canPartialUndo,
  conflictView,
  formatActivityTime,
  formatActivityTimestamp,
  formatItemCount,
  listNewestActivity,
  markActivityUndone,
  mergeReloadedActivity,
  moreChangesLabel,
  staleActivityIds,
  nextBeforeId,
  previewChanges,
  undoResultMessage,
  undoStateView,
} from "../lib/activity";
import type {
  ActivityDetail,
  ActivitySummary,
  UndoConflictResult,
  UndoResult,
} from "../types";

/** 開いている間に届いた変更通知を、これだけ待ってまとめて読み直す。 */
const RELOAD_DEBOUNCE_MS = 300;

type DetailState = { status: "loading" } | { status: "error"; message: string } | ActivityDetail;

/**
 * 操作履歴 (#126)。新しい順に 50 件ずつ表示し、行ごとに取り消せる。
 * 開閉はストア (`activityOpen` / `openActivity`)。トーストの「詳細」からは該当行を展開して開く。
 */
export function ActivityDialog() {
  const closeActivity = useStore((s) => s.closeActivity);
  const focusId = useStore((s) => s.activityFocusId);
  const focusConflict = useStore((s) => s.activityFocusConflict);
  const pushToast = useStore((s) => s.pushToast);

  const [items, setItems] = useState<ActivitySummary[]>([]);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [hasMore, setHasMore] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [expanded, setExpanded] = useState<Set<number>>(() => new Set());
  const [details, setDetails] = useState<Record<number, DetailState>>({});
  const [conflicts, setConflicts] = useState<Record<number, UndoConflictResult>>({});
  const [busyIds, setBusyIds] = useState<Set<number>>(() => new Set());
  const [now, setNow] = useState(() => Date.now());

  // 読み直しで表示中の件数を保つ (「さらに表示」で読んだぶんを畳まない)。
  const itemsRef = useRef<ActivitySummary[]>([]);
  itemsRef.current = items;
  const countRef = useRef(0);
  countRef.current = items.length;
  const reloadSeq = useRef(0);

  const reload = useCallback(async () => {
    const seq = ++reloadSeq.current;
    try {
      // 1 回 200 件までなので、200 件を超えて読んでいたら続けて読む (表示中の件数を減らさない)。
      const fresh = await listNewestActivity(countRef.current, activityApi.listActivity);
      if (seq !== reloadSeq.current) return;
      // 読み直しの間に「さらに表示」で足した行は残す (読み始めた時点の件数で上書きしない)。
      const { list, hasMore: more } = mergeReloadedActivity(
        fresh.list,
        fresh.hasMore,
        itemsRef.current,
      );
      // 記録が変わった行 (合流で変更が増えた・取り消し済みになった) だけ詳細を取り直す。
      // 変わっていない行の詳細は残す (展開中の行を「読み込み中…」でちらつかせない)。
      const stale = staleActivityIds(itemsRef.current, list);
      setItems(list);
      if (more !== undefined) setHasMore(more);
      setLoadError(null);
      setNow(Date.now());
      if (stale.size > 0) {
        setDetails((d) => {
          const next = { ...d };
          for (const id of stale) delete next[id];
          return next;
        });
      }
    } catch (err) {
      if (seq !== reloadSeq.current) return;
      setLoadError(`${err}`);
    } finally {
      if (seq === reloadSeq.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload]);

  // 開いている間の変更通知 (記録の追加・合流 / Undo 後の library-changed) で読み直す。
  const timerRef = useRef<number | null>(null);
  const scheduleReload = useCallback(() => {
    if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    timerRef.current = window.setTimeout(() => {
      timerRef.current = null;
      void reload();
    }, RELOAD_DEBOUNCE_MS);
  }, [reload]);
  useEffect(
    () => () => {
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    },
    [],
  );
  useTauriEvent(() => activityApi.onActivityRecorded(() => scheduleReload()), [scheduleReload]);
  useTauriEvent(() => playlistsApi.onLibraryChanged(() => scheduleReload()), [scheduleReload]);

  const loadDetail = useCallback(async (id: number) => {
    setDetails((d) => ({ ...d, [id]: { status: "loading" } }));
    try {
      const detail = await activityApi.getActivity(id);
      setDetails((d) => ({
        ...d,
        [id]: detail ?? { status: "error", message: "見つかりません" },
      }));
    } catch (err) {
      setDetails((d) => ({ ...d, [id]: { status: "error", message: `${err}` } }));
    }
  }, []);

  const expand = useCallback((id: number) => {
    setExpanded((s) => (s.has(id) ? s : new Set(s).add(id)));
  }, []);

  const toggle = useCallback((id: number) => {
    setExpanded((s) => {
      const next = new Set(s);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);

  // 展開中で詳細が無い行は詳細を読む。
  useEffect(() => {
    for (const id of expanded) {
      if (!details[id]) void loadDetail(id);
    }
  }, [expanded, details, loadDetail]);

  // トーストの「詳細」から開いたとき (開いている間に押されたときも) その行を展開する。
  useEffect(() => {
    if (focusId === null) return;
    expand(focusId);
    if (focusConflict) setConflicts((c) => ({ ...c, [focusId]: focusConflict }));
  }, [focusId, focusConflict, expand]);
  // その行が一覧に現れたら 1 回だけスクロールして見せる (読み直しのたびには動かさない)。
  const focusRowRef = useRef<HTMLLIElement | null>(null);
  const scrolledFor = useRef<number | null>(null);
  useEffect(() => {
    if (focusId === null || scrolledFor.current === focusId || !focusRowRef.current) return;
    scrolledFor.current = focusId;
    focusRowRef.current.scrollIntoView({ block: "nearest" });
  }, [focusId, items]);

  const loadMore = useCallback(async () => {
    const beforeId = nextBeforeId(items);
    if (beforeId === undefined || loadingMore) return;
    setLoadingMore(true);
    try {
      const page = await activityApi.listActivity(ACTIVITY_PAGE_SIZE, beforeId);
      setItems((cur) => appendActivityPage(cur, page));
      setHasMore(page.length >= ACTIVITY_PAGE_SIZE);
    } catch (err) {
      pushToast("error", `履歴を読み込めませんでした: ${err}`);
    } finally {
      setLoadingMore(false);
    }
  }, [items, loadingMore, pushToast]);

  const handleResult = useCallback(
    (id: number, result: UndoResult) => {
      if (result.status === "conflict") {
        setConflicts((c) => ({ ...c, [id]: result }));
        expand(id);
        return;
      }
      pushToast("success", undoResultMessage(result));
      setConflicts((c) => {
        const next = { ...c };
        delete next[id];
        return next;
      });
      // 元の行は取り消し済みにしてその場に残し (展開を保つ)、取り消しの記録を先頭に足す。
      setItems((cur) => markActivityUndone(cur, id, result.activity));
      setDetails((d) => {
        const next = { ...d };
        delete next[id];
        return next;
      });
      scheduleReload();
    },
    [expand, pushToast, scheduleReload],
  );

  const runUndo = useCallback(
    async (id: number, partial: boolean) => {
      if (busyIds.has(id)) return;
      setBusyIds((s) => new Set(s).add(id));
      try {
        handleResult(id, await activityApi.undoActivity(id, partial || undefined));
      } catch (err) {
        pushToast("error", `元に戻せませんでした: ${err}`);
        scheduleReload();
      } finally {
        setBusyIds((s) => {
          const next = new Set(s);
          next.delete(id);
          return next;
        });
      }
    },
    [busyIds, handleResult, pushToast, scheduleReload],
  );

  useEscapeKey(closeActivity);

  return (
    <ModalFrame
      title={
        <>
          <Icon name="clock" size={16} /> 操作履歴
        </>
      }
      titleId="activity-dialog-title"
      onClose={closeActivity}
      className="activity-dialog"
      closeButtonProps={{ "aria-label": "閉じる", title: "閉じる (Esc)" }}
      overlayProps={{ onMouseDown: closeActivity }}
      dialogProps={{ onMouseDown: (e) => e.stopPropagation() }}
    >
      <div className="modal-body activity-body">
        {loading ? (
          <div className="activity-empty">読み込み中…</div>
        ) : loadError ? (
          <div className="activity-empty">
            読み込めませんでした: {loadError}{" "}
            <button type="button" className="toolbar-btn" onClick={() => void reload()}>
              再試行
            </button>
          </div>
        ) : items.length === 0 ? (
          <div className="activity-empty">履歴はありません</div>
        ) : (
          <ul className="activity-list">
            {items.map((a) => (
              <ActivityRow
                key={a.id}
                activity={a}
                now={now}
                expanded={expanded.has(a.id)}
                detail={details[a.id]}
                conflict={conflicts[a.id]}
                busy={busyIds.has(a.id)}
                rowRef={a.id === focusId ? focusRowRef : undefined}
                onToggle={() => toggle(a.id)}
                onUndo={() => void runUndo(a.id, false)}
                onPartialUndo={() => void runUndo(a.id, true)}
              />
            ))}
          </ul>
        )}
        {!loading && hasMore && (
          <div className="activity-more">
            <button
              type="button"
              className="toolbar-btn"
              onClick={() => void loadMore()}
              disabled={loadingMore}
            >
              {loadingMore ? "読み込み中…" : "さらに表示"}
            </button>
          </div>
        )}
      </div>
    </ModalFrame>
  );
}

interface ActivityRowProps {
  activity: ActivitySummary;
  now: number;
  expanded: boolean;
  detail: DetailState | undefined;
  conflict: UndoConflictResult | undefined;
  busy: boolean;
  rowRef?: Ref<HTMLLIElement>;
  onToggle: () => void;
  onUndo: () => void;
  onPartialUndo: () => void;
}

function ActivityRow({
  activity: a,
  now,
  expanded,
  detail,
  conflict,
  busy,
  rowRef,
  onToggle,
  onUndo,
  onPartialUndo,
}: ActivityRowProps) {
  const count = formatItemCount(a.kind, a.itemCount);
  const undo = undoStateView(a, now);
  return (
    <li className={"activity-row" + (expanded ? " expanded" : "")} ref={rowRef}>
      <div className="activity-row-main">
        <button
          type="button"
          className="activity-toggle"
          onClick={onToggle}
          aria-expanded={expanded}
        >
          <Icon name={expanded ? "chevronD" : "chevronR"} size={13} />
          <span className="activity-summary">{a.summary}</span>
        </button>
        <span className="activity-meta" title={formatActivityTimestamp(a.createdAt)}>
          {formatActivityTime(a.createdAt, now)}
        </span>
        {count && <span className="activity-meta">{count}</span>}
        <span className={`activity-badge activity-badge--${a.source}`}>
          {activitySourceLabel(a.source)}
        </span>
        <span className="activity-undo">
          {undo.kind === "button" ? (
            <button type="button" className="toolbar-btn" onClick={onUndo} disabled={busy}>
              {undo.label}
            </button>
          ) : (
            <span className="activity-undo-state" title={undo.title ?? undefined}>
              {undo.label}
            </span>
          )}
        </span>
      </div>
      {expanded && <ActivityChanges detail={detail} />}
      {conflict && (
        <ActivityConflicts conflict={conflict} busy={busy} onPartialUndo={onPartialUndo} />
      )}
    </li>
  );
}

function ActivityChanges({ detail }: { detail: DetailState | undefined }) {
  if (!detail || ("status" in detail && detail.status === "loading")) {
    return <div className="activity-detail activity-detail--note">読み込み中…</div>;
  }
  if ("status" in detail && detail.status === "error") {
    return <div className="activity-detail activity-detail--note">{detail.message}</div>;
  }
  const { shown, rest } = previewChanges(detail.changes);
  if (shown.length === 0) {
    return <div className="activity-detail activity-detail--note">変更はありません</div>;
  }
  return (
    <ul className="activity-detail">
      {shown.map((c, i) => {
        const values = activityChangeValues(c);
        return (
          <li key={i}>
            <span className="activity-change-head">{activityChangeHead(c)}</span>
            {values && <span className="activity-change-values">{values}</span>}
          </li>
        );
      })}
      {rest > 0 && <li className="activity-detail--note">{moreChangesLabel(rest)}</li>}
    </ul>
  );
}

function ActivityConflicts({
  conflict,
  busy,
  onPartialUndo,
}: {
  conflict: UndoConflictResult;
  busy: boolean;
  onPartialUndo: () => void;
}) {
  const { shown, rest } = previewChanges(conflict.conflicts);
  return (
    <div className="activity-conflicts">
      <div className="activity-conflicts-title">変更があるため戻せません</div>
      <table>
        <thead>
          <tr>
            <th>対象</th>
            <th>記録時</th>
            <th>現在</th>
          </tr>
        </thead>
        <tbody>
          {shown.map((c, i) => {
            const v = conflictView(c);
            return (
              <tr key={i}>
                <td>{v.head}</td>
                <td>{v.expected}</td>
                <td>{v.current}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
      {rest > 0 && <div className="activity-detail--note">{moreChangesLabel(rest)}</div>}
      {canPartialUndo(conflict) && (
        <button
          type="button"
          className="toolbar-btn"
          onClick={onPartialUndo}
          disabled={busy}
          title={`${conflict.revertable} 件を戻します`}
        >
          衝突しない分だけ戻す
        </button>
      )}
    </div>
  );
}
