// Connect 画面。手入力（URL + token）・QR スキャン・mDNS 発見ホスト選択の 3 通りでサーバーに接続する。
// 発見ホスト選択時はトークン不要のペアリングフロー（pairStart→コード表示→pairPoll→接続）に入る。
// 接続成功後の遷移は _layout の Gate が担う（status==='connected' で / へ）。
//
// サーバー追加モード（/connect?add=1。サーバー一覧の「追加」「近くのサーバー」から。#92）:
// - 今の接続を切らずに新しいサーバーを足す（core の addServer: 疎通確認できたら登録して切替、
//   失敗しても今の接続は変わらない）。失敗は画面内だけで表示し、成功したら前の画面（一覧）へ戻る。
// - 新しいサーバーに切り替わるとキューが消えるので、キューがあれば先に確認する。
// - url=… で URL を入れた状態で開き、pair=1 ならそのアドレスでペアリングを始める（mDNS の候補から）。
//
// 近くのサーバーには登録済みのサーバーも出す（追加モードではペアリングし直しが要るものだけ）。トークンが
// 失効したサーバーを選び直してペアリングできるように。承認後の接続は同じ serverId のエントリを更新する。

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  KeyboardAvoidingView,
  Modal,
  Platform,
  Pressable,
  ScrollView,
  Text,
  TextInput,
  View,
  StyleSheet,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useLocalSearchParams, useRouter } from "expo-router";
import * as Device from "expo-device";
import type { DiscoveredService } from "expo-crateforge-mdns";

import Screen from "@/components/Screen";
import BackButton from "@/components/BackButton";
import { splitUrlToken } from "@/features/connect/splitUrlToken";
import { BRAND, PALETTE } from "@/constants/brand";
import { discoveryAvailable, useDiscovery } from "@/lib/mdnsDiscovery";
import { confirmQueueLoss } from "@/features/servers/confirm";
import {
  ApiClient,
  DESKTOP_API_SETTINGS_PATH,
  DESKTOP_PAIR_APPROVE_PATH,
  PAIRING_EXPIRED_MESSAGE,
  type PairingSession,
  describeApiError,
  discoveredBaseUrl,
  discoveredKey,
  pairingCandidates,
  serverNeedsPairing,
  startPairingSession,
  toDiscoveredCandidate,
  useConnection,
  useDownloads,
} from "@crateforge/core";
import QrScanner, { parseConnectionQr } from "@/features/connect/QrScanner";

// ネイティブ mDNS モジュールが使えるか（Expo Go / web では false）。
// false のときは探索 UI を出さず、従来どおり手入力 URL + QR で接続する。
const DISCOVERY_AVAILABLE = discoveryAvailable();

type PairingPhase = "idle" | "pairing" | "pairError";

export default function ConnectScreen() {
  const status = useConnection((s) => s.status);
  const router = useRouter();
  const hasDownloads = useDownloads((s) => Object.keys(s.entries).length > 0);
  const error = useConnection((s) => s.error);
  const savedUrl = useConnection((s) => s.baseUrl);
  const savedToken = useConnection((s) => s.token);
  const errorKind = useConnection((s) => s.errorKind);
  const lastBaseUrl = useConnection((s) => s.lastBaseUrl);
  const lastToken = useConnection((s) => s.lastToken);
  const params = useLocalSearchParams<{ reauth?: string; add?: string; url?: string; pair?: string }>();
  // サーバー追加モード（今の接続はそのまま。上の説明）。
  const [addMode] = useState(() => params.add === "1");
  const hasServers = useConnection((s) => Object.keys(s.servers ?? {}).length > 0);
  const servers = useConnection((s) => s.servers);
  // トークン再入力モード（設定/未接続バナーの「トークンを入力し直す」から来た、または 401 で開いた）。
  // URL は残し、旧トークンは入れない（同じトークンでは直らないため）。
  const [reauth] = useState(
    () => !addMode && (params.reauth === "1" || (status === "error" && errorKind === "unauthorized")),
  );
  // 保存済み（または切断時に残した）接続先を初期表示する。追加モードは渡された URL（無ければ空）。
  const [url, setUrl] = useState(
    addMode ? (params.url ?? "") : (params.url ?? savedUrl ?? lastBaseUrl ?? ""),
  );
  const [token, setToken] = useState(addMode || reauth ? "" : (savedToken ?? lastToken ?? ""));
  // 画面を開いた時点で残っている前回の接続エラーはクリアする（今回の試行の結果だけ表示する）。
  // 追加モードでは今のサーバーの状態（オフライン等）を触らない。
  useEffect(() => {
    if (addMode) return;
    const st = useConnection.getState();
    if (st.status === "error") useConnection.setState({ status: "idle", error: null });
  }, [addMode]);
  // 直近の試行で使ったトークンが空だったか（401 のときの文言を出し分ける）。
  const [triedWithoutToken, setTriedWithoutToken] = useState(false);
  // 追加モードの試行状態（ストアの status は今のサーバーのものなので使わない）。
  const [adding, setAdding] = useState(false);
  const [addError, setAddError] = useState<string | null>(null);
  // 入力を変えたら前回の試行のエラー表示は消す。
  const clearError = () => {
    if (addMode) {
      setAddError(null);
      return;
    }
    const st = useConnection.getState();
    if (st.status === "error") useConnection.setState({ status: "idle", error: null });
  };
  const [scanning, setScanning] = useState(false);

  // ペアリングフロー状態（発見ホスト選択時に使う）
  const [pairingPhase, setPairingPhase] = useState<PairingPhase>("idle");
  const [pairingCode, setPairingCode] = useState<string | null>(null);
  const [pairingError, setPairingError] = useState<string | null>(null);
  const [pairingBaseUrl, setPairingBaseUrl] = useState<string | null>(null);
  // 進行中のペアリング（core の状態機械）。cancel でポーリングごと止まる。
  const pairingRef = useRef<PairingSession | null>(null);

  const connecting = addMode ? adding : status === "connecting";
  // 接続失敗がデスクトップ不達（network/timeout）なら、ルートの接続監視が同じ接続先で自動再試行している
  // （入力を変えると status が idle に戻り再試行も止まる）。そのときだけ自動接続の案内を添える（round-3 N3）。
  const autoRetrying = status === "error" && (errorKind === "network" || errorKind === "timeout");

  const stopPolling = useCallback(() => {
    pairingRef.current?.cancel();
    pairingRef.current = null;
  }, []);

  // アンマウント時にポーリングを確実に止める
  useEffect(() => {
    return () => stopPolling();
  }, [stopPolling]);

  // mDNS 探索: ペアリング中以外に走らせる。ネイティブが無ければ何もしない（結果は接続ストアにも渡る）。
  const found = useDiscovery(DISCOVERY_AVAILABLE && pairingPhase === "idle");
  // 登録済みのサーバーも出す（ペアリングし直し用）。追加モードではペアリングし直しが要るものだけ。
  const activeServerId = useConnection((s) => s.activeServerId);
  const discovered = useMemo(() => {
    const list = servers ?? {};
    const candidates = found.map(toDiscoveredCandidate).filter((c) => c != null);
    const conn = { activeServerId, status, errorKind };
    const pairable = pairingCandidates(
      list,
      candidates,
      (id) => !addMode || (list[id] != null && serverNeedsPairing(list[id], conn)),
    );
    const registered = new Map(pairable.map((c) => [c.baseUrl, c.registeredId]));
    return found
      .filter((svc) => registered.has(discoveredBaseUrl(svc)))
      .map((svc) => ({ svc, registered: registered.get(discoveredBaseUrl(svc)) != null }));
  }, [found, servers, addMode, activeServerId, status, errorKind]);

  /**
   * 追加モードで登録する（手入力 / QR / ペアリング承認後）。今の接続を保ったまま確認し、成功で前の画面へ。
   * 失敗時はエラー文言を返す（今の接続はそのまま）。
   */
  const commitAdd = useCallback(
    async (baseUrl: string, t: string | null): Promise<string | null> => {
      const res = await useConnection.getState().addServer(baseUrl, t);
      if (res.ok) {
        if (router.canGoBack()) router.back();
        else router.replace("/");
        return null;
      }
      setAddError(res.error);
      return res.error;
    },
    [router],
  );

  // URL 欄に `?token=` 付き URL が貼られたら URL とトークンへ自動分解する。
  function handleChangeUrl(text: string) {
    clearError();
    const split = splitUrlToken(text);
    if (split) {
      setUrl(split.baseUrl);
      setToken(split.token);
    } else {
      setUrl(text);
    }
  }

  function handleChangeToken(text: string) {
    clearError();
    setToken(text);
  }

  function connect(rawUrl: string, rawToken: string | null) {
    const t = rawToken && rawToken.trim() !== "" ? rawToken.trim() : null;
    setTriedWithoutToken(t == null);
    if (addMode) {
      void addServer(rawUrl, t);
      return;
    }
    void useConnection.getState().connect(rawUrl, t);
  }

  async function addServer(rawUrl: string, t: string | null) {
    if (!(await confirmQueueLoss())) return;
    setAdding(true);
    setAddError(null);
    try {
      await commitAdd(rawUrl, t);
    } finally {
      setAdding(false);
    }
  }

  function handleConnect() {
    const split = splitUrlToken(url);
    if (split) {
      setUrl(split.baseUrl);
      setToken(split.token);
      connect(split.baseUrl, split.token);
      return;
    }
    connect(url, token);
  }

  // ペアリングフロー開始: 発見ホストのアドレスで pairStart → code 表示 → pairPoll（core の pairingSession）。
  const startPairing = useCallback(
    (rawAddr: string) => {
      const baseUrl = rawAddr.trim();
      stopPolling();
      setPairingPhase("pairing");
      setPairingError(null);
      setPairingCode(null);
      setPairingBaseUrl(baseUrl);

      const fail = (message: string) => {
        setPairingPhase("pairError");
        setPairingError(message);
        setPairingCode(null);
      };

      let client: ApiClient;
      try {
        client = new ApiClient({ baseUrl, token: null });
      } catch (e) {
        fail(describeApiError(e, { action: "接続" }));
        return;
      }
      pairingRef.current = startPairingSession({
        client,
        deviceName: Device.deviceName ?? Device.modelName ?? "Mobile",
        platform: Platform.OS === "ios" ? "ios" : "android",
        onEvent: (ev) => {
          if (ev.type === "code") {
            setPairingCode(ev.code);
          } else if (ev.type === "approved") {
            if (addMode) {
              // 追加モード: 成功で前の画面へ、失敗はエラー表示（今の接続はそのまま）。
              void commitAdd(baseUrl, ev.token).then((err) => {
                if (err) fail(err);
              });
              return;
            }
            // Gate が / へリダイレクトする
            void useConnection.getState().connect(baseUrl, ev.token);
          } else if (ev.type === "expired") {
            fail(PAIRING_EXPIRED_MESSAGE);
          } else {
            fail(describeApiError(ev.error, { action: ev.stage === "start" ? "接続" : "承認の確認" }));
          }
        },
      });
    },
    [stopPolling, addMode, commitAdd],
  );

  // ペアリングをキャンセルしてフォームに戻る。
  const cancelPairing = useCallback(() => {
    stopPolling();
    setPairingPhase("idle");
    setPairingCode(null);
    setPairingError(null);
    setPairingBaseUrl(null);
  }, [stopPolling]);

  async function handlePickDiscovered(svc: DiscoveredService) {
    if (addMode && !(await confirmQueueLoss())) return;
    startPairing(discoveredKey(svc));
  }

  // サーバー一覧の「近くのサーバー」から来たら、そのアドレスでペアリングを始める（1 回だけ）。
  const autoPairStarted = useRef(false);
  useEffect(() => {
    if (autoPairStarted.current || params.pair !== "1" || !params.url) return;
    autoPairStarted.current = true;
    const target = params.url;
    void (async () => {
      if (addMode && !(await confirmQueueLoss())) return;
      startPairing(target);
    })();
  }, [params.pair, params.url, addMode, startPairing]);

  function handleScanned(data: string) {
    setScanning(false);
    const parsed = parseConnectionQr(data);
    if (!parsed) {
      // パース不能。手入力欄に生データを残してユーザーに委ねる。
      setUrl(data);
      return;
    }
    setUrl(parsed.baseUrl);
    setToken(parsed.token ?? "");
    connect(parsed.baseUrl, parsed.token);
  }

  return (
    <Screen>
      {router.canGoBack() ? <BackButton /> : null}
      <KeyboardAvoidingView
        style={styles.flex}
        behavior={Platform.OS === "ios" ? "padding" : undefined}
      >
      <ScrollView
        contentContainerStyle={styles.root}
        keyboardShouldPersistTaps="handled"
      >
      <View style={styles.brand}>
        <Ionicons name="disc" size={48} color={PALETTE.accent} />
        <Text style={styles.title}>{addMode ? "サーバーを追加" : "Crateforge に接続"}</Text>
        <Text style={styles.subtitle}>同じ LAN のデスクトップへ接続します</Text>
      </View>

      {pairingPhase === "idle" ? (
        <View style={styles.form}>
          <Text style={styles.fieldLabel}>サーバー URL</Text>
          <TextInput
            value={url}
            onChangeText={handleChangeUrl}
            placeholder="例: http://192.168.x.x:ポート番号"
            placeholderTextColor={PALETTE.textFaint}
            autoCapitalize="none"
            autoCorrect={false}
            keyboardType="url"
            editable={!connecting}
            style={styles.input}
            accessibilityLabel="サーバー URL"
          />
          {/* ポートは環境ごとに変わる（使用中なら別ポートで起動する）ので固定値を例示しない（round-3 N8）。 */}
          <Text style={styles.hint}>
            デスクトップの「{DESKTOP_API_SETTINGS_PATH}」に表示された URL を入力してください。
          </Text>

          <Text style={styles.fieldLabel}>トークン（LAN 接続では必須）</Text>
          <TextInput
            value={token}
            onChangeText={handleChangeToken}
            placeholder="デスクトップに表示されたトークン"
            placeholderTextColor={PALETTE.textFaint}
            autoCapitalize="none"
            autoCorrect={false}
            secureTextEntry
            editable={!connecting}
            style={styles.input}
            accessibilityLabel="トークン"
          />
          <Text style={styles.hint}>
            同じ画面に表示されるトークンを入力するか、接続 URL（?token=…）を URL 欄に貼り付けてください。
          </Text>

          {reauth && status !== "error" ? (
            <Text style={styles.hint}>
              トークンが一致しませんでした。デスクトップに表示されている新しいトークンを入力してください。
            </Text>
          ) : null}

          {addMode && addError ? (
            <Text style={styles.error} accessibilityLiveRegion="polite">
              {addError}
            </Text>
          ) : null}

          {/* 接続画面では「オフライン:」等の状態接頭辞は付けない（URL 違いなどはオフラインではない）。 */}
          {!addMode && status === "error" && error ? (
            <Text style={styles.error} accessibilityLiveRegion="polite">
              {errorKind === "unauthorized" && triedWithoutToken
                ? "LAN 接続にはトークンが必要です。デスクトップの「設定 → モバイル / API」に表示されるトークンを入力してください"
                : error}
              {autoRetrying ? "\nデスクトップが起動すると自動で接続します。" : ""}
            </Text>
          ) : null}

          <Pressable
            onPress={handleConnect}
            disabled={connecting}
            accessibilityRole="button"
            accessibilityLabel="接続"
            style={({ pressed }) => [
              styles.primary,
              connecting && styles.primaryDisabled,
              pressed && !connecting && styles.pressed,
            ]}
          >
            {connecting ? (
              <ActivityIndicator color={BRAND.accentText} />
            ) : (
              <Text style={styles.primaryText}>接続</Text>
            )}
          </Pressable>

          <View style={styles.divider}>
            <View style={styles.line} />
            <Text style={styles.or}>または</Text>
            <View style={styles.line} />
          </View>

          <Pressable
            onPress={() => setScanning(true)}
            disabled={connecting}
            accessibilityRole="button"
            accessibilityLabel="QR をスキャン"
            style={({ pressed }) => [styles.secondary, pressed && styles.pressed]}
          >
            <Ionicons name="qr-code-outline" size={20} color={PALETTE.accent} />
            <Text style={styles.secondaryText}>QR をスキャン</Text>
          </Pressable>

          {DISCOVERY_AVAILABLE ? (
            <View style={styles.discoverSection}>
              <Text style={styles.discoverHeader}>近くのサーバー</Text>
              {discovered.length === 0 ? (
                <Text style={styles.discoverHint}>同じ Wi-Fi を検索中…</Text>
              ) : (
                discovered.map(({ svc, registered }) => {
                  const key = discoveredKey(svc);
                  return (
                    <Pressable
                      key={key}
                      onPress={() => void handlePickDiscovered(svc)}
                      disabled={connecting}
                      accessibilityRole="button"
                      accessibilityLabel={`${svc.name} (${key}) に接続`}
                      style={({ pressed }) => [
                        styles.discoverItem,
                        pressed && !connecting && styles.pressed,
                      ]}
                    >
                      <Ionicons name="desktop-outline" size={18} color={PALETTE.accent} />
                      <View style={styles.discoverItemBody}>
                        <Text style={styles.discoverItemName}>{svc.name}</Text>
                        <Text style={styles.discoverItemAddr}>{key}</Text>
                      </View>
                      {registered ? <Text style={styles.discoverItemTag}>登録済み</Text> : null}
                      <Ionicons name="chevron-forward" size={18} color={PALETTE.textFaint} />
                    </Pressable>
                  );
                })
              )}
            </View>
          ) : null}

          {hasServers && !addMode ? (
            <Pressable
              onPress={() => router.push("/servers")}
              accessibilityRole="button"
              accessibilityLabel="保存済みのサーバー"
              accessibilityHint="登録済みのサーバーから選んで接続します"
              style={({ pressed }) => [styles.offlineLink, pressed && styles.pressed]}
            >
              <Ionicons name="albums-outline" size={18} color={PALETTE.accent} />
              <Text style={[styles.offlineLinkText, { color: PALETTE.accent }]}>保存済みのサーバー</Text>
            </Pressable>
          ) : null}

          {hasDownloads && !addMode ? (
            <Pressable
              onPress={() => router.replace("/")}
              accessibilityRole="button"
              accessibilityLabel="ダウンロード済みを再生（サーバーなし）"
              style={({ pressed }) => [styles.offlineLink, pressed && styles.pressed]}
            >
              <Ionicons name="cloud-offline-outline" size={18} color={PALETTE.textDim} />
              <Text style={styles.offlineLinkText}>ダウンロード済みを再生</Text>
            </Pressable>
          ) : null}
        </View>
      ) : (
        <View style={styles.pairingBox}>
          {pairingPhase === "pairing" && (
            <>
              <Text style={styles.pairingLabel}>
                {pairingCode ? "デスクトップで承認してください" : "接続中…"}
              </Text>
              {pairingCode ? (
                <>
                  <Text style={styles.pairingCode}>{pairingCode}</Text>
                  <Text style={styles.pairingInstructions}>
                    デスクトップの{"\n"}「{DESKTOP_PAIR_APPROVE_PATH}」に{"\n"}このコードを入力してください
                  </Text>
                  {pairingBaseUrl ? (
                    <Text style={styles.pairingAddr}>{pairingBaseUrl}</Text>
                  ) : null}
                  <ActivityIndicator color={PALETTE.accent} size="small" style={{ marginTop: 8 }} />
                  <Text style={styles.pairingPolling}>承認待ち中…</Text>
                </>
              ) : (
                <ActivityIndicator color={PALETTE.accent} style={{ marginVertical: 32 }} />
              )}
              <Pressable
                onPress={cancelPairing}
                accessibilityRole="button"
                accessibilityLabel="キャンセル"
                style={({ pressed }) => [styles.secondary, styles.pairingCancel, pressed && styles.pressed]}
              >
                <Text style={styles.secondaryText}>キャンセル</Text>
              </Pressable>
            </>
          )}
          {pairingPhase === "pairError" && (
            <>
              <Ionicons name="warning-outline" size={48} color={PALETTE.danger} />
              <Text style={styles.pairingErrorText}>{pairingError}</Text>
              <Pressable
                onPress={cancelPairing}
                accessibilityRole="button"
                accessibilityLabel="もう一度試す"
                style={({ pressed }) => [styles.primary, styles.pairingRetry, pressed && styles.pressed]}
              >
                <Text style={styles.primaryText}>もう一度試す</Text>
              </Pressable>
            </>
          )}
        </View>
      )}

      </ScrollView>
      </KeyboardAvoidingView>

      <Modal
        visible={scanning}
        animationType="slide"
        onRequestClose={() => setScanning(false)}
      >
        <QrScanner onScanned={handleScanned} onClose={() => setScanning(false)} />
      </Modal>
    </Screen>
  );
}

const styles = StyleSheet.create({
  flex: { flex: 1 },
  root: {
    flexGrow: 1,
    paddingHorizontal: 24,
    paddingBottom: 24,
    justifyContent: "center",
  },
  brand: {
    alignItems: "center",
    gap: 8,
    marginBottom: 36,
  },
  title: {
    color: PALETTE.text,
    fontSize: 24,
    fontWeight: "700",
  },
  subtitle: {
    color: PALETTE.textDim,
    fontSize: 14,
  },
  form: {
    gap: 10,
  },
  fieldLabel: {
    color: PALETTE.textDim,
    fontSize: 13,
    marginTop: 4,
  },
  hint: {
    color: PALETTE.textFaint,
    fontSize: 12,
    lineHeight: 17,
  },
  input: {
    backgroundColor: PALETTE.surface,
    borderWidth: 1,
    borderColor: PALETTE.border,
    borderRadius: 10,
    paddingHorizontal: 14,
    paddingVertical: 12,
    color: PALETTE.text,
    fontSize: 16,
  },
  error: {
    color: PALETTE.danger,
    fontSize: 14,
    marginTop: 4,
  },
  primary: {
    marginTop: 12,
    backgroundColor: PALETTE.accent,
    borderRadius: 10,
    paddingVertical: 14,
    alignItems: "center",
    justifyContent: "center",
    minHeight: 50,
  },
  primaryDisabled: {
    opacity: 0.6,
  },
  primaryText: {
    color: BRAND.accentText,
    fontSize: 16,
    fontWeight: "700",
  },
  pressed: {
    opacity: 0.7,
  },
  divider: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    marginVertical: 16,
  },
  line: {
    flex: 1,
    height: 1,
    backgroundColor: PALETTE.border,
  },
  or: {
    color: PALETTE.textFaint,
    fontSize: 13,
  },
  secondary: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: 8,
    borderWidth: 1,
    borderColor: PALETTE.border,
    borderRadius: 10,
    paddingVertical: 13,
  },
  secondaryText: {
    color: PALETTE.accent,
    fontSize: 15,
    fontWeight: "600",
  },
  discoverSection: {
    marginTop: 20,
    gap: 8,
  },
  discoverHeader: {
    color: PALETTE.textDim,
    fontSize: 13,
    marginBottom: 2,
  },
  discoverHint: {
    color: PALETTE.textFaint,
    fontSize: 13,
    paddingVertical: 6,
  },
  discoverItem: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    backgroundColor: PALETTE.surface,
    borderWidth: 1,
    borderColor: PALETTE.border,
    borderRadius: 10,
    paddingHorizontal: 14,
    paddingVertical: 12,
  },
  discoverItemBody: {
    flex: 1,
  },
  discoverItemName: {
    color: PALETTE.text,
    fontSize: 15,
    fontWeight: "600",
  },
  discoverItemAddr: {
    color: PALETTE.textDim,
    fontSize: 13,
    marginTop: 2,
  },
  discoverItemTag: {
    color: PALETTE.textFaint,
    fontSize: 12,
  },
  offlineLink: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: 8,
    marginTop: 16,
    paddingVertical: 12,
  },
  offlineLinkText: {
    color: PALETTE.textDim,
    fontSize: 14,
    fontWeight: "600",
  },
  // ペアリングフロー UI
  pairingBox: {
    alignItems: "center",
    gap: 16,
    paddingVertical: 16,
  },
  pairingLabel: {
    color: PALETTE.textDim,
    fontSize: 16,
    textAlign: "center",
  },
  pairingCode: {
    color: PALETTE.accent,
    fontSize: 56,
    fontWeight: "900",
    letterSpacing: 12,
    fontVariant: ["tabular-nums"],
    marginVertical: 8,
  },
  pairingInstructions: {
    color: PALETTE.text,
    fontSize: 14,
    textAlign: "center",
    lineHeight: 22,
  },
  pairingAddr: {
    color: PALETTE.textFaint,
    fontSize: 13,
    fontVariant: ["tabular-nums"],
  },
  pairingPolling: {
    color: PALETTE.textFaint,
    fontSize: 13,
  },
  pairingCancel: {
    marginTop: 8,
    paddingHorizontal: 32,
  },
  pairingErrorText: {
    color: PALETTE.danger,
    fontSize: 15,
    textAlign: "center",
    marginTop: 8,
    marginBottom: 8,
    paddingHorizontal: 16,
  },
  pairingRetry: {
    paddingHorizontal: 48,
    marginTop: 8,
  },
});
