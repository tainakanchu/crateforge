// サーバー一覧（複数サーバー #92）。登録済みサーバーの切替・名前の変更・削除と、
// mDNS で見つかった未登録サーバーの追加（接続画面の追加モードへ）を行う。
// - 切替は保存済みトークンで疎通確認してから（ペアリング不要）。失敗したら今のサーバーに留まる。
// - 別サーバーへ切り替えると core が再生キューを消すので、キューがあれば確認する。
// - 開いている間は mDNS を探し、結果は接続ストアへ渡る（reportDiscovered）。
// - 近くのサーバーには、ペアリングし直しが要る登録済みサーバー（トークン無し・不一致）も出す。
// - 削除するとそのサーバーのダウンロードも消える（core）。確認にその容量を出す。

import { useEffect, useMemo, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Modal,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useRouter } from "expo-router";

import {
  type ApiErrorKind,
  type ServerEntry,
  pairingCandidates,
  serverUrls,
  selectIsOffline,
  serverLabel,
  serverNeedsPairing,
  useConnection,
  useDownloads,
} from "@crateforge/core";
import { formatBytes } from "@/features/offline/format";
import Screen from "@/components/Screen";
import BackButton from "@/components/BackButton";
import { showActionSheet } from "@/components/ActionSheet";
import { BRAND, PALETTE } from "@/constants/brand";
import { discoveryAvailable, useDiscovery } from "@/lib/mdnsDiscovery";
import { confirmQueueLoss } from "@/features/servers/confirm";

const DISCOVERY_AVAILABLE = discoveryAvailable();

/** 切替失敗の短い表示（詳細は accessibilityHint）。 */
function shortSwitchError(kind: ApiErrorKind | null): string {
  if (kind === "unauthorized") return "トークン不一致";
  if (kind === "network" || kind === "timeout" || kind === "notCrateforge") return "届きません";
  return "接続できません";
}

/** 新しく使った順（自動選択の優先順位と同じ）。 */
function sortServers(list: ServerEntry[]): ServerEntry[] {
  return [...list].sort(
    (a, b) => (b.lastConnectedAt ?? -1) - (a.lastConnectedAt ?? -1) || b.addedAt - a.addedAt,
  );
}

/** URL のホスト部（表示用）。 */
function hostOf(baseUrl: string): string {
  return baseUrl.replace(/^https?:\/\//i, "");
}

export default function ServersScreen() {
  const router = useRouter();
  const servers = useConnection((s) => s.servers);
  const activeServerId = useConnection((s) => s.activeServerId);
  const switchingTo = useConnection((s) => s.switchingTo);
  const status = useConnection((s) => s.status);
  const errorKind = useConnection((s) => s.errorKind);
  const checking = useConnection((s) => s.checking);
  const offline = useConnection(selectIsOffline);
  const discovered = useConnection((s) => s.discovered);
  const [rowErrors, setRowErrors] = useState<
    Record<string, { short: string; detail: string; kind: ApiErrorKind | null }>
  >({});
  const [renaming, setRenaming] = useState<ServerEntry | null>(null);

  // つながったサーバー（ペアリングし直し・追加の後で戻ってきた等）の古い失敗表示は消す。
  useEffect(() => {
    if (status !== "connected" || !activeServerId) return;
    setRowErrors((prev) => {
      if (!prev[activeServerId]) return prev;
      const next = { ...prev };
      delete next[activeServerId];
      return next;
    });
  }, [status, activeServerId]);

  // 開いている間は近くのサーバーを探す（結果は接続ストアの discovered に入る）。
  useDiscovery(DISCOVERY_AVAILABLE);

  const list = useMemo(() => sortServers(Object.values(servers)), [servers]);
  // 未登録のものと、ペアリングし直しが要る登録済みのもの（切替がトークン不一致で失敗したものも）。
  const nearby = useMemo(() => {
    const conn = { activeServerId, status, errorKind };
    return pairingCandidates(
      servers,
      discovered,
      (id) =>
        rowErrors[id]?.kind === "unauthorized" || (servers[id] != null && serverNeedsPairing(servers[id], conn)),
    );
  }, [servers, discovered, rowErrors, activeServerId, status, errorKind]);

  function setRowError(id: string, e: { short: string; detail: string; kind: ApiErrorKind | null } | null) {
    setRowErrors((prev) => {
      const next = { ...prev };
      if (e) next[id] = e;
      else delete next[id];
      return next;
    });
  }

  async function handleSelect(entry: ServerEntry) {
    const isActive = entry.id === activeServerId;
    if (isActive && status === "connected") return;
    if (switchingTo != null) return;
    if (!isActive && !(await confirmQueueLoss())) return;
    setRowError(entry.id, null);
    const res = await useConnection.getState().switchServer(entry.id);
    if (!res.ok) {
      setRowError(entry.id, { short: shortSwitchError(res.errorKind), detail: res.error, kind: res.errorKind });
      return;
    }
    // 接続先が無くてここへ来た（Gate から）なら、繋がったらライブラリへ。
    if (!router.canGoBack()) router.replace("/");
  }

  function confirmRemove(entry: ServerEntry) {
    const label = serverLabel(entry);
    const isActive = entry.id === activeServerId;
    const bytes = useDownloads.getState().serverBytes(entry.id);
    const lines = [label];
    if (isActive) lines.push("接続中のサーバーです");
    if (bytes > 0) lines.push(`ダウンロード（${formatBytes(bytes)}）も削除されます`);
    Alert.alert(
      "サーバーを削除しますか？",
      lines.join("\n"),
      [
        { text: "キャンセル", style: "cancel" },
        {
          text: "削除",
          style: "destructive",
          onPress: () => {
            setRowError(entry.id, null);
            void useConnection.getState().removeServer(entry.id);
          },
        },
      ],
      { cancelable: true },
    );
  }

  function openMenu(entry: ServerEntry) {
    showActionSheet({
      title: serverLabel(entry),
      subtitle: entry.baseUrl,
      actions: [
        { label: "名前を変更", onPress: () => setRenaming(entry) },
        // 他に覚えているアドレス（VPN・前の IP 等）。使わなくなったものだけ利用者が忘れさせる。
        ...serverUrls(entry)
          .slice(1)
          .map((u) => ({
            label: `${hostOf(u)} を忘れる`,
            onPress: () => void useConnection.getState().forgetServerUrl(entry.id, u),
          })),
        { label: "削除", destructive: true, onPress: () => confirmRemove(entry) },
      ],
    });
  }

  function rowState(entry: ServerEntry): { text: string; tone: "ok" | "pending" | "warn" | "error" } | null {
    if (switchingTo === entry.id) return { text: "切替中…", tone: "pending" };
    const err = rowErrors[entry.id];
    if (err) return { text: err.short, tone: "error" };
    if (entry.id !== activeServerId) return null;
    if (status === "connecting" || checking) return { text: "確認中", tone: "pending" };
    if (status === "connected") return { text: "接続中", tone: "ok" };
    if (offline) return { text: "届きません", tone: "warn" };
    if (status === "error" && errorKind === "unauthorized") return { text: "トークン不一致", tone: "error" };
    return null;
  }

  const toneColor = { ok: PALETTE.success, pending: PALETTE.textDim, warn: "#E0A93B", error: PALETTE.danger };

  return (
    <Screen>
      {router.canGoBack() ? <BackButton /> : null}
      <ScrollView contentContainerStyle={styles.content}>
        <View style={styles.headerRow}>
          <Text style={styles.heading}>サーバー</Text>
          <Pressable
            onPress={() => router.push({ pathname: "/connect", params: { add: "1" } })}
            accessibilityRole="button"
            accessibilityLabel="サーバーを追加"
            accessibilityHint="今の接続はそのまま、新しいサーバーを登録します"
            hitSlop={8}
            style={({ pressed }) => [styles.addBtn, pressed && styles.pressed]}
          >
            <Ionicons name="add" size={18} color={BRAND.accentText} />
            <Text style={styles.addText}>追加</Text>
          </Pressable>
        </View>

        <View style={styles.card}>
          {list.length === 0 ? <Text style={styles.empty}>登録済みのサーバーはありません</Text> : null}
          {list.map((entry, i) => {
            const label = serverLabel(entry);
            const isActive = entry.id === activeServerId;
            const st = rowState(entry);
            const err = rowErrors[entry.id];
            return (
              <View key={entry.id} style={[styles.serverRow, i > 0 && styles.serverRowBorder]}>
                <Pressable
                  onPress={() => void handleSelect(entry)}
                  onLongPress={() => openMenu(entry)}
                  accessibilityRole="button"
                  accessibilityLabel={label}
                  accessibilityState={{ selected: isActive, busy: switchingTo === entry.id }}
                  accessibilityHint={err?.detail ?? (isActive ? undefined : "このサーバーに切り替えます")}
                  style={({ pressed }) => [styles.serverMain, pressed && styles.pressed]}
                >
                  <Ionicons
                    name={isActive ? "checkmark-circle" : "desktop-outline"}
                    size={22}
                    color={isActive ? PALETTE.accent : PALETTE.textDim}
                  />
                  <View style={styles.serverBody}>
                    <Text style={[styles.serverName, isActive && styles.serverNameActive]} numberOfLines={1}>
                      {label}
                    </Text>
                    <Text style={styles.serverAddr} numberOfLines={1}>
                      {hostOf(entry.baseUrl)}
                    </Text>
                  </View>
                  {switchingTo === entry.id ? <ActivityIndicator size="small" color={PALETTE.textDim} /> : null}
                  {st ? <Text style={[styles.state, { color: toneColor[st.tone] }]}>{st.text}</Text> : null}
                </Pressable>
                <Pressable
                  onPress={() => openMenu(entry)}
                  accessibilityRole="button"
                  accessibilityLabel={`${label} のメニュー`}
                  hitSlop={8}
                  style={({ pressed }) => [styles.menuBtn, pressed && styles.pressed]}
                >
                  <Ionicons name="ellipsis-horizontal" size={20} color={PALETTE.textDim} />
                </Pressable>
              </View>
            );
          })}
        </View>

        {DISCOVERY_AVAILABLE ? (
          <View style={styles.card}>
            <Text style={styles.cardTitle}>近くのサーバー</Text>
            {nearby.length === 0 ? (
              <Text style={styles.empty}>検索中…</Text>
            ) : (
              nearby.map((c) => {
                const name = c.serverName ?? c.name ?? hostOf(c.baseUrl);
                const registered = c.registeredId != null;
                return (
                  <Pressable
                    key={`${c.serverId ?? ""}|${c.baseUrl}`}
                    onPress={() =>
                      router.push({ pathname: "/connect", params: { add: "1", url: c.baseUrl, pair: "1" } })
                    }
                    accessibilityRole="button"
                    accessibilityLabel={registered ? `${name} をペアリングし直す` : `${name} を追加`}
                    accessibilityHint="デスクトップで承認すると登録されます"
                    style={({ pressed }) => [styles.serverMain, pressed && styles.pressed]}
                  >
                    <Ionicons name="wifi-outline" size={20} color={PALETTE.accent} />
                    <View style={styles.serverBody}>
                      <Text style={styles.serverName} numberOfLines={1}>
                        {name}
                      </Text>
                      <Text style={styles.serverAddr} numberOfLines={1}>
                        {hostOf(c.baseUrl)}
                      </Text>
                    </View>
                    {registered ? <Text style={styles.nearbyTag}>登録済み</Text> : null}
                    <Ionicons
                      name={registered ? "refresh-circle-outline" : "add-circle-outline"}
                      size={20}
                      color={PALETTE.accent}
                    />
                  </Pressable>
                );
              })
            )}
          </View>
        ) : null}
      </ScrollView>

      <RenameDialog entry={renaming} onClose={() => setRenaming(null)} />
    </Screen>
  );
}

/** 名前の変更（端末側の表示名。空にするとサーバー名に戻る）。 */
function RenameDialog({ entry, onClose }: { entry: ServerEntry | null; onClose: () => void }) {
  return (
    <Modal visible={entry != null} transparent animationType="fade" onRequestClose={onClose}>
      {entry ? <RenameBody key={entry.id} entry={entry} onClose={onClose} /> : null}
    </Modal>
  );
}

function RenameBody({ entry, onClose }: { entry: ServerEntry; onClose: () => void }) {
  const [text, setText] = useState(entry.alias ?? entry.name ?? "");
  const placeholder = entry.name ?? hostOf(entry.baseUrl);
  function save() {
    void useConnection.getState().renameServer(entry.id, text.trim() === "" ? null : text);
    onClose();
  }
  return (
    <View style={styles.backdrop}>
      <View style={styles.dialog}>
        <Text style={styles.dialogTitle}>名前を変更</Text>
        <TextInput
          value={text}
          onChangeText={setText}
          placeholder={placeholder}
          placeholderTextColor={PALETTE.textFaint}
          autoFocus
          maxLength={64}
          returnKeyType="done"
          onSubmitEditing={save}
          style={styles.input}
          accessibilityLabel="サーバーの名前"
          accessibilityHint="空にするとデスクトップ側の名前に戻ります"
        />
        <View style={styles.dialogActions}>
          <Pressable
            onPress={onClose}
            accessibilityRole="button"
            accessibilityLabel="キャンセル"
            style={({ pressed }) => [styles.dialogBtn, pressed && styles.pressed]}
          >
            <Text style={styles.dialogBtnText}>キャンセル</Text>
          </Pressable>
          <Pressable
            onPress={save}
            accessibilityRole="button"
            accessibilityLabel="保存"
            style={({ pressed }) => [styles.dialogBtn, styles.dialogBtnPrimary, pressed && styles.pressed]}
          >
            <Text style={styles.dialogBtnPrimaryText}>保存</Text>
          </Pressable>
        </View>
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  nearbyTag: {
    color: PALETTE.textFaint,
    fontSize: 12,
  },
  content: {
    padding: 16,
    gap: 16,
    paddingBottom: 96,
  },
  headerRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
  },
  heading: {
    color: PALETTE.text,
    fontSize: 28,
    fontWeight: "700",
  },
  addBtn: {
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
    backgroundColor: PALETTE.accent,
    borderRadius: 16,
    paddingHorizontal: 12,
    paddingVertical: 6,
  },
  addText: {
    color: BRAND.accentText,
    fontSize: 14,
    fontWeight: "700",
  },
  card: {
    backgroundColor: PALETTE.surface,
    borderRadius: 14,
    borderWidth: 1,
    borderColor: PALETTE.border,
    paddingHorizontal: 16,
    paddingVertical: 8,
  },
  cardTitle: {
    color: PALETTE.textDim,
    fontSize: 13,
    fontWeight: "700",
    textTransform: "uppercase",
    letterSpacing: 0.5,
    marginTop: 8,
    marginBottom: 4,
  },
  empty: {
    color: PALETTE.textFaint,
    fontSize: 14,
    paddingVertical: 12,
  },
  serverRow: {
    flexDirection: "row",
    alignItems: "center",
  },
  serverRowBorder: {
    borderTopWidth: StyleSheet.hairlineWidth,
    borderTopColor: PALETTE.border,
  },
  serverMain: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    paddingVertical: 12,
  },
  serverBody: {
    flex: 1,
  },
  serverName: {
    color: PALETTE.text,
    fontSize: 16,
    fontWeight: "600",
  },
  serverNameActive: {
    color: PALETTE.accent,
  },
  serverAddr: {
    color: PALETTE.textDim,
    fontSize: 13,
    marginTop: 2,
  },
  state: {
    fontSize: 13,
    fontWeight: "600",
  },
  menuBtn: {
    paddingLeft: 12,
    paddingVertical: 12,
  },
  pressed: {
    opacity: 0.7,
  },
  backdrop: {
    flex: 1,
    backgroundColor: "rgba(0,0,0,0.6)",
    justifyContent: "center",
    padding: 24,
  },
  dialog: {
    backgroundColor: PALETTE.surface,
    borderRadius: 14,
    borderWidth: 1,
    borderColor: PALETTE.border,
    padding: 16,
    gap: 12,
  },
  dialogTitle: {
    color: PALETTE.text,
    fontSize: 17,
    fontWeight: "700",
  },
  input: {
    backgroundColor: PALETTE.surfaceAlt,
    borderWidth: 1,
    borderColor: PALETTE.border,
    borderRadius: 10,
    paddingHorizontal: 14,
    paddingVertical: 10,
    color: PALETTE.text,
    fontSize: 16,
  },
  dialogActions: {
    flexDirection: "row",
    justifyContent: "flex-end",
    gap: 8,
  },
  dialogBtn: {
    paddingHorizontal: 16,
    paddingVertical: 10,
    borderRadius: 10,
    borderWidth: 1,
    borderColor: PALETTE.border,
  },
  dialogBtnPrimary: {
    backgroundColor: PALETTE.accent,
    borderColor: PALETTE.accent,
  },
  dialogBtnText: {
    color: PALETTE.text,
    fontSize: 15,
    fontWeight: "600",
  },
  dialogBtnPrimaryText: {
    color: BRAND.accentText,
    fontSize: 15,
    fontWeight: "700",
  },
});
