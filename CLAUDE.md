# Crateforge — Claude Code 向けメモ

## 仕様を先に確認する

既存の挙動を変える前に、その挙動が仕様で決まっていないかを確認する。

- 確認先: `docs/ui-spec.md`（デスクトップの機能仕様）、`docs/*/design.md`（機能ごとの設計メモ）、
  `plugins/dj-curator/skills/build-set/reference.md`（API とデータの扱い）、`website/src/content/docs/`（ユーザーガイド）。
- 使用感レビューや指摘で「バグ」とされた挙動でも、仕様どおりなら勝手に変えない。
  「仕様どおりの挙動だが変えるか」をユーザーに確認してから変える。
- 仕様を変えると決まったら、実装と同じ変更で `docs/ui-spec.md` とユーザーガイドも更新し、
  コミットメッセージ・CHANGELOG に「仕様変更」として明記する（一括修正の 1 行に埋めない）。
- 仕様の要点はテストで固定する（例: ジャンル分割 `tests/desktop/genre.test.ts`、Rust `split_genre_tags` のテスト）。
- 仕様の要点は `tests/desktop/*.test-stories.ts` に一覧にし、テストと紐づけている（`docs/testing/stories.md`）。
  仕様を変えたらストーリーも同じ変更で直し、テストを足したら紐づける。

過去の事故: v0.18.0 でジャンルの区切りを `; , /` のみに変え、仕様（ジャンルは空白区切りのタグ集合）と
食い違った。ユーザーガイドだけ実装に合わせて書き換えたため矛盾が残り、v0.19.1 で仕様に戻した。
