// Settings 画面。現在の接続情報（baseUrl / token マスク）と状態を表示し、
// 再接続・切断を行う。接続中ならサーバー/ライブラリ情報も表示する。
// オフライン編集キュー / 衝突解決 UI (#125) もここに置く。

import type { ReactNode } from "react";
import { useEffect, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useRouter } from "expo-router";
import { Alert, Pressable, ScrollView, Text, View, StyleSheet } from "react-native";
import { Ionicons } from "@expo/vector-icons";

import Screen from "@/components/Screen";
import { showActionSheet } from "@/components/ActionSheet";
import { REAUTH_HREF, connectionLabel } from "@/lib/connectionStatus";
import {
  type ArtistGrouping,
  type TrackMetaField,
  formatDuration,
  selectActiveServer,
  serverLabel,
  useConnection,
  useDownloads,
  useSettings,
} from "@crateforge/core";
import QualityPicker from "@/features/offline/QualityPicker";
import { formatBytes } from "@/features/offline/format";
import { formatRatingConflict } from "@/features/triage/conflict";
import { describePendingOp } from "@/features/triage/labels";
import { flushPending, keepMine, keepServer } from "@/features/triage/syncPending";
import { belongsTo, usePendingEdits } from "@/store/pendingEdits";
import { BRAND, PALETTE } from "@/constants/brand";

/** トークンを先頭/末尾だけ残してマスクする。 */
function maskToken(token: string | null): string {
  if (!token) return "（なし）";
  if (token.length <= 4) return "••••";
  return `${token.slice(0, 2)}••••${token.slice(-2)}`;
}

const META_FIELD_OPTIONS: { field: TrackMetaField; label: string }[] = [
  { field: "bpm", label: "BPM" },
  { field: "year", label: "年" },
  { field: "genre", label: "ジャンル" },
  { field: "rating", label: "評価" },
  { field: "playCount", label: "再生回数" },
];

export default function SettingsScreen() {
  const router = useRouter();
  const baseUrl = useConnection((s) => s.baseUrl);
  const token = useConnection((s) => s.token);
  const status = useConnection((s) => s.status);
  const errorKind = useConnection((s) => s.errorKind);
  const checking = useConnection((s) => s.checking);
  const lastOkAt = useConnection((s) => s.lastOkAt);
  const client = useConnection((s) => s.client);
  const activeServerId = useConnection((s) => s.activeServerId);
  const legacyServerId = useConnection((s) => s.legacyServerId);
  const activeServer = useConnection(selectActiveServer);
  const serverCount = useConnection((s) => Object.keys(s.servers).length);

  const connected = status === "connected";
  const connecting = status === "connecting" || checking;
  // トークン不一致は同じトークンで再接続しても直らない → 主ボタンを「トークンを入力し直す」にする（round-2 M6）。
  const needsReauth = status === "error" && errorKind === "unauthorized";
  const label = connectionLabel({ status, errorKind, checking, lastOkAt, baseUrl });

  // オフライン関連ストア。
  const downloadQuality = useSettings((s) => s.downloadQuality);
  const setDownloadQuality = useSettings((s) => s.setDownloadQuality);
  const rowMetaFields = useSettings((s) => s.rowMetaFields);
  const toggleRowMetaField = useSettings((s) => s.toggleRowMetaField);
  const artistGrouping = useSettings((s) => s.artistGrouping);
  const setArtistGrouping = useSettings((s) => s.setArtistGrouping);
  const downloadEntries = useDownloads((s) => s.entries);
  const downloadCount = Object.keys(downloadEntries).length;
  const downloadBytes = Object.values(downloadEntries).reduce(
    (sum, e) => sum + (e.bytes || 0),
    0,
  );
  // 他のサーバーの分（今は見えない）も容量を出す。
  const otherServersDownloads = useDownloads((s) => s.otherServers);

  const allPendingOps = usePendingEdits((s) => s.ops);
  const allPendingConflicts = usePendingEdits((s) => s.conflicts);
  // 編集キューは今のサーバーの分だけ見せる・送る（#92）。アクティブが無い間は全件を見せる（送れない）。
  const mine = <T extends { serverId?: string | null }>(op: T) =>
    activeServerId == null || belongsTo(op, activeServerId, legacyServerId);
  const pendingOps = allPendingOps.filter(mine);
  const pendingConflicts = allPendingConflicts.filter((c) => mine(c.op));
  const otherServerEdits =
    allPendingOps.length - pendingOps.length + (allPendingConflicts.length - pendingConflicts.length);
  const flushing = usePendingEdits((s) => s.flushing);
  const [syncNote, setSyncNote] = useState<string | null>(null);

  // 永続化された設定/ダウンロード一覧を初回マウントで復元（冪等）。
  useEffect(() => {
    void useSettings.getState().hydrate();
    void useDownloads.getState().hydrate();
    void usePendingEdits.getState().hydrate();
  }, []);

  async function handleSyncEdits() {
    if (!client) {
      Alert.alert("未接続", "同期するにはホストへ接続してください");
      return;
    }
    const result = await flushPending(client, activeServerId);
    setSyncNote(
      `適用 ${result.applied} / 衝突 ${result.conflicts} / 失敗 ${result.failed}` +
        (result.skippedUnsupported > 0 ? ` / 未対応 ${result.skippedUnsupported}` : ""),
    );
  }

  async function handleKeepMine(conflictId: string) {
    if (!client) {
      Alert.alert("未接続", "端末の値を送るには接続が必要です");
      return;
    }
    const ok = await keepMine(client, activeServerId, conflictId);
    if (!ok) Alert.alert("反映に失敗しました", "しばらくしてから再試行してください");
  }

  const health = useQuery({
    queryKey: ["health", baseUrl],
    enabled: connected && client !== null,
    queryFn: ({ signal }) => client!.health(signal),
  });
  const stats = useQuery({
    queryKey: ["stats", baseUrl],
    enabled: connected && client !== null,
    queryFn: () => client!.stats(),
  });

  function handleReconnect() {
    if (!baseUrl) return;
    void useConnection.getState().connect(baseUrl, token);
  }

  // URL 入りの接続画面へ（旧トークンは入れない）。
  function handleReauth() {
    router.push(REAUTH_HREF);
  }

  // keepTarget: サーバー一覧に残す（トークンも残すので一覧から選び直せる）。false は一覧からも消す。
  async function doDisconnect(keepTarget: boolean) {
    await useConnection
      .getState()
      .disconnect(keepTarget ? { keepUrl: true, keepToken: true } : undefined);
    const remaining = Object.keys(useConnection.getState().servers).length > 0;
    router.replace(remaining ? "/servers" : "/connect");
  }

  // 誤タップ防止の確認。サーバーを一覧に残すか消すかを選べる。
  function handleDisconnect() {
    // 一覧から削除するとそのサーバーのダウンロードも消える（core）。
    const removedBytes = activeServerId ? useDownloads.getState().serverBytes(activeServerId) : 0;
    showActionSheet({
      title: "切断しますか？",
      subtitle: activeServer ? serverLabel(activeServer) : (baseUrl ?? undefined),
      actions: [
        { label: "切断（一覧に残す）", onPress: () => void doDisconnect(true) },
        {
          label:
            removedBytes > 0
              ? `切断して一覧から削除（ダウンロード ${formatBytes(removedBytes)} も削除）`
              : "切断して一覧から削除",
          destructive: true,
          onPress: () => void doDisconnect(false),
        },
      ],
    });
  }

  const statusColor =
    label.tone === "ok"
      ? PALETTE.success
      : label.tone === "error"
        ? PALETTE.danger
        : label.tone === "offline"
          ? "#E0A93B"
          : PALETTE.textDim;

  return (
    <Screen>
      <ScrollView contentContainerStyle={styles.content}>
        <Text style={styles.heading}>設定</Text>

        <View style={styles.card}>
          <Text style={styles.cardTitle}>接続</Text>

          <Row label="状態">
            <View style={styles.statusRow}>
              <View style={[styles.dot, { backgroundColor: statusColor }]} />
              <Text style={[styles.value, { color: statusColor }]}>
                {label.text}
              </Text>
            </View>
          </Row>
          <Pressable
            onPress={() => router.push("/servers")}
            accessibilityRole="button"
            accessibilityLabel="サーバー"
            accessibilityHint="サーバーの切り替え・追加"
            style={({ pressed }) => [styles.row, pressed && styles.pressed]}
          >
            <Text style={styles.rowLabel}>サーバー</Text>
            <View style={styles.serverValue}>
              <View style={styles.rowValue}>
                <Text style={styles.value} numberOfLines={1}>
                  {activeServer ? serverLabel(activeServer) : (baseUrl ?? "（未設定）")}
                </Text>
                {activeServer && serverLabel(activeServer) !== activeServer.baseUrl.replace(/^https?:\/\//i, "") ? (
                  <Text style={styles.valueSub} numberOfLines={1}>
                    {activeServer.baseUrl}
                  </Text>
                ) : null}
              </View>
              {serverCount > 1 ? <Text style={styles.badge}>{serverCount}</Text> : null}
              <Ionicons name="chevron-forward" size={18} color={PALETTE.textDim} />
            </View>
          </Pressable>
          <Row label="トークン">
            <Text style={styles.value}>{maskToken(token)}</Text>
          </Row>
          {label.detail ? <Text style={styles.error}>{label.detail}</Text> : null}

          <View style={styles.actions}>
            {needsReauth ? (
              <Pressable
                onPress={handleReauth}
                accessibilityRole="button"
                accessibilityLabel="トークンを入力し直す"
                style={({ pressed }) => [styles.btn, styles.btnWide, styles.btnPrimary, pressed && styles.pressed]}
              >
                <Ionicons name="key-outline" size={18} color={BRAND.accentText} />
                <Text style={styles.btnPrimaryText}>トークンを入力し直す</Text>
              </Pressable>
            ) : (
              <Pressable
                onPress={handleReconnect}
                disabled={!baseUrl || connecting}
                accessibilityRole="button"
                accessibilityLabel="再接続"
                style={({ pressed }) => [
                  styles.btn,
                  styles.btnPrimary,
                  (!baseUrl || connecting) && styles.btnDisabled,
                  pressed && styles.pressed,
                ]}
              >
                <Ionicons name="refresh" size={18} color={BRAND.accentText} />
                <Text style={styles.btnPrimaryText}>再接続</Text>
              </Pressable>
            )}
            <Pressable
              onPress={handleDisconnect}
              accessibilityRole="button"
              accessibilityLabel="切断"
              style={({ pressed }) => [
                styles.btn,
                styles.btnGhost,
                pressed && styles.pressed,
              ]}
            >
              <Ionicons name="log-out-outline" size={18} color={PALETTE.danger} />
              <Text style={styles.btnGhostText}>切断</Text>
            </Pressable>
          </View>
        </View>

        {connected ? (
          <View style={styles.card}>
            <Text style={styles.cardTitle}>ライブラリ</Text>
            <Row label="サーバー名">
              <Text style={styles.value}>{health.data?.name ?? "…"}</Text>
            </Row>
            <Row label="バージョン">
              <Text style={styles.value}>{health.data?.version ?? "…"}</Text>
            </Row>
            <Row label="曲数">
              <Text style={styles.value}>
                {stats.data ? stats.data.trackCount.toLocaleString() : "…"}
              </Text>
            </Row>
            <Row label="プレイリスト数">
              <Text style={styles.value}>
                {stats.data ? stats.data.playlistCount.toLocaleString() : "…"}
              </Text>
            </Row>
            <Row label="総再生時間">
              <Text style={styles.value}>
                {stats.data ? formatDuration(stats.data.totalTimeMs) : "…"}
              </Text>
            </Row>
          </View>
        ) : null}

        <View style={styles.card}>
          <Text style={styles.cardTitle}>オフライン</Text>

          <Text style={styles.fieldLabel}>ダウンロード品質</Text>
          <QualityPicker value={downloadQuality} onChange={setDownloadQuality} />

          <Pressable
            onPress={() => router.push("/downloads")}
            accessibilityRole="button"
            accessibilityLabel="ダウンロード管理"
            style={({ pressed }) => [styles.navRow, pressed && styles.pressed]}
          >
            <View>
              <Text style={styles.navLabel}>ダウンロード管理</Text>
              <Text style={styles.navSub}>
                {downloadCount}曲 ・ {formatBytes(downloadBytes)}
                {otherServersDownloads.count > 0 || otherServersDownloads.playlists > 0
                  ? `（他のサーバー ${formatBytes(otherServersDownloads.bytes)}）`
                  : ""}
              </Text>
            </View>
            <Ionicons name="chevron-forward" size={18} color={PALETTE.textDim} />
          </Pressable>
        </View>

        {/* オフライン編集キュー / 衝突 (#125) */}
        <View style={styles.card}>
          <Text style={styles.cardTitle}>オフライン編集</Text>
          <Row label="未同期">
            <Text style={styles.value}>{pendingOps.length} 件</Text>
          </Row>
          {otherServerEdits > 0 ? (
            <Row label="他のサーバー">
              <Text style={styles.value} accessibilityHint="そのサーバーに接続すると同期します">
                {otherServerEdits} 件
              </Text>
            </Row>
          ) : null}
          <Row label="衝突">
            <Text
              style={[
                styles.value,
                pendingConflicts.length > 0 ? { color: PALETTE.danger } : null,
              ]}
            >
              {pendingConflicts.length} 件
            </Text>
          </Row>

          <Pressable
            onPress={() => {
              void handleSyncEdits();
            }}
            disabled={!client || flushing || pendingOps.length === 0}
            accessibilityRole="button"
            accessibilityLabel="編集を同期"
            style={({ pressed }) => [
              styles.btn,
              styles.btnPrimary,
              styles.syncBtn,
              (!client || flushing || pendingOps.length === 0) && styles.btnDisabled,
              pressed && styles.pressed,
            ]}
          >
            <Ionicons name="cloud-upload-outline" size={18} color={BRAND.accentText} />
            <Text style={styles.btnPrimaryText}>
              {flushing ? "同期中…" : "編集を同期"}
            </Text>
          </Pressable>
          {syncNote ? <Text style={styles.syncNote}>{syncNote}</Text> : null}

          {pendingOps.length > 0 ? (
            <View style={styles.pendingList}>
              {pendingOps.slice(0, 8).map((op) => (
                <Text key={op.id} style={styles.pendingItem} numberOfLines={1}>
                  {describePendingOp(op)}
                </Text>
              ))}
              {pendingOps.length > 8 ? (
                <Text style={styles.pendingItem}>…他 {pendingOps.length - 8} 件</Text>
              ) : null}
            </View>
          ) : null}

          {pendingConflicts.map((c) => {
            const summary = formatRatingConflict(c.op.rating, c.serverRating);
            const name = c.op.trackName || `track #${c.op.trackId}`;
            return (
              <View key={c.id} style={styles.conflictCard}>
                <Text style={styles.conflictTitle} numberOfLines={1}>
                  {name}
                </Text>
                <Text style={styles.conflictDetail}>{summary.label}</Text>
                <View style={styles.conflictActions}>
                  <Pressable
                    onPress={() => {
                      void handleKeepMine(c.id);
                    }}
                    accessibilityRole="button"
                    accessibilityLabel="端末の評価を採用"
                    style={({ pressed }) => [
                      styles.conflictBtn,
                      styles.conflictBtnPrimary,
                      pressed && styles.pressed,
                    ]}
                  >
                    <Text style={styles.conflictBtnPrimaryText}>端末を採用</Text>
                  </Pressable>
                  <Pressable
                    onPress={() => keepServer(c.id)}
                    accessibilityRole="button"
                    accessibilityLabel="サーバの評価を採用"
                    style={({ pressed }) => [
                      styles.conflictBtn,
                      styles.conflictBtnGhost,
                      pressed && styles.pressed,
                    ]}
                  >
                    <Text style={styles.conflictBtnGhostText}>サーバを採用</Text>
                  </Pressable>
                  <Pressable
                    onPress={() => usePendingEdits.getState().dismissConflict(c.id)}
                    accessibilityRole="button"
                    accessibilityLabel="衝突を閉じる"
                    style={({ pressed }) => [
                      styles.conflictBtn,
                      styles.conflictBtnGhost,
                      pressed && styles.pressed,
                    ]}
                  >
                    <Text style={styles.conflictBtnGhostText}>閉じる</Text>
                  </Pressable>
                </View>
              </View>
            );
          })}
        </View>

        {/* アーティストの束ね方 */}
        <View style={styles.card}>
          <Text style={styles.cardTitle}>アーティストの束ね方</Text>
          <View style={styles.chipRow}>
            {(
              [
                { value: "artist", label: "アーティスト" },
                { value: "albumArtist", label: "アルバムアーティスト" },
              ] as { value: ArtistGrouping; label: string }[]
            ).map(({ value, label }) => {
              const active = artistGrouping === value;
              return (
                <Pressable
                  key={value}
                  onPress={() => setArtistGrouping(value)}
                  accessibilityRole="radio"
                  accessibilityState={{ checked: active }}
                  accessibilityLabel={label}
                  style={[styles.chip, active && styles.chipActive]}
                >
                  <Text style={[styles.chipText, active && styles.chipTextActive]}>{label}</Text>
                </Pressable>
              );
            })}
          </View>
        </View>

        <View style={styles.card}>
          <Text style={styles.cardTitle}>行に表示する情報</Text>
          <View style={styles.chipRow}>
            {META_FIELD_OPTIONS.map(({ field, label }) => {
              const active = rowMetaFields.includes(field);
              return (
                <Pressable
                  key={field}
                  onPress={() => toggleRowMetaField(field)}
                  accessibilityRole="checkbox"
                  accessibilityState={{ checked: active }}
                  accessibilityLabel={label}
                  style={[styles.chip, active && styles.chipActive]}
                >
                  <Text style={[styles.chipText, active && styles.chipTextActive]}>{label}</Text>
                </Pressable>
              );
            })}
          </View>
        </View>
      </ScrollView>
    </Screen>
  );
}

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <View style={styles.row}>
      <Text style={styles.rowLabel}>{label}</Text>
      <View style={styles.rowValue}>{children}</View>
    </View>
  );
}

const styles = StyleSheet.create({
  content: {
    padding: 16,
    gap: 16,
    // ミニプレイヤー（タブバー上に重なる ~60px）に最下部の項目が隠れないよう
    // 余白を確保する。他の一覧画面の listContent と同じ値に揃える。
    paddingBottom: 96,
  },
  heading: {
    color: PALETTE.text,
    fontSize: 28,
    fontWeight: "700",
  },
  card: {
    backgroundColor: PALETTE.surface,
    borderRadius: 14,
    borderWidth: 1,
    borderColor: PALETTE.border,
    padding: 16,
    gap: 4,
  },
  cardTitle: {
    color: PALETTE.textDim,
    fontSize: 13,
    fontWeight: "700",
    textTransform: "uppercase",
    letterSpacing: 0.5,
    marginBottom: 8,
  },
  row: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingVertical: 8,
    gap: 12,
  },
  rowLabel: {
    color: PALETTE.textDim,
    fontSize: 14,
  },
  rowValue: {
    flexShrink: 1,
  },
  value: {
    color: PALETTE.text,
    fontSize: 15,
    textAlign: "right",
  },
  serverValue: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    flexShrink: 1,
  },
  valueSub: {
    color: PALETTE.textDim,
    fontSize: 12,
    textAlign: "right",
    marginTop: 2,
  },
  badge: {
    color: PALETTE.textDim,
    fontSize: 12,
    fontWeight: "700",
    paddingHorizontal: 6,
    paddingVertical: 1,
    borderRadius: 8,
    backgroundColor: PALETTE.surfaceAlt,
    overflow: "hidden",
  },
  statusRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  dot: {
    width: 8,
    height: 8,
    borderRadius: 4,
  },
  error: {
    color: PALETTE.danger,
    fontSize: 13,
    paddingVertical: 4,
  },
  actions: {
    flexDirection: "row",
    gap: 10,
    marginTop: 12,
  },
  btn: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: 6,
    paddingVertical: 12,
    borderRadius: 10,
  },
  // 文言の長いボタン（「トークンを入力し直す」）は隣の「切断」より広く取る（btn の flex:1 を上書き）。
  btnWide: {
    flex: 2,
  },
  btnPrimary: {
    backgroundColor: PALETTE.accent,
  },
  btnPrimaryText: {
    color: BRAND.accentText,
    fontWeight: "700",
    fontSize: 15,
  },
  btnGhost: {
    borderWidth: 1,
    borderColor: PALETTE.border,
  },
  btnGhostText: {
    color: PALETTE.danger,
    fontWeight: "600",
    fontSize: 15,
  },
  btnDisabled: {
    opacity: 0.5,
  },
  pressed: {
    opacity: 0.7,
  },
  fieldLabel: {
    color: PALETTE.textDim,
    fontSize: 14,
    marginBottom: 8,
  },
  navRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    marginTop: 16,
    paddingVertical: 10,
    paddingHorizontal: 12,
    borderRadius: 10,
    backgroundColor: PALETTE.surfaceAlt,
  },
  navLabel: {
    color: PALETTE.text,
    fontSize: 15,
    fontWeight: "600",
  },
  navSub: {
    color: PALETTE.textDim,
    fontSize: 13,
    marginTop: 2,
  },
  chipRow: {
    flexDirection: "row",
    flexWrap: "wrap",
    gap: 8,
    marginTop: 4,
  },
  chip: {
    paddingVertical: 6,
    paddingHorizontal: 12,
    borderRadius: 16,
    borderWidth: 1,
    borderColor: PALETTE.border,
    backgroundColor: PALETTE.surfaceAlt,
  },
  chipActive: {
    backgroundColor: PALETTE.accent,
    borderColor: PALETTE.accent,
  },
  chipText: {
    color: PALETTE.textDim,
    fontSize: 13,
    fontWeight: "600",
  },
  chipTextActive: {
    color: BRAND.accentText,
  },
  syncBtn: {
    marginTop: 12,
  },
  syncNote: {
    color: PALETTE.textDim,
    fontSize: 12,
    marginTop: 8,
  },
  pendingList: {
    marginTop: 12,
    gap: 4,
  },
  pendingItem: {
    color: PALETTE.textDim,
    fontSize: 13,
  },
  conflictCard: {
    marginTop: 12,
    padding: 12,
    borderRadius: 10,
    backgroundColor: PALETTE.surfaceAlt,
    borderWidth: 1,
    borderColor: PALETTE.danger,
    gap: 6,
  },
  conflictTitle: {
    color: PALETTE.text,
    fontSize: 15,
    fontWeight: "700",
  },
  conflictDetail: {
    color: PALETTE.textDim,
    fontSize: 13,
  },
  conflictActions: {
    flexDirection: "row",
    flexWrap: "wrap",
    gap: 8,
    marginTop: 4,
  },
  conflictBtn: {
    paddingHorizontal: 10,
    paddingVertical: 8,
    borderRadius: 8,
  },
  conflictBtnPrimary: {
    backgroundColor: PALETTE.accent,
  },
  conflictBtnPrimaryText: {
    color: BRAND.accentText,
    fontWeight: "700",
    fontSize: 13,
  },
  conflictBtnGhost: {
    borderWidth: 1,
    borderColor: PALETTE.border,
  },
  conflictBtnGhostText: {
    color: PALETTE.text,
    fontWeight: "600",
    fontSize: 13,
  },
});
