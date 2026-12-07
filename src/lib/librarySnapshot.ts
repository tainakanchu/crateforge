// ライブラリのテキストスナップショット (#274) の結果を短い文にする。
// 型は src/api/library.ts の SnapshotResult と同じ形 (node --test から読めるよう構造だけ受け取る)。

export interface SnapshotSummaryInput {
  skipped: boolean;
  filesWritten: number;
  filesDeleted: number;
  committed: string | null;
  pushed: boolean;
  visibilityUnknown?: boolean;
}

/// 例: 「12 件更新・3 件削除・コミット abc1234（push 済み）」。変化が無ければ「変更なし」。
export function formatSnapshotResult(r: SnapshotSummaryInput): string {
  if (r.skipped) return "前回の書き出しから30分未満のためスキップしました";
  const parts: string[] = [];
  if (r.filesWritten > 0) parts.push(`${r.filesWritten} 件更新`);
  if (r.filesDeleted > 0) parts.push(`${r.filesDeleted} 件削除`);
  if (r.committed) parts.push(`コミット ${r.committed}${r.pushed ? "（push 済み）" : ""}`);
  else if (r.pushed) parts.push("push 済み");
  if (r.visibilityUnknown) parts.push("公開範囲を確認できませんでした");
  if (parts.length === 0) return "スナップショット: 変更なし";
  return `スナップショット: ${parts.join("・")}`;
}
