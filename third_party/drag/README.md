# drag (CrabNebula) — 取り込んだコードのライセンス

`src-tauri/src/drag_out/{windows,macos,gtk}.rs` は、[`drag`](https://github.com/crabnebula-dev/drag-rs)
クレート 2.1.1 (Copyright 2023 CrabNebula Ltd.) の各 OS 実装 (`src/platform_impl/`) を取り込んで直したものです
(クレートへの依存は持たない。変更点は各ファイルの先頭のコメントと `docs/drag-out/design.md` §3.2)。

上流のライセンスは Apache-2.0 OR MIT で、このフォルダに上流の `LICENSE_MIT` と `LICENSE_APACHE-2.0` をそのまま置いています。
依存グラフに現れないので、`scripts/gen-licenses.mjs` の手動エントリでアプリ内のライセンス一覧に載せています。
