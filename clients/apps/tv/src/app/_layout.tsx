// Crateforge TV アプリのルートレイアウト。
// プロバイダ群（gesture / safe-area / react-query）を張り、
// 起動時に接続復元・再生エンジン差し込み・音声初期化を行う。
//
// シェル構造:
//   - 未接続時: /connect 画面を全画面で表示（Gate が自動リダイレクト）。
//   - 接続済み時: 「左サイドナビ ＋ 右コンテンツ(Slot)」の 2 カラム 10ft UI。
//
// Gate コンポーネントが接続状態に応じて /connect と / を出し分ける（描画なし）。
// 接続の死活監視は mobile と同じ core の useConnectionMonitor。デスクトップに一時的に届かなく
// なっても /connect へは飛ばさず、ConnectionBanner で知らせて自動で復帰する。

import { useEffect } from "react";
import { View, StyleSheet } from "react-native";
import { GestureHandlerRootView } from "react-native-gesture-handler";
import { SafeAreaProvider } from "react-native-safe-area-context";
import { QueryClientProvider } from "@tanstack/react-query";
import { Slot, useGlobalSearchParams, useRouter, useSegments } from "expo-router";
import { StatusBar } from "expo-status-bar";
import * as Updates from "expo-updates";

import { PALETTE } from "@/theme/palette";
import {
  useConnection,
  useConnectionMonitor,
  selectIsOffline,
  createAudioEngine,
  initPlayback,
} from "@crateforge/core";
import { usePlayer } from "@/stores/playerStore";
import { SideNav } from "@/components/shell/SideNav";
import { ConnectionBanner } from "@/components/shell/ConnectionBanner";
import { gateTarget } from "@/lib/gate";
import { MiniPlayer } from "@/components/player/MiniPlayer";
import { queryClient } from "@/lib/queryClient";
import { installServerScope } from "@/lib/serverScope";
import { discoverForAWhile, discoveryAvailable } from "@/lib/mdnsDiscovery";

// サーバー切替でキャッシュを混ぜない配線（#92）。接続の hydrate（起動時の自動切替を含む）より前に張る。
installServerScope();

/** 起動直後に mDNS を探す時間（アクティブに届かないときの自動選択・IP 変化の追従用）。 */
const LAUNCH_DISCOVERY_MS = 20_000;

// 起動時に OTA を確認し、あれば取得して即リロード（次回起動を待たず反映）。dev/無効時は何もしない。
async function checkForOtaUpdate(): Promise<void> {
  if (__DEV__ || !Updates.isEnabled) return;
  try {
    const result = await Updates.checkForUpdateAsync();
    if (result.isAvailable) {
      await Updates.fetchUpdateAsync();
      await Updates.reloadAsync();
    }
  } catch {
    // ignore（次回起動でまた試みる）
  }
}

export default function RootLayout() {
  useEffect(() => {
    // 接続情報を SecureStore から復元する。
    void useConnection.getState().hydrate();
    // expo-audio エンジンを差し込む（TV でもロック画面コントロールが使えるよう同じ実装を利用）。
    usePlayer.getState().setEngine(createAudioEngine());
    // shuffle / repeat を SecureStore から復元する。
    void usePlayer.getState().hydrate();
    // バックグラウンド再生・ロック画面コントロールを有効化する。
    void initPlayback();
    // OTA 更新チェック。
    void checkForOtaUpdate();
    // 起動直後だけ近くのサーバーを探す（見つかった分は reportDiscovered で接続ストアへ）。
    const stopDiscovery = discoveryAvailable() ? discoverForAWhile(LAUNCH_DISCOVERY_MS) : null;
    return () => stopDiscovery?.();
  }, []);

  // 接続の見張り（前面復帰で再確認・接続中の死活監視・届かない間の自動再試行）。mobile と同じ。
  useConnectionMonitor();

  return (
    <GestureHandlerRootView style={{ flex: 1 }}>
      <SafeAreaProvider>
        <QueryClientProvider client={queryClient}>
          <StatusBar style="light" />
          {/* Gate: 接続状態に応じて /connect ↔ / をリダイレクト（描画なし）。 */}
          <Gate />
          {/* AppShell: 接続済みは 2 カラムシェル、未接続は全画面。 */}
          <AppShell />
        </QueryClientProvider>
      </SafeAreaProvider>
    </GestureHandlerRootView>
  );
}

/**
 * 接続状態に応じて /connect ↔ / を出し分ける（描画なし）。
 * expo-router の useSegments / useRouter を使うため、Provider 内でのみ動作する。
 */
function Gate() {
  const status = useConnection((s) => s.status);
  const hydrated = useConnection((s) => s.hydrated);
  // 保存済みの接続先に届かないだけ（接続監視が再試行中）。このときは /connect へ飛ばさない。
  const offline = useConnection(selectIsOffline);
  const hasServers = useConnection((s) => Object.keys(s.servers).length > 0);
  const { add } = useGlobalSearchParams<{ add?: string }>();
  const segments = useSegments();
  const router = useRouter();

  useEffect(() => {
    // hydrate() が完了するまでリダイレクト判定をしない（接続情報復元を待つ）。
    if (!hydrated) return;
    const target = gateTarget({
      status,
      offline,
      onConnect: segments[0] === "connect",
      onServers: segments[0] === "servers",
      hasServers,
      adding: add === "1",
    });
    if (target) router.replace(target);
  }, [status, offline, hydrated, hasServers, add, segments, router]);

  return null;
}

function AppShell() {
  const segments = useSegments();
  const hasActive = useConnection((s) => s.activeServerId != null);
  const isConnectScreen = segments[0] === "connect";
  const isPlayerScreen = segments[0] === "player";
  // 接続先が無いときのサーバー一覧は全画面（サイドナビのライブラリは使えないため）。
  const isServersWithoutActive = segments[0] === "servers" && !hasActive;

  if (isConnectScreen || isPlayerScreen || isServersWithoutActive) {
    return (
      <View style={styles.fullscreen}>
        <Slot />
      </View>
    );
  }

  return (
    <View style={styles.shell}>
      {/* 左: 縦型サイドナビ（常時表示） */}
      <SideNav />
      {/* 右: コンテンツ列（ページ + now-playing バー） */}
      <View style={styles.contentColumn}>
        {/* デスクトップに届かない間だけ出る帯（自動再接続中の案内）。 */}
        <ConnectionBanner />
        <View style={styles.content}>
          <Slot />
        </View>
        <MiniPlayer />
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  fullscreen: {
    flex: 1,
    backgroundColor: PALETTE.bg,
  },
  shell: {
    flex: 1,
    flexDirection: "row",
    backgroundColor: PALETTE.bg,
  },
  contentColumn: {
    flex: 1,
    flexDirection: "column",
    backgroundColor: PALETTE.bg,
  },
  content: {
    flex: 1,
    backgroundColor: PALETTE.bg,
  },
});
