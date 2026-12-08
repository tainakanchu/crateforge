import { defineConfig } from "vitest/config";

// テストは主に Tauri / React を読まない純粋ロジック（src/lib など）が対象なので、
// アプリ用の vite.config.ts（React プラグイン・dev サーバー設定）は使わず node 環境で走らせる。
// 描画を確かめるテスト（*.test.tsx）はファイル先頭の `@vitest-environment jsdom` で jsdom にする。
// mutator（pnpm test:mutation）もこのファイルを自動検出して使う。
export default defineConfig({
  test: {
    include: ["tests/desktop/**/*.test.ts", "tests/desktop/**/*.test.tsx"],
    environment: "node",
  },
});
