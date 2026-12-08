fn main() {
    // Tauri の設定 (tauri.conf.json / capabilities) の処理と generate_context! の準備は
    // デスクトップビルドのときだけ。サーバー専用ビルド (`--no-default-features`) では
    // tauri-build をリンクしないので何もしない (#88)。
    // Cargo は feature を build script のコンパイルにも `--cfg feature=...` で渡すので cfg で切れる
    // (実行時の env `CARGO_FEATURE_DESKTOP` と同じ判定)。
    #[cfg(feature = "desktop")]
    tauri_build::build()
}
