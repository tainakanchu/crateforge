// DJ アシストのミニ画面 (#280)。2 つ目のウィンドウ (label "assist"、枠なし・常に手前) の中身。
// 今の曲 (別の DJ ソフトから受け取る / 手動で選ぶ) と、次にかけられそうな曲を出す。
// 状態はバックエンドの `now-playing-changed` で受け、提案は条件を付けて取りに行く。
import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import * as np from "../../api/nowPlaying";
import type {
  EnergyDir,
  NowPlaying,
  NowPlayingSnapshot,
  SuggestResult,
  Suggestion,
  TrackBrief,
} from "../../api/nowPlaying";
import { searchTracks } from "../../api/library";
import type { Track } from "../../types";
import { isTauri } from "../../lib/env";
import { writeClipboardText } from "../../lib/clipboard";
import { useTauriEvent } from "../../hooks/useTauriEvent";
import { isImeKeyEvent } from "../../lib/inlineEdit";
import { energyArrow, formatAgo, formatBpmDiff, suggestionReasons } from "../../lib/assistReasons";
import { Icon } from "../Icon";
import "./assist.css";

const PREFS_KEY = "crateforge.assist.prefs";
const BPM_TOLS: (number | null)[] = [null, 0.03, 0.06, 0.1];

interface Prefs {
  keyCompatible: boolean;
  bpmTol: number | null;
  energyDir: EnergyDir | null;
  limit: number;
}

const DEFAULT_PREFS: Prefs = { keyCompatible: false, bpmTol: 0.06, energyDir: null, limit: 8 };

function loadPrefs(): Prefs {
  try {
    const raw = localStorage.getItem(PREFS_KEY);
    if (raw) return { ...DEFAULT_PREFS, ...(JSON.parse(raw) as Partial<Prefs>) };
  } catch {
    // 保存できない環境では既定値。
  }
  return DEFAULT_PREFS;
}

function savePrefs(p: Prefs) {
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify(p));
  } catch {
    // 無視
  }
}

const MATCH_LABEL: Record<np.MatchState, string> = {
  matched: "一致",
  ambiguous: "要確認",
  notFound: "ライブラリに無し",
  chosen: "選択済み",
};

const MATCH_TIP: Record<np.MatchState, string> = {
  matched: "artist / title でライブラリの 1 曲に特定しました",
  ambiguous: "候補が複数、または曲名だけで一致しました。クリックで選び直せます",
  notFound: "ライブラリに同じ曲が見つかりません。検索から手動で選べます",
  chosen: "選んだ曲を使っています (このセッション中は覚えます)",
};

function sourceLabel(c: NowPlaying): string {
  return c.source === "manual" ? "手動" : "配信";
}

function fmtBpm(b: number | null): string {
  return b == null ? "—" : Number.isInteger(b) ? String(b) : b.toFixed(1);
}

function trackLine(t: TrackBrief): string {
  return [t.artist, t.title].filter(Boolean).join(" - ");
}

export function AssistWindow() {
  const [snap, setSnap] = useState<NowPlayingSnapshot | null>(null);
  const [result, setResult] = useState<SuggestResult | null>(null);
  const [prefs, setPrefs] = useState<Prefs>(loadPrefs);
  const [now, setNow] = useState(() => Date.now());
  const [searchOpen, setSearchOpen] = useState(false);
  const [pickOpen, setPickOpen] = useState(false);
  const [flash, setFlash] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!isTauri) return;
    // 取得より先に `now-playing-changed` が届いていたら、そちら (新しい方) を残す。
    np.getState().then(
      (s) => setSnap((cur) => cur ?? s),
      (e) => setError(String(e)),
    );
  }, []);
  useTauriEvent(() => np.onNowPlayingChanged(setSnap), []);

  // 経過時間の表示を 1 秒ごとに更新する。
  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, []);

  const cur = snap?.current ?? null;
  const curKey = cur ? `${cur.seq}:${cur.trackId ?? ""}` : "";
  const historyLen = snap?.history.length ?? 0;

  useEffect(() => {
    if (!isTauri) return;
    if (!cur?.trackId) {
      setResult(null);
      return;
    }
    let alive = true;
    np.suggest(prefs).then(
      (r) => alive && setResult(r),
      (e) => alive && setError(String(e)),
    );
    return () => {
      alive = false;
    };
    // curKey で今の曲 (と特定) の変化を拾う。履歴の長さは除外対象の変化。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [curKey, historyLen, prefs]);

  const updatePrefs = (p: Partial<Prefs>) => {
    setPrefs((old) => {
      const next = { ...old, ...p };
      savePrefs(next);
      return next;
    });
  };

  const showFlash = (msg: string) => {
    setFlash(msg);
    window.setTimeout(() => setFlash((f) => (f === msg ? null : f)), 1500);
  };

  const copy = async (t: TrackBrief) => {
    try {
      await writeClipboardText(trackLine(t));
      showFlash("コピーしました");
    } catch (e) {
      setError(String(e));
    }
  };

  const setManual = async (trackId: number) => {
    try {
      setSnap(await np.setManual(trackId));
      setSearchOpen(false);
    } catch (e) {
      setError(String(e));
    }
  };

  const choose = async (trackId: number) => {
    try {
      setSnap(await np.choose(trackId));
      setPickOpen(false);
    } catch (e) {
      setError(String(e));
    }
  };

  const reset = async () => {
    try {
      setSnap(await np.resetSession());
    } catch (e) {
      setError(String(e));
    }
  };

  const close = () => {
    if (isTauri) void getCurrentWindow().close();
  };

  const ice = snap?.icecast;
  const iceTip = !ice
    ? ""
    : !ice.enabled
      ? "配信の受信はオフです (設定 → DJ アシスト)"
      : ice.error
        ? ice.error
        : ice.sources > 0
          ? `受信中 (${ice.host}:${ice.port})`
          : `待機中 (${ice.host}:${ice.port})。DJ ソフトの配信を開始してください`;
  const iceClass = !ice?.enabled ? "off" : ice.error ? "err" : ice.sources > 0 ? "on" : "wait";

  return (
    <div className="asst">
      <header className="asst-head" data-tauri-drag-region>
        <span className={"asst-dot " + iceClass} title={iceTip} />
        <span className="asst-title" data-tauri-drag-region>
          DJ アシスト
        </span>
        <button
          className={"asst-iconbtn" + (searchOpen ? " on" : "")}
          title="今の曲を手動で選ぶ"
          onClick={() => setSearchOpen((v) => !v)}
        >
          <Icon name="search" size={16} />
        </button>
        <button
          className="asst-iconbtn"
          title={`履歴をリセット (このセッションでかけた ${historyLen} 曲を提案から除くのをやめる)`}
          onClick={reset}
          disabled={historyLen === 0}
        >
          <Icon name="refresh" size={16} />
        </button>
        <button className="asst-iconbtn" title="閉じる" onClick={close}>
          <Icon name="x" size={16} />
        </button>
      </header>

      {searchOpen && <ManualSearch onPick={setManual} onClose={() => setSearchOpen(false)} />}

      <section className="asst-now">
        {cur ? (
          <>
            <div className="asst-now-title" title={cur.title}>
              {cur.track?.title ?? cur.title ?? "—"}
            </div>
            <div className="asst-now-artist" title={cur.artist}>
              {cur.track?.artist ?? cur.artist}
            </div>
            <div className="asst-now-meta">
              <span title={cur.via ? `経路: ${cur.via}` : undefined}>{sourceLabel(cur)}</span>
              <span>{formatAgo(cur.at, now)}</span>
              <button
                className={"asst-badge " + cur.matchState}
                title={MATCH_TIP[cur.matchState]}
                onClick={() => cur.candidates.length > 0 && setPickOpen((v) => !v)}
              >
                {MATCH_LABEL[cur.matchState]}
                {cur.matchState === "ambiguous" && cur.candidates.length > 1
                  ? ` ${cur.candidates.length}`
                  : ""}
              </button>
              {cur.track && (
                <span className="asst-now-nums">
                  {fmtBpm(cur.track.bpm)} BPM · {cur.track.key ?? "—"}
                </span>
              )}
            </div>
            {pickOpen && cur.candidates.length > 0 && (
              <ul className="asst-cands">
                {cur.candidates.map((c) => (
                  <li key={c.trackId}>
                    <button
                      className={c.trackId === cur.trackId ? "on" : ""}
                      onClick={() => choose(c.trackId)}
                      title={c.locationPath ?? undefined}
                    >
                      <span className="t">{c.title}</span>
                      <span className="a">
                        {c.artist}
                        {c.album ? ` · ${c.album}` : ""}
                      </span>
                      <span className="n">
                        {fmtBpm(c.bpm)} · {c.key ?? "—"}
                      </span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </>
        ) : (
          <div className="asst-empty" title="DJ ソフトの配信を Crateforge に向けるか、検索から今の曲を選んでください">
            今の曲なし
          </div>
        )}
      </section>

      <div className="asst-filters">
        <button
          className={"asst-chip" + (prefs.keyCompatible ? " on" : "")}
          onClick={() => updatePrefs({ keyCompatible: !prefs.keyCompatible })}
          title="Camelot で互換の Key (同じ・平行調・隣) だけ"
        >
          Key 互換
        </button>
        <select
          className="asst-select"
          value={prefs.bpmTol ?? ""}
          onChange={(e) => updatePrefs({ bpmTol: e.target.value === "" ? null : Number(e.target.value) })}
          title="BPM の許容差 (倍・半分テンポも含む)"
        >
          {BPM_TOLS.map((t) => (
            <option key={t ?? "any"} value={t ?? ""}>
              {t == null ? "BPM 指定なし" : `BPM ±${Math.round(t * 100)}%`}
            </option>
          ))}
        </select>
        <div className="asst-seg" title="energy の向き">
          {(["up", "keep", "down"] as const).map((d) => (
            <button
              key={d}
              className={prefs.energyDir === d ? "on" : ""}
              onClick={() => updatePrefs({ energyDir: prefs.energyDir === d ? null : d })}
              title={d === "up" ? "上げる" : d === "keep" ? "保つ" : "下げる"}
            >
              {d === "up" ? "↑" : d === "keep" ? "→" : "↓"}
            </button>
          ))}
        </div>
      </div>

      <section className="asst-list">
        <SuggestionList
          cur={cur}
          result={result}
          onCopy={copy}
          onPlay={setManual}
        />
      </section>

      {(flash || error) && (
        <div className={"asst-toast" + (error ? " err" : "")} onClick={() => setError(null)}>
          {error ?? flash}
        </div>
      )}
    </div>
  );
}

function SuggestionList({
  cur,
  result,
  onCopy,
  onPlay,
}: {
  cur: NowPlaying | null;
  result: SuggestResult | null;
  onCopy: (t: TrackBrief) => void;
  onPlay: (trackId: number) => void;
}) {
  if (!cur) return null;
  if (!cur.trackId) {
    return <div className="asst-empty small">提案なし</div>;
  }
  if (!result) return null;
  if (result.baseUnanalyzed) {
    return (
      <div className="asst-empty small" title="今の曲を解析すると提案が出ます (メイン画面で解析)">
        未解析の曲
      </div>
    );
  }
  if (result.items.length === 0) {
    return (
      <div className="asst-empty small" title="条件を緩めると出ることがあります">
        該当なし
      </div>
    );
  }
  return (
    <ul className="asst-sugs">
      {result.items.map((s) => (
        <SuggestionRow key={s.track.trackId} s={s} onCopy={onCopy} onPlay={onPlay} />
      ))}
    </ul>
  );
}

function SuggestionRow({
  s,
  onCopy,
  onPlay,
}: {
  s: Suggestion;
  onCopy: (t: TrackBrief) => void;
  onPlay: (trackId: number) => void;
}) {
  const t = s.track;
  const reasons = suggestionReasons(s);
  const kr = s.relation.keyRelation;
  const compat = kr && kr !== "other" ? "✓" : "";
  const diff = formatBpmDiff(s.relation.bpmDiff);
  const arrow = energyArrow(s.relation.energyDelta);
  const tip = [
    t.album,
    `類似度 ${(s.sub.timbre * 100).toFixed(0)} / スコア ${s.score.toFixed(3)}`,
    "クリックで「アーティスト - 曲名」をコピー",
  ]
    .filter(Boolean)
    .join("\n");
  return (
    <li className="asst-sug">
      <button className="asst-sug-main" onClick={() => onCopy(t)} title={tip}>
        <span className="asst-sug-title">{t.title ?? "—"}</span>
        <span className="asst-sug-artist">{t.artist ?? ""}</span>
        <span className="asst-sug-nums">
          <span className="bpm">
            {fmtBpm(t.bpm)}
            {diff && <small> {diff}</small>}
          </span>
          <span className={"key" + (compat ? " ok" : "")}>
            {t.key ?? "—"}
            {compat && <small> {compat}</small>}
          </span>
          {arrow && (
            <span className="energy" title={`energy ${s.relation.energyDelta! >= 0 ? "+" : ""}${s.relation.energyDelta!.toFixed(2)}`}>
              {arrow}
            </span>
          )}
        </span>
        {reasons.length > 0 && (
          <span className="asst-reasons">
            {reasons.map((r) => (
              <span key={r.id} className="asst-reason">
                {r.label}
              </span>
            ))}
          </span>
        )}
      </button>
      <button className="asst-iconbtn" title="この曲を今の曲にする" onClick={() => onPlay(t.trackId)}>
        <Icon name="play" size={14} />
      </button>
    </li>
  );
}

function ManualSearch({ onPick, onClose }: { onPick: (id: number) => void; onClose: () => void }) {
  const [q, setQ] = useState("");
  const [hits, setHits] = useState<Track[]>([]);
  const inputRef = useRef<HTMLInputElement>(null);
  const reqRef = useRef(0);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  const run = useCallback((query: string) => {
    const id = ++reqRef.current;
    if (!query.trim() || !isTauri) {
      setHits([]);
      return;
    }
    searchTracks(query, 30).then(
      (r) => id === reqRef.current && setHits(r),
      () => id === reqRef.current && setHits([]),
    );
  }, []);

  useEffect(() => {
    const t = window.setTimeout(() => run(q), 200);
    return () => window.clearTimeout(t);
  }, [q, run]);

  return (
    <div className="asst-search">
      <input
        ref={inputRef}
        value={q}
        placeholder="曲名・アーティストで検索"
        onChange={(e) => setQ(e.target.value)}
        onKeyDown={(e) => {
          // IME 変換中の Enter / Esc は変換に使う (確定の Enter で先頭の候補を選ばない)。
          if (isImeKeyEvent(e.nativeEvent)) return;
          if (e.key === "Escape") onClose();
          if (e.key === "Enter" && hits[0]) onPick(hits[0].trackId);
        }}
        spellCheck={false}
      />
      {hits.length > 0 && (
        <ul className="asst-cands">
          {hits.map((t) => (
            <li key={t.trackId}>
              <button onClick={() => onPick(t.trackId)}>
                <span className="t">{t.name}</span>
                <span className="a">{t.artist}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
