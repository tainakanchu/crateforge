//! 非同期ランタイムの窓口 (#88)。
//!
//! API サーバー・サーバー常駐モード・CLI など、デスクトップとサーバー専用ビルドの両方に
//! 残るコードは `tauri::async_runtime` を直接呼ばず、ここを通す。
//!
//! - `desktop` (既定): `tauri::async_runtime` にそのまま委譲する。デスクトップの挙動
//!   (Tauri のグローバル tokio ランタイムを使う) は変わらない。
//! - サーバー専用ビルド (`--no-default-features`): プロセスに 1 つの tokio マルチスレッド
//!   ランタイムを `OnceLock` で遅延生成して使う。`tauri::async_runtime` の既定と同じく
//!   最初に使われたときに作り、プロセスの終了まで持つ。
//!
//! どちらも `block_on` は非同期コンテキストの中から呼ぶと panic する (tokio の規則)。

#[cfg(feature = "desktop")]
pub use tauri::async_runtime::{block_on, spawn, spawn_blocking, JoinHandle};

#[cfg(not(feature = "desktop"))]
pub use server_rt::{block_on, spawn, spawn_blocking, JoinHandle};

#[cfg(not(feature = "desktop"))]
mod server_rt {
    use std::future::Future;
    use std::sync::OnceLock;

    pub use tokio::task::JoinHandle;

    fn runtime() -> &'static tokio::runtime::Runtime {
        static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
        RT.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("crateforge-rt")
                .build()
                .expect("failed to build the tokio runtime")
        })
    }

    /// タスクをランタイムに載せる (`tauri::async_runtime::spawn` 相当)。
    pub fn spawn<F>(task: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        runtime().spawn(task)
    }

    /// ブロッキング処理を blocking プールで走らせる (`tauri::async_runtime::spawn_blocking` 相当)。
    pub fn spawn_blocking<F, R>(func: F) -> JoinHandle<R>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        runtime().spawn_blocking(func)
    }

    /// future の完了を待つ (`tauri::async_runtime::block_on` 相当)。
    pub fn block_on<F: Future>(task: F) -> F::Output {
        runtime().block_on(task)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn spawn_and_block_on_run_on_the_shared_runtime() {
        let h = super::spawn(async { 40 + 2 });
        let v = super::block_on(async move { h.await.ok() });
        assert_eq!(v, Some(42));
        let b = super::spawn_blocking(|| 7);
        assert_eq!(super::block_on(async move { b.await.ok() }), Some(7));
    }
}
