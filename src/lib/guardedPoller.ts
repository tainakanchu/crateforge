/**
 * 一定間隔で非同期処理を呼ぶポーラー。
 *
 * - 前回の `tick` がまだ終わっていなければ、その回は飛ばす (呼び出しを積み上げない)。
 *   バックエンドが一時的に応答しない (プレイヤーのロック待ちなど) ときに、
 *   250ms ごとの要求が溜まり続けて復帰後にまとめて流れ込むのを防ぐ。
 *   ただし `staleMs` を過ぎても返らない tick は詰まったものとみなし、次の tick を許す
 *   (応答の来ない invoke が 1 つあるだけでポーリングが永久に止まらないように)。
 * - ウィンドウが表示に戻った時点で、次の間隔を待たずにすぐ 1 回呼ぶ
 *   (非表示中はブラウザがタイマーを間引くので、戻ってきたユーザーに古い状態を見せない)。
 *   非表示中も止めはしない: リモート操作や OS のメディアキーで変わった再生状態を
 *   ストアへ逆同期するのに使う (docs/ui-spec.md「再生状態」)。
 *
 * 表示状態は `visibility` で差し替えられる (テストは document を持たない node 環境で走るため)。
 */
export interface VisibilitySource {
  /** いま表示中か。 */
  isVisible(): boolean;
  /** 表示状態が変わったら `cb` を呼ぶ。戻り値は購読解除。 */
  subscribe(cb: () => void): () => void;
}

/** ブラウザの `document.visibilityState` / `visibilitychange` を使う既定の実装。 */
export const documentVisibility: VisibilitySource = {
  isVisible: () => document.visibilityState !== "hidden",
  subscribe(cb) {
    document.addEventListener("visibilitychange", cb);
    return () => document.removeEventListener("visibilitychange", cb);
  },
};

export interface PollerOptions {
  /** 表示状態の取得元。既定は document。 */
  visibility?: VisibilitySource;
  /** これより長く返らない tick は詰まったとみなして次を許す (ms)。既定 10 秒。 */
  staleMs?: number;
  /** 現在時刻 (テスト用)。 */
  now?: () => number;
}

/**
 * ポーリングを始める。戻り値で止める (タイマーと表示状態の購読を解除する)。
 * `tick` の例外は呼び出し側で握りつぶす前提だが、念のためここでも飲み込んで
 * in-flight 状態が残らないようにする。
 */
export function startGuardedPoller(
  tick: () => Promise<void>,
  intervalMs: number,
  {
    visibility = documentVisibility,
    staleMs = 10_000,
    now = () => Date.now(),
  }: PollerOptions = {},
): () => void {
  // 実行中の tick の世代と開始時刻。null なら実行中のものは無い。
  let inFlight: { gen: number; startedAt: number } | null = null;
  let gen = 0;
  let stopped = false;

  const run = () => {
    if (stopped) return;
    // 前回の要求がまだ返っていなければ重ねない (詰まりきったものは見捨てる)。
    if (inFlight && now() - inFlight.startedAt < staleMs) return;
    const myGen = ++gen;
    inFlight = { gen: myGen, startedAt: now() };
    const settle = () => {
      // 見捨てた古い tick が後から返っても、新しい tick の in-flight を消さない。
      if (inFlight?.gen === myGen) inFlight = null;
    };
    let p: Promise<void>;
    try {
      p = tick();
    } catch {
      settle();
      return;
    }
    p.catch(() => {
      // ignore
    }).finally(settle);
  };

  const id = setInterval(run, intervalMs);
  const unsubscribe = visibility.subscribe(() => {
    // 表示に戻ったら次の tick を待たずに取り直す。
    if (visibility.isVisible()) run();
  });

  return () => {
    stopped = true;
    clearInterval(id);
    unsubscribe();
  };
}
