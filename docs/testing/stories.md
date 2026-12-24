# 仕様カバレッジ（behoove）

[behoove](https://github.com/tainakanchu/behoove) で、仕様の要点（ストーリー）を一覧にし、どれがテストで
確かめられているかを見る。コードカバレッジは実行された行を数えるので、テストの無い仕様は数字に出ない。
behoove は約束した振る舞いを先に並べるので、テストの無い仕様が `uncovered` として残る。

- ストーリーは `tests/desktop/<グループ>.test-stories.ts`。Rust だけで確かめる領域もここに置く。
- 紐づけられるのは Vitest（`tests/desktop/`）と Rust（`src-tauri/`）のテスト。`clients/` の Jest には紐づけられない。
- 仕様の正は文書（`docs/ui-spec.md`、`docs/*/design.md`、ユーザーガイド）。ストーリーは文書から起こし、
  実装やテストから逆算して足さない。

| 領域 | グループ |
|---|---|
| ジャンル・検索・スマートプレイリスト | `genre` `search` `smartPlaylist` `relativeDate` `rating` |
| 操作履歴と元に戻す | `activity` `activityUi` |
| 取り込み・書き出し・ファイルの整理 | `fileImport` `organize` `relocate` `m3u` `usbExport` |
| デスクトップの画面操作 | `trackActions` `timeFormat` `commandPalette` `shortcuts` `trackList` `albumsGrid` |

ほかの領域（再生・キャスト・解析・変換・CD・同期・API・サーバー常駐・スマホ / TV）はまだ対象にしていない。

## 実行

```sh
pnpm test:stories          # Vitest を流して照合する。Rust のテストに紐づいたストーリーは not-run になる

# Rust の結果も合わせる
mkdir -p .behoove
(cd src-tauri && cargo test --no-fail-fast) 2>&1 | tee .behoove/cargo-test.txt
pnpm test:stories --results .behoove/cargo-test.txt
```

結果は端末の表と `.behoove/report.html` に出る（`.behoove/` は gitignore 済み）。
ストーリーや紐づけだけを直したときは、テストを流さずに照合し直せる。

```sh
pnpm exec behoove check --results .behoove/results.json --results .behoove/cargo-test.txt
```

## 紐づける

Vitest はテストの先頭で `covers()` を呼ぶ。Rust はテスト関数のすぐ上に `// covers:` を書く（クレートの追加は要らない。
間に空行を入れると紐づかず、`covers-outside-test` になる）。

```ts
import { covers } from "behoove";
import { genre } from "./genre.test-stories.ts";

test("ジャンルは空白区切りのタグ (仕様)", () => {
  covers(genre.stories.splitsIntoTags);
  // ...
});
```

```rust
// covers: genre.splitsIntoTags, genre.joinsTagsWithSingleSpace
#[test]
fn genre_tags_split_on_whitespace_and_legacy_separators() {
```

ID やキーを打ち間違えると、型チェックやコンパイルでは分からず、behoove が `unknown-story` で知らせる。

**一部しか確かめていないテストだけで、ストーリーを `passed` にしない。** behoove は紐づいたテストがすべて通れば
`passed` と出すので、見ていない部分が隠れる。確かめている範囲と確かめていない範囲を別のストーリーに分け、
後者は紐づけずに `uncovered` のまま残す。

## 結果の見方

| 状態 | 意味 | すること |
|---|---|---|
| passed | 紐づいたテストがすべて通った | — |
| uncovered | 紐づいたテストが無い | テストを足して紐づける。急がなければ残してよい |
| deviation | 仕様と現状が違うと分かっている | 直すか、仕様を変えるかを決める（下の節） |
| skipped | 紐づいたテストが流れていない（`#[ignore]` など） | 確かめたいときは、そのテストを個別に流す |
| not-run | 今回の結果に無い | Rust の結果を渡したか、OS で外れるテストでないかを見る |
| unknown | 紐づけたテストが結果に見つからない | Rust のテストを足した・名前を変えたなら `cargo test` を流し直す（古い記録のままだとこうなる） |

`failed`・`unknown`・`deviation-resolved` と、紐づけの誤りがあると終了コード 1 になる。`uncovered` では止まらない。

## 仕様を変えるとき

1. 文書を直す（`CLAUDE.md` の「仕様を先に確認する」）。
2. 同じ変更で、ストーリーの `title` も新しい仕様に直す。キーは変えない（変えると別のストーリーになる）。
3. 紐づいたテストが新しい `title` を確かめているかを見直す。

## 仕様と現状が違うとき

その場で直さないときは、ストーリーの `title` に仕様（あるべき姿）を書き、`deviation` に現状を書く。
仕様どおりの値を確かめるテストを、Vitest なら `test.fails`、Rust なら `#[should_panic]` で書いて紐づける。

- 仕様を満たさない間は `deviation` と出て、ゲートは止まらない。
- 直すとそのテストが失敗に変わり、`deviation-resolved` で止まる。`deviation` を消し、`test.fails` /
  `#[should_panic]` を外す。
- どちらの印も、狙いと違う理由（準備の失敗など）で落ちても成功になる。書いたら一度印を外して流し、
  狙ったアサーションで落ちていることを見る。`#[should_panic]` には `expected` を付ける。
- テストを書けないもの（Windows でしか起きないなど）は `deviation` だけを書く。`uncovered` のまま、現状が一緒に出る。

## behoove の版

npm に公開されるまでは、GitHub のコミットを SHA で固定している（`package.json`）。pnpm がインストール時にビルドする。

```sh
pnpm add -D "github:tainakanchu/behoove#<コミットの SHA>"
```
