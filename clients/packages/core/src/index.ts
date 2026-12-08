export * from "./lib/types";
export * from "./lib/format";
export * from "./lib/album";
export * from "./lib/albumKey";
export * from "./lib/artPlaceholder";
export * from "./lib/search";
export * from "./lib/sort";
export * from "./lib/playlistTree";
export * from "./lib/api/client";
export * from "./lib/api/errors";
export * from "./pairing/pairingSession";
export * from "./hooks/browse";
export * from "./store/connection";
export * from "./store/connectionMonitor";
export * from "./store/player";
export * from "./store/settings";
export * from "./store/downloads";
export * from "./playback/engine";
export * from "./playback/errorMessage";
export * from "./playback/nativeTypes";
export * from "./playback/nativeBackend";
// 複数サーバー（#92）: 登録・切替は useConnection（servers / activeServerId / switchServer / removeServer /
// renameServer / failover / reportDiscovered）、突き合わせ等の純粋関数は lib/servers。
// アクティブサーバーが別サーバーに変わったときの掃除は onActiveServerChange で配線する
// （core はプレイヤーのキュー消去と downloads のスコープ切替を済ませてから呼ぶ）:
//   onActiveServerChange(() => { queryClient.clear(); /* オフライン編集キュー等 */ });
export * from "./lib/servers";
