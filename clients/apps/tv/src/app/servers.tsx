// Crateforge TV サーバー一覧（複数サーバー #92）。
// 登録済みサーバーの切替（保存済みトークンで確認。ペアリング不要）・名前の変更・削除と、
// mDNS で見つかった未登録サーバーの追加（接続画面の追加モードへ）。D-pad で操作する。
// - 各行は [サーバー（決定で切替）] [名前] [削除] の 3 つのフォーカス先。削除は確認つき。
// - 別サーバーへ切り替えると core が再生キューを消すので、キューがあれば確認する。
// - 近くのサーバーには、ペアリングし直しが要る登録済みサーバー（トークン無し・不一致）も出す。

import { useEffect, useMemo, useState } from "react";
import { Alert, Pressable, ScrollView, StyleSheet, Text, TextInput, View } from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";
import { useRouter } from "expo-router";

import {
  type ApiErrorKind,
  type ServerEntry,
  pairingCandidates,
  selectIsOffline,
  serverLabel,
  serverNeedsPairing,
  useConnection,
} from "@crateforge/core";
import { PALETTE, TV_FONT, FOCUS_RING } from "@/theme/palette";
import { discoveryAvailable, useDiscovery } from "@/lib/mdnsDiscovery";
import { confirmQueueLoss } from "@/lib/confirm";

const DISCOVERY_AVAILABLE = discoveryAvailable();

function shortSwitchError(kind: ApiErrorKind | null): string {
  if (kind === "unauthorized") return "トークン不一致";
  if (kind === "network" || kind === "timeout" || kind === "notCrateforge") return "届きません";
  return "接続できません";
}

function hostOf(baseUrl: string): string {
  return baseUrl.replace(/^https?:\/\//i, "");
}

function sortServers(list: ServerEntry[]): ServerEntry[] {
  return [...list].sort(
    (a, b) => (b.lastConnectedAt ?? -1) - (a.lastConnectedAt ?? -1) || b.addedAt - a.addedAt,
  );
}

export default function ServersScreen() {
  const router = useRouter();
  const servers = useConnection((s) => s.servers);
  const activeServerId = useConnection((s) => s.activeServerId);
  const switchingTo = useConnection((s) => s.switchingTo);
  const status = useConnection((s) => s.status);
  const errorKind = useConnection((s) => s.errorKind);
  const offline = useConnection(selectIsOffline);
  const discovered = useConnection((s) => s.discovered);
  const [focused, setFocused] = useState<string | null>(null);
  const [rowErrors, setRowErrors] = useState<Record<string, { text: string; kind: ApiErrorKind | null }>>({});
  const [renaming, setRenaming] = useState<ServerEntry | null>(null);

  useDiscovery(DISCOVERY_AVAILABLE);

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

  const focusProps = (key: string) => ({
    onFocus: () => setFocused(key),
    onBlur: () => setFocused((k) => (k === key ? null : k)),
  });

  async function handleSelect(entry: ServerEntry) {
    const isActive = entry.id === activeServerId;
    if ((isActive && status === "connected") || switchingTo != null) return;
    if (!isActive && !(await confirmQueueLoss())) return;
    setRowErrors(({ [entry.id]: _drop, ...rest }) => rest);
    const res = await useConnection.getState().switchServer(entry.id);
    if (!res.ok) {
      setRowErrors((prev) => ({ ...prev, [entry.id]: { text: shortSwitchError(res.errorKind), kind: res.errorKind } }));
      return;
    }
    // 接続先が無くてここへ来た（Gate から）なら、繋がったらホームへ。
    if (!isActive) router.replace("/");
  }

  function confirmRemove(entry: ServerEntry) {
    const label = serverLabel(entry);
    Alert.alert(
      "サーバーを削除しますか？",
      entry.id === activeServerId ? `${label}\n接続中のサーバーです` : label,
      [
        { text: "キャンセル", style: "cancel" },
        {
          text: "削除",
          style: "destructive",
          onPress: () => void useConnection.getState().removeServer(entry.id),
        },
      ],
      { cancelable: true },
    );
  }

  function rowState(entry: ServerEntry): { text: string; color: string } | null {
    if (switchingTo === entry.id) return { text: "切替中…", color: PALETTE.textSub };
    const err = rowErrors[entry.id];
    if (err) return { text: err.text, color: PALETTE.error };
    if (entry.id !== activeServerId) return null;
    if (status === "connecting") return { text: "確認中", color: PALETTE.textSub };
    if (status === "connected") return { text: "接続中", color: PALETTE.teal };
    if (offline) return { text: "届きません", color: "#E0A93B" };
    if (status === "error" && errorKind === "unauthorized") return { text: "トークン不一致", color: PALETTE.error };
    return null;
  }

  return (
    <SafeAreaView style={styles.safe}>
      <ScrollView contentContainerStyle={styles.container}>
        <View style={styles.header}>
          <Text style={styles.title}>サーバー</Text>
          <Pressable
            style={[styles.button, focused === "add" && styles.buttonFocused]}
            {...focusProps("add")}
            onPress={() => router.push({ pathname: "/connect", params: { add: "1" } })}
            accessibilityLabel="サーバーを追加"
          >
            <Text style={styles.buttonText}>＋ 追加</Text>
          </Pressable>
          {router.canGoBack() && activeServerId ? (
            <Pressable
              style={[styles.button, focused === "back" && styles.buttonFocused]}
              {...focusProps("back")}
              onPress={() => router.back()}
              accessibilityLabel="戻る"
            >
              <Text style={styles.buttonText}>← 戻る</Text>
            </Pressable>
          ) : null}
        </View>

        {renaming ? (
          <RenamePanel entry={renaming} onClose={() => setRenaming(null)} />
        ) : null}

        <View style={styles.list}>
          {list.length === 0 ? <Text style={styles.hint}>登録済みのサーバーはありません</Text> : null}
          {list.map((entry, i) => {
            const label = serverLabel(entry);
            const isActive = entry.id === activeServerId;
            const st = rowState(entry);
            return (
              <View key={entry.id} style={styles.row}>
                <Pressable
                  style={[styles.rowMain, focused === `row:${entry.id}` && styles.rowFocused]}
                  {...focusProps(`row:${entry.id}`)}
                  onPress={() => void handleSelect(entry)}
                  onLongPress={() => confirmRemove(entry)}
                  hasTVPreferredFocus={i === 0 && !renaming}
                  accessibilityLabel={label}
                  accessibilityState={{ selected: isActive }}
                >
                  <Text style={[styles.rowMark, isActive && styles.rowMarkActive]}>{isActive ? "●" : "○"}</Text>
                  <View style={styles.rowBody}>
                    <Text style={[styles.rowName, isActive && styles.rowNameActive]} numberOfLines={1}>
                      {label}
                    </Text>
                    <Text style={styles.rowAddr} numberOfLines={1}>
                      {hostOf(entry.baseUrl)}
                    </Text>
                  </View>
                  {st ? <Text style={[styles.rowState, { color: st.color }]}>{st.text}</Text> : null}
                </Pressable>
                <Pressable
                  style={[styles.smallButton, focused === `rename:${entry.id}` && styles.buttonFocused]}
                  {...focusProps(`rename:${entry.id}`)}
                  onPress={() => setRenaming(entry)}
                  accessibilityLabel={`${label} の名前を変更`}
                >
                  <Text style={styles.smallButtonText}>名前</Text>
                </Pressable>
                <Pressable
                  style={[styles.smallButton, styles.dangerButton, focused === `remove:${entry.id}` && styles.buttonFocused]}
                  {...focusProps(`remove:${entry.id}`)}
                  onPress={() => confirmRemove(entry)}
                  accessibilityLabel={`${label} を削除`}
                >
                  <Text style={styles.smallButtonText}>削除</Text>
                </Pressable>
              </View>
            );
          })}
        </View>

        {DISCOVERY_AVAILABLE ? (
          <View style={styles.list}>
            <Text style={styles.sectionLabel}>近くのサーバー</Text>
            {nearby.length === 0 ? (
              <Text style={styles.hint}>検索中…</Text>
            ) : (
              nearby.map((c) => {
                const key = `near:${c.serverId ?? ""}|${c.baseUrl}`;
                const name = c.serverName ?? c.name ?? hostOf(c.baseUrl);
                const registered = c.registeredId != null;
                return (
                  <Pressable
                    key={key}
                    style={[styles.rowMain, focused === key && styles.rowFocused]}
                    {...focusProps(key)}
                    onPress={() =>
                      router.push({
                        pathname: "/connect",
                        params: { add: "1", address: hostOf(c.baseUrl), pair: "1" },
                      })
                    }
                    accessibilityLabel={registered ? `${name} をペアリングし直す` : `${name} を追加`}
                  >
                    <Text style={styles.rowMark}>{registered ? "↻" : "＋"}</Text>
                    <View style={styles.rowBody}>
                      <Text style={styles.rowName} numberOfLines={1}>
                        {name}
                      </Text>
                      <Text style={styles.rowAddr} numberOfLines={1}>
                        {registered ? `${hostOf(c.baseUrl)} ・ 登録済み` : hostOf(c.baseUrl)}
                      </Text>
                    </View>
                  </Pressable>
                );
              })
            )}
          </View>
        ) : null}
      </ScrollView>
    </SafeAreaView>
  );
}

/** 名前の変更（端末側の表示名。空にするとサーバー名に戻る）。 */
function RenamePanel({ entry, onClose }: { entry: ServerEntry; onClose: () => void }) {
  const [text, setText] = useState(entry.alias ?? entry.name ?? "");
  const [focused, setFocused] = useState<string | null>(null);
  const save = () => {
    void useConnection.getState().renameServer(entry.id, text.trim() === "" ? null : text);
    onClose();
  };
  const focusProps = (key: string) => ({
    onFocus: () => setFocused(key),
    onBlur: () => setFocused((k) => (k === key ? null : k)),
  });
  return (
    <View style={styles.renamePanel}>
      <Text style={styles.sectionLabel}>名前を変更</Text>
      <TextInput
        style={[styles.input, focused === "input" && FOCUS_RING]}
        value={text}
        onChangeText={setText}
        placeholder={entry.name ?? hostOf(entry.baseUrl)}
        placeholderTextColor={PALETTE.textSub}
        maxLength={64}
        autoCorrect={false}
        onSubmitEditing={save}
        hasTVPreferredFocus
        {...focusProps("input")}
        accessibilityLabel="サーバーの名前"
      />
      <View style={styles.renameActions}>
        <Pressable
          style={[styles.button, focused === "save" && styles.buttonFocused]}
          {...focusProps("save")}
          onPress={save}
          accessibilityLabel="保存"
        >
          <Text style={styles.buttonText}>保存</Text>
        </Pressable>
        <Pressable
          style={[styles.button, focused === "cancel" && styles.buttonFocused]}
          {...focusProps("cancel")}
          onPress={onClose}
          accessibilityLabel="キャンセル"
        >
          <Text style={styles.buttonText}>キャンセル</Text>
        </Pressable>
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  safe: {
    flex: 1,
    backgroundColor: PALETTE.bg,
  },
  container: {
    padding: 64,
    gap: 32,
  },
  header: {
    flexDirection: "row",
    alignItems: "center",
    gap: 24,
  },
  title: {
    flex: 1,
    fontSize: TV_FONT.xl,
    fontWeight: "700",
    color: PALETTE.teal,
  },
  list: {
    gap: 12,
  },
  sectionLabel: {
    fontSize: TV_FONT.sm,
    color: PALETTE.textSub,
  },
  hint: {
    fontSize: TV_FONT.sm,
    color: PALETTE.textSub,
    paddingVertical: 12,
  },
  row: {
    flexDirection: "row",
    alignItems: "stretch",
    gap: 12,
  },
  rowMain: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 20,
    backgroundColor: PALETTE.surface,
    borderRadius: 8,
    borderWidth: 3,
    borderColor: "transparent",
    paddingVertical: 18,
    paddingHorizontal: 24,
  },
  rowFocused: {
    borderColor: PALETTE.teal,
    backgroundColor: PALETTE.focusBg,
  },
  rowMark: {
    fontSize: TV_FONT.md,
    color: PALETTE.textSub,
    width: 28,
    textAlign: "center",
  },
  rowMarkActive: {
    color: PALETTE.teal,
  },
  rowBody: {
    flex: 1,
  },
  rowName: {
    fontSize: TV_FONT.md,
    color: PALETTE.text,
    fontWeight: "600",
  },
  rowNameActive: {
    color: PALETTE.teal,
  },
  rowAddr: {
    fontSize: TV_FONT.xs,
    color: PALETTE.textSub,
    marginTop: 4,
    fontVariant: ["tabular-nums"],
  },
  rowState: {
    fontSize: TV_FONT.sm,
    fontWeight: "600",
  },
  button: {
    backgroundColor: PALETTE.surface,
    paddingVertical: 16,
    paddingHorizontal: 36,
    borderRadius: 8,
    borderWidth: 3,
    borderColor: "transparent",
  },
  buttonFocused: {
    borderColor: PALETTE.teal,
  },
  buttonText: {
    fontSize: TV_FONT.md,
    color: PALETTE.text,
    fontWeight: "600",
  },
  smallButton: {
    justifyContent: "center",
    backgroundColor: PALETTE.surface,
    paddingHorizontal: 24,
    borderRadius: 8,
    borderWidth: 3,
    borderColor: "transparent",
  },
  dangerButton: {
    backgroundColor: "#5C1A1A",
  },
  smallButtonText: {
    fontSize: TV_FONT.sm,
    color: PALETTE.text,
    fontWeight: "600",
  },
  renamePanel: {
    backgroundColor: PALETTE.surface,
    borderRadius: 8,
    borderWidth: 1,
    borderColor: PALETTE.border,
    padding: 24,
    gap: 16,
  },
  input: {
    backgroundColor: PALETTE.bg,
    color: PALETTE.text,
    fontSize: TV_FONT.md,
    padding: 16,
    borderRadius: 8,
    borderWidth: 2,
    borderColor: PALETTE.border,
  },
  renameActions: {
    flexDirection: "row",
    gap: 16,
  },
});
