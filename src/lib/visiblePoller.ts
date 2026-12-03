/**
 * 一定間隔で非同期処理を呼ぶポーラー。次の 2 つの規則で呼び出しを間引く。
 *
 * - 前回の `tick` がまだ終わっていなければ、その回は飛ばす (呼び出しを積み上げない)。
 *   バックエンドが一時的に応答しない (プレイヤーのロック待ちなど) ときに、
 *   250ms ごとの要求が溜まり続けて復帰後にまとめて流れ込むのを防ぐ。
 * - ウィンドウが非表示の間は呼ばない。表示に戻った時点ですぐ 1 回呼び、
 *   戻ってきたユーザーに古い状態を見せないようにする。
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

/**
 * ポーリングを始める。戻り値で止める (タイマーと表示状態の購読を解除する)。
 * `tick` の例外は呼び出し側で握りつぶす前提だが、念のためここでも飲み込んで
 * in-flight 状態が残らないようにする。
 */
export function startVisiblePoller(
  tick: () => Promise<void>,
  intervalMs: number,
  visibility: VisibilitySource = documentVisibility,
): () => void {
  let inFlight = false;
  let stopped = false;

  const run = () => {
    if (stopped) return;
    // 非表示の間は呼ばない (表示に戻ったときに即時実行する)。
    if (!visibility.isVisible()) return;
    // 前回の要求がまだ返っていなければ重ねない。
    if (inFlight) return;
    inFlight = true;
    let p: Promise<void>;
    try {
      p = tick();
    } catch {
      inFlight = false;
      return;
    }
    p.catch(() => {
      // ignore
    }).finally(() => {
      inFlight = false;
    });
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
