import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open as openDir, save } from "@tauri-apps/plugin-dialog";
import { open as openShell } from "@tauri-apps/plugin-shell";
import { getVersion } from "@tauri-apps/api/app";
import { useStore } from "../store/useStore";
import { useShallow } from "zustand/react/shallow";
import * as libraryApi from "../api/library";
import * as playbackApi from "../api/playback";
import * as systemApi from "../api/system";
import * as ffmpegApi from "../api/ffmpeg";
import type { FfmpegStatus } from "../api/ffmpeg";
import * as usbApi from "../api/usbExport";
import type { RbxCliStatus, TraktorNmlStatus } from "../types";
import type { UpdateInfo } from "../api/system";
import * as serverApi from "../api/server";
import type { ApiServerStatus } from "../api/server";
import * as fontsApi from "../api/fonts";
import * as nowPlayingApi from "../api/nowPlaying";
import type { NowPlayingSnapshot } from "../api/nowPlaying";
import type { CjkFontStatus } from "../api/fonts";
import { Icon } from "./Icon";
import { InfoTip } from "./InfoTip";
import { LicenseList } from "./LicenseList";
import { KEY_NOTATIONS, KEY_NOTATION_LABELS, isKeyNotation } from "../lib/keyNotation";
import { playRipChime } from "../lib/ripChime";
import { formatSnapshotResult } from "../lib/librarySnapshot";
import { CLOSE_TO_TRAY_INFO, closeToTrayView } from "../lib/closeToTray";
import { outputDeviceOptions } from "../lib/outputDevices";
import { useEscapeKey } from "../hooks/useEscapeKey";
import { RelocatePathsDialog } from "./RelocatePathsDialog";
import { Wordmark } from "./Wordmark";

const REPO_URL = "https://github.com/tainakanchu/crateforge";

export type SettingsSection =
  | "general"
  | "playback"
  | "library"
  | "fonts"
  | "ffmpeg"
  | "usb"
  | "api"
  | "assist"
  | "updates"
  | "about";
type Section = SettingsSection;

const SECTIONS: { key: Section; label: string; icon: string }[] = [
  { key: "general", label: "一般", icon: "sliders" },
  { key: "playback", label: "再生", icon: "play" },
  { key: "library", label: "ライブラリ", icon: "folder" },
  { key: "fonts", label: "フォント", icon: "sliders" },
  { key: "ffmpeg", label: "変換", icon: "waveform" },
  { key: "usb", label: "USB 書き出し", icon: "usb" },
  { key: "api", label: "モバイル・API", icon: "info" },
  { key: "assist", label: "DJ アシスト", icon: "sparkle" },
  { key: "updates", label: "アップデート", icon: "download" },
  { key: "about", label: "情報", icon: "info" },
];

// ライセンス表記（CLI 経由で別プロセス起動している ffmpeg と、主な OSS 依存）。
const CREDITS: { name: string; license: string; note?: string }[] = [
  { name: "FFmpeg (BtbN win64 build)", license: "GPL-3.0", note: "変換時に外部プロセスとして利用。配布物には含めず上流から取得します。" },
  { name: "rbx-cli (rbxport ベース)", license: "GPL-2.0-or-later", note: "USB 書き出し (CDJ / rekordbox 互換) に外部プロセスとして利用。配布物には含めず、必要時に上流の GitHub Release から取得します。" },
  { name: "Tauri", license: "MIT / Apache-2.0" },
  { name: "React / React DOM", license: "MIT" },
  { name: "zustand", license: "MIT" },
  { name: "@tanstack/react-virtual", license: "MIT" },
  { name: "CodeMirror (@uiw/react-codemirror)", license: "MIT" },
  { name: "Symphonia", license: "MPL-2.0", note: "デコード" },
  { name: "rustfft / ebur128", license: "MIT / Apache-2.0", note: "解析 (FFT / ラウドネス)" },
  { name: "rusqlite (SQLite)", license: "MIT / Public Domain" },
  { name: "lofty", license: "MIT / Apache-2.0", note: "タグ読み書き" },
  { name: "rodio", license: "MIT / Apache-2.0", note: "再生" },
];

interface SettingsDialogProps {
  onClose: () => void;
  /** 開いたときに表示するセクション (既定は 一般)。 */
  initialSection?: SettingsSection;
}

function mb(bytes: number): string {
  return (bytes / (1024 * 1024)).toFixed(1);
}

// ISO8601 の日時から「N日前に接続」等の相対表記を作る。パース不能時は元文字列。
function relativeFromNow(iso: string): string {
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return iso;
  const sec = Math.max(0, Math.floor((Date.now() - t) / 1000));
  if (sec < 60) return "たった今接続";
  const min = Math.floor(sec / 60);
  if (min < 60) return `${min}分前に接続`;
  const hr = Math.floor(min / 60);
  if (hr < 24) return `${hr}時間前に接続`;
  const day = Math.floor(hr / 24);
  return `${day}日前に接続`;
}

export function SettingsDialog({ onClose, initialSection = "general" }: SettingsDialogProps) {
  const {
    replayGain,
    setReplayGain,
    keyNotation,
    setKeyNotation,
    autoExportEnabled,
    autoExportPath,
    setAutoExport,
    autoBackupEnabled,
    setAutoBackupEnabled,
    snapshotEnabled,
    snapshotPath,
    snapshotSync,
    setSnapshot,
    setSnapshotSync,
    ripSoundEnabled,
    setRipSoundEnabled,
    pendingUpdate,
    setPendingUpdate,
  } = useStore(
    useShallow((s) => ({
      replayGain: s.replayGain,
      setReplayGain: s.setReplayGain,
      keyNotation: s.keyNotation,
      setKeyNotation: s.setKeyNotation,
      autoExportEnabled: s.autoExportEnabled,
      autoExportPath: s.autoExportPath,
      setAutoExport: s.setAutoExport,
      autoBackupEnabled: s.autoBackupEnabled,
      setAutoBackupEnabled: s.setAutoBackupEnabled,
      snapshotEnabled: s.snapshotEnabled,
      snapshotPath: s.snapshotPath,
      snapshotSync: s.snapshotSync,
      setSnapshot: s.setSnapshot,
      setSnapshotSync: s.setSnapshotSync,
      ripSoundEnabled: s.ripSoundEnabled,
      setRipSoundEnabled: s.setRipSoundEnabled,
      pendingUpdate: s.pendingUpdate,
      setPendingUpdate: s.setPendingUpdate,
    })),
  );

  // トースト通知（alert の代わりに使用）
  const pushToast = useStore((s) => s.pushToast);

  const [section, setSection] = useState<Section>(initialSection);
  const [version, setVersion] = useState("");
  const [libraryRoot, setLibraryRoot] = useState<string | null>(null);
  const [showLicenses, setShowLicenses] = useState(false);
  // CJK 字体ゆれ吸収レベル（off / light / standard）
  const [foldLevel, setFoldLevel] = useState<string>("standard");
  // 出力デバイス (#170)
  const [outputState, setOutputState] = useState<playbackApi.OutputDevicesState | null>(null);
  const [outputBusy, setOutputBusy] = useState(false);

  // API サーバー
  const [apiStatus, setApiStatus] = useState<ApiServerStatus | null>(null);
  // ログイン時にサーバーとして起動 (#88)。null = 読み込み中 / 取得失敗。
  const [autostart, setAutostartState] = useState<boolean | null>(null);
  // 閉じたときにトレイに残す (#324)。null = 読み込み中 / 取得失敗。
  const [closeToTray, setCloseToTrayState] = useState<systemApi.CloseToTrayStatus | null>(null);
  // ポート入力の一時 state（フォーカス中の未確定値）
  const [portInput, setPortInput] = useState<string>("8787");
  // サーバー名 (入力中の値と既定名)。空 = 既定名。
  const [serverNameInput, setServerNameInput] = useState<string>("");
  const [serverNameSaved, setServerNameSaved] = useState<string>("");
  const [serverNameDefault, setServerNameDefault] = useState<string>("");
  // LAN 公開 URL コピー済みフラグ（URL → タイムアウト ID）
  const [copiedUrl, setCopiedUrl] = useState<string | null>(null);
  // LAN 公開のおすすめ接続先 QR コード（SVG 文字列）
  const [qrSvg, setQrSvg] = useState<string>("");
  // ペアリング UI
  const [pairingCode, setPairingCode] = useState<string>("");
  const [pairingMsg, setPairingMsg] = useState<{ type: "ok" | "err" | "info"; text: string } | null>(null);
  const [pairingBusy, setPairingBusy] = useState(false);
  const [pendingPairings, setPendingPairings] = useState<serverApi.PairingInfo[]>([]);
  // ペアリング済み（承認済み）デバイス一覧と、解除中の端末 ID。
  const [pairedDevices, setPairedDevices] = useState<serverApi.PairedDevice[]>([]);
  const [revokingId, setRevokingId] = useState<string | null>(null);

  // fonts
  const [fontList, setFontList] = useState<string[]>([]);
  const [uiFont, setUiFont] = useState<string>("");
  const [cjkStatus, setCjkStatus] = useState<CjkFontStatus | null>(null);
  const [cjkBusy, setCjkBusy] = useState(false);
  const [cjkProgress, setCjkProgress] = useState<string>("");

  // ffmpeg
  const [ffStatus, setFfStatus] = useState<FfmpegStatus | null>(null);
  const [ffBusy, setFfBusy] = useState(false);
  const [ffProgress, setFfProgress] = useState<string>("");

  // USB 書き出し (rbx-cli) と Traktor collection.nml
  const [rbxStatus, setRbxStatus] = useState<RbxCliStatus | null>(null);
  const [rbxBusy, setRbxBusy] = useState(false);
  const [rbxProgress, setRbxProgress] = useState<string>("");
  const [nmlStatus, setNmlStatus] = useState<TraktorNmlStatus | null>(null);

  // library.db バックアップ / 復元 / 整合性チェック / VACUUM (#167)
  const [backupBusy, setBackupBusy] = useState(false);
  const [snapshotBusy, setSnapshotBusy] = useState(false);
  const [integrityBusy, setIntegrityBusy] = useState(false);
  const [vacuumBusy, setVacuumBusy] = useState(false);
  const [restoreBusy, setRestoreBusy] = useState(false);
  // 復元確認待ちのバックアップファイルパス（null なら確認モーダル非表示）。
  const [restoreConfirmPath, setRestoreConfirmPath] = useState<string | null>(null);
  const [relocateOpen, setRelocateOpen] = useState(false);
  // 復元完了後、再起動するまで表示する案内。
  const [restoreDone, setRestoreDone] = useState(false);
  // 技術情報 (bitrate / sample rate / size / codec) の一括再読み取り (#171)。
  const [techBusy, setTechBusy] = useState(false);
  const [techProgress, setTechProgress] = useState<string>("");

  // updates
  const [checking, setChecking] = useState(false);
  const [updateInfo, setUpdateInfo] = useState<UpdateInfo | null>(null);
  const [updateMsg, setUpdateMsg] = useState("");

  const ffUnlistenRef = useRef<(() => void) | undefined>(undefined);

  const refreshFfmpeg = useCallback(async () => {
    try {
      setFfStatus(await ffmpegApi.getFfmpegStatus());
    } catch {
      setFfStatus(null);
    }
  }, []);

  useEffect(() => {
    getVersion().then(setVersion).catch(() => setVersion(""));
    libraryApi.getLibraryRoot().then(setLibraryRoot).catch(() => setLibraryRoot(null));
    libraryApi.getSearchFoldLevel().then(setFoldLevel).catch(() => setFoldLevel("standard"));
    refreshFfmpeg();
    // API サーバーの初期状態を取得。
    serverApi.getServerName().then((n) => {
      setServerNameInput(n.name ?? "");
      setServerNameSaved(n.name ?? "");
      setServerNameDefault(n.defaultName);
    }).catch(() => {});
    serverApi.getApiServerStatus().then((s) => {
      setApiStatus(s);
      setPortInput(String(s.configuredPort));
    }).catch(() => {});
    serverApi.getAutostart().then(setAutostartState).catch(() => setAutostartState(null));
    systemApi.getCloseToTray().then(setCloseToTrayState).catch(() => setCloseToTrayState(null));
    // フォント設定の初期読み込み（重い OS フォント列挙 listSystemFonts は
    // 「表示(fonts)」セクションを開いた時に遅延ロードする＝設定を開くだけでは走らせない）。
    fontsApi.getUiFont().then((f) => setUiFont(f ?? "")).catch(() => setUiFont(""));
    fontsApi.cjkFontStatus().then(setCjkStatus).catch(() => setCjkStatus(null));
  }, [refreshFfmpeg]);

  // OS フォント全列挙は重いので、fonts セクションを開いた時に一度だけ読み込む。
  useEffect(() => {
    if (section === "fonts" && fontList.length === 0) {
      fontsApi.listSystemFonts().then(setFontList).catch(() => setFontList([]));
    }
  }, [section, fontList.length]);

  // DJ アシスト (#280): 配信 (Icecast) の受信設定と状態。
  const [npSnap, setNpSnap] = useState<NowPlayingSnapshot | null>(null);
  const [npPortInput, setNpPortInput] = useState<string>("8010");
  useEffect(() => {
    if (section !== "assist") return;
    nowPlayingApi
      .getState()
      .then((s) => {
        setNpSnap(s);
        setNpPortInput(String(s.icecast.port));
      })
      .catch(() => setNpSnap(null));
    let un: (() => void) | undefined;
    let disposed = false;
    nowPlayingApi
      .onNowPlayingChanged(setNpSnap)
      .then((u) => (disposed ? u() : (un = u)))
      .catch(() => {});
    return () => {
      disposed = true;
      un?.();
    };
  }, [section]);
  const applyIcecast = async (enabled: boolean, portText: string) => {
    const port = Number(portText);
    if (!Number.isInteger(port) || port < 1 || port > 65535) {
      pushToast("error", "ポート番号は 1〜65535 で指定してください");
      setNpPortInput(String(npSnap?.icecast.port ?? 8010));
      return;
    }
    try {
      setNpSnap(await nowPlayingApi.setIcecast(enabled, port));
    } catch (e) {
      pushToast("error", `設定を保存できません: ${e}`);
    }
  };

  // rbx-cli の確認は子プロセス起動を伴うので、USB セクションを開いたときに行う。
  const refreshRbx = useCallback(async () => {
    try {
      setRbxStatus(await usbApi.getRbxCliStatus());
    } catch {
      setRbxStatus(null);
    }
    usbApi.getTraktorNmlStatus().then(setNmlStatus).catch(() => setNmlStatus(null));
  }, []);
  useEffect(() => {
    if (section === "usb") refreshRbx();
  }, [section, refreshRbx]);
  useEffect(() => {
    let un: (() => void) | undefined;
    let disposed = false;
    usbApi
      .onRbxCliProgress((p) => {
        if (p.kind === "start") setRbxProgress("ダウンロードを開始します…");
        else if (p.kind === "download")
          setRbxProgress(
            p.total > 0
              ? `ダウンロード中 ${mb(p.received)} / ${mb(p.total)} MB`
              : `ダウンロード中 ${mb(p.received)} MB`,
          );
        else if (p.kind === "verify") setRbxProgress("チェックサムを確認中…");
        else if (p.kind === "extract") setRbxProgress("展開中…");
        else if (p.kind === "done") setRbxProgress("完了しました");
        else if (p.kind === "error") setRbxProgress(`失敗: ${p.message}`);
      })
      .then((u) => {
        // 購読が確立する前に閉じられたら、その場で解除する (リーク防止)。
        if (disposed) u();
        else un = u;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      un?.();
    };
  }, []);

  const handleDownloadRbx = useCallback(async () => {
    setRbxBusy(true);
    setRbxProgress("");
    try {
      await usbApi.downloadRbxCli();
      await refreshRbx();
    } catch (err) {
      setRbxProgress(`失敗: ${err}`);
    } finally {
      setRbxBusy(false);
    }
  }, [refreshRbx]);

  const handlePickRbx = useCallback(async () => {
    const f = await openDir({ multiple: false, directory: false });
    if (typeof f !== "string") return;
    setRbxBusy(true);
    try {
      setRbxStatus(await usbApi.setRbxCliPath(f));
    } catch (err) {
      pushToast("error", `保存に失敗しました: ${err}`);
    } finally {
      setRbxBusy(false);
    }
  }, [pushToast]);

  const handleClearRbx = useCallback(async () => {
    setRbxBusy(true);
    try {
      setRbxStatus(await usbApi.setRbxCliPath(null));
    } catch (err) {
      pushToast("error", `保存に失敗しました: ${err}`);
    } finally {
      setRbxBusy(false);
    }
  }, [pushToast]);

  const handlePickNml = useCallback(async () => {
    const f = await openDir({
      multiple: false,
      directory: false,
      filters: [{ name: "Traktor collection", extensions: ["nml"] }],
    });
    if (typeof f !== "string") return;
    try {
      setNmlStatus(await usbApi.setTraktorNmlPath(f));
    } catch (err) {
      pushToast("error", `保存に失敗しました: ${err}`);
    }
  }, [pushToast]);

  const handleClearNml = useCallback(async () => {
    try {
      setNmlStatus(await usbApi.setTraktorNmlPath(null));
    } catch (err) {
      pushToast("error", `保存に失敗しました: ${err}`);
    }
  }, [pushToast]);

  // ffmpeg 取得の進捗購読。
  useEffect(() => {
    (async () => {
      ffUnlistenRef.current = await ffmpegApi.onFfmpegProgress((p) => {
        if (p.kind === "start") setFfProgress("ダウンロードを開始します…");
        else if (p.kind === "download")
          setFfProgress(
            p.total > 0
              ? `ダウンロード中 ${mb(p.received)} / ${mb(p.total)} MB`
              : `ダウンロード中 ${mb(p.received)} MB`,
          );
        else if (p.kind === "extract") setFfProgress("展開中…");
        else if (p.kind === "done") setFfProgress("完了しました");
        else if (p.kind === "error") setFfProgress(`失敗: ${p.message}`);
      });
    })();
    return () => {
      if (ffUnlistenRef.current) ffUnlistenRef.current();
    };
  }, []);

  // Esc で閉じる。
  useEscapeKey(onClose, { preventDefault: false });

  // おすすめ接続先の QR コードを生成する。
  const recommendedUrl =
    apiStatus?.lanEnabled && apiStatus.running && apiStatus.lanUrls[0] && apiStatus.token
      ? `${apiStatus.lanUrls[0]}/?token=${apiStatus.token}`
      : null;

  useEffect(() => {
    if (!recommendedUrl) {
      setQrSvg("");
      return;
    }
    let cancelled = false;
    serverApi.lanQrSvg(recommendedUrl).then((svg) => {
      if (!cancelled) setQrSvg(svg);
    }).catch(() => {
      if (!cancelled) setQrSvg("");
    });
    return () => { cancelled = true; };
  }, [recommendedUrl]);

  // API サーバーの有効化トグル。
  const handleToggleApiServer = useCallback(async () => {
    if (!apiStatus) return;
    const nextEnabled = !apiStatus.enabled;
    const port = Number(portInput) || apiStatus.configuredPort;
    try {
      const next = await serverApi.setApiServerConfig(nextEnabled, port);
      setApiStatus(next);
      setPortInput(String(next.configuredPort));
    } catch (err) {
      pushToast("error", `API サーバーの設定に失敗しました: ${err}`);
      // 失敗した場合は最新状態を再取得してトグルをリセット。
      serverApi.getApiServerStatus().then((s) => {
        setApiStatus(s);
        setPortInput(String(s.configuredPort));
      }).catch(() => {});
    }
  }, [apiStatus, portInput, pushToast]);

  // ログイン時の自動起動トグル。
  const handleToggleAutostart = useCallback(async () => {
    if (autostart === null) return;
    try {
      setAutostartState(await serverApi.setAutostart(!autostart));
    } catch (err) {
      pushToast("error", `自動起動の設定に失敗しました: ${err}`);
      serverApi.getAutostart().then(setAutostartState).catch(() => setAutostartState(null));
    }
  }, [autostart, pushToast]);

  // 閉じたときにトレイに残す (#324)。
  const handleToggleCloseToTray = useCallback(async () => {
    if (!closeToTray || closeToTray.serverRole) return;
    try {
      setCloseToTrayState(await systemApi.setCloseToTray(!closeToTray.enabled));
    } catch (err) {
      pushToast("error", `設定に失敗しました: ${err}`);
      systemApi.getCloseToTray().then(setCloseToTrayState).catch(() => setCloseToTrayState(null));
    }
  }, [closeToTray, pushToast]);
  const closeToTrayUi = closeToTrayView(closeToTray);

  // ポート番号の変更を適用（enabled=true のときのみ即時反映）。
  const handleApplyPort = useCallback(async () => {
    if (!apiStatus) return;
    const port = Number(portInput);
    if (!port || port < 1 || port > 65535) {
      pushToast("error", `ポート番号が不正です: ${portInput}`);
      setPortInput(String(apiStatus.configuredPort));
      return;
    }
    if (!apiStatus.enabled) {
      // 無効状態のときはローカル state だけ更新。
      return;
    }
    try {
      // 「有効」は保存されている設定の値を送る。サーバーとして起動中 (serverMode) の enabled は
      // 起動引数で強制された true なので、それを保存すると次の通常起動で API サーバーが動いてしまう。
      const next = await serverApi.setApiServerConfig(apiStatus.configuredEnabled, port);
      setApiStatus(next);
      setPortInput(String(next.configuredPort));
    } catch (err) {
      pushToast("error", `ポートの変更に失敗しました: ${err}`);
      serverApi.getApiServerStatus().then((s) => {
        setApiStatus(s);
        setPortInput(String(s.configuredPort));
      }).catch(() => {});
    }
  }, [apiStatus, portInput, pushToast]);

  // サーバー名の保存 (blur / Enter)。空で既定名に戻す。
  const handleApplyServerName = useCallback(async () => {
    if (serverNameInput.trim() === serverNameSaved) {
      setServerNameInput(serverNameSaved);
      return;
    }
    try {
      const next = await serverApi.setServerName(serverNameInput);
      setServerNameInput(next.name ?? "");
      setServerNameSaved(next.name ?? "");
      setServerNameDefault(next.defaultName);
    } catch (err) {
      pushToast("error", `サーバー名の設定に失敗しました: ${err}`);
      setServerNameInput(serverNameSaved);
    }
  }, [serverNameInput, serverNameSaved, pushToast]);

  // LAN 公開トグル。
  const handleToggleLan = useCallback(async (checked: boolean) => {
    try {
      const next = await serverApi.setApiLanEnabled(checked);
      setApiStatus(next);
    } catch (err) {
      pushToast("error", `LAN 公開の設定に失敗しました: ${err}`);
      serverApi.getApiServerStatus().then(setApiStatus).catch(() => {});
    }
  }, [pushToast]);

  // トークン再生成。破壊操作なので confirm で確認する。
  const handleRegenerateToken = useCallback(async () => {
    if (!window.confirm("トークンを再生成すると既存の接続がすべて無効になります。続けますか？")) return;
    try {
      const next = await serverApi.regenerateApiToken();
      setApiStatus(next);
      pushToast("success", "トークンを再生成しました。既存の接続先 URL を更新してください。");
    } catch (err) {
      pushToast("error", `トークンの再生成に失敗しました: ${err}`);
    }
  }, [pushToast]);

  // ペアリングコード承認。
  const handleApprovePairing = useCallback(async () => {
    const code = pairingCode.trim();
    if (!code) {
      setPairingMsg({ type: "err", text: "コードを入力してください。" });
      return;
    }
    setPairingBusy(true);
    setPairingMsg(null);
    try {
      const ok = await serverApi.approvePairing(code);
      if (ok) {
        setPairingMsg({ type: "ok", text: "承認しました。端末がトークンを受け取ります。" });
        setPairingCode("");
        // 承認後に待ち一覧とペアリング済み一覧の両方を更新。
        const [pending, paired] = await Promise.all([
          serverApi.listPendingPairings().catch(() => []),
          serverApi.listPairedDevices().catch(() => []),
        ]);
        setPendingPairings(pending);
        setPairedDevices(paired);
      } else {
        setPairingMsg({ type: "err", text: "コードが見つかりません。期限切れか、入力ミスの可能性があります。" });
      }
    } catch (err) {
      setPairingMsg({ type: "err", text: `承認に失敗しました: ${err}` });
    } finally {
      setPairingBusy(false);
    }
  }, [pairingCode]);

  // ペアリング待ち端末一覧を更新。
  const refreshPendingPairings = useCallback(async () => {
    try {
      const list = await serverApi.listPendingPairings();
      setPendingPairings(list);
    } catch {
      setPendingPairings([]);
    }
  }, []);

  // ペアリング済みデバイス一覧を更新。
  const refreshPairedDevices = useCallback(async () => {
    try {
      const list = await serverApi.listPairedDevices();
      setPairedDevices(list);
    } catch {
      setPairedDevices([]);
    }
  }, []);

  // デバイスのペアリングを解除。破壊操作なので confirm で確認する。
  const handleRevokeDevice = useCallback(async (id: string, label: string) => {
    if (!window.confirm(`「${label}」のペアリングを解除しますか？この端末は再接続できなくなります（再度ペアリングが必要です）。`)) return;
    setRevokingId(id);
    try {
      await serverApi.revokeDevice(id);
      await refreshPairedDevices();
      pushToast("success", "デバイスのペアリングを解除しました。");
    } catch (err) {
      pushToast("error", `ペアリングの解除に失敗しました: ${err}`);
    } finally {
      setRevokingId(null);
    }
  }, [refreshPairedDevices, pushToast]);

  // API セクションを開いたときに待ち端末・ペアリング済みデバイスを取得。
  useEffect(() => {
    if (section === "api" && apiStatus?.lanEnabled && apiStatus.running) {
      refreshPendingPairings();
      refreshPairedDevices();
    }
  }, [section, apiStatus?.lanEnabled, apiStatus?.running, refreshPendingPairings, refreshPairedDevices]);

  // URL をクリップボードにコピーし、一時的に「コピーしました」を表示。
  const handleCopyUrl = useCallback((url: string) => {
    navigator.clipboard.writeText(url).then(() => {
      setCopiedUrl(url);
      setTimeout(() => setCopiedUrl((prev) => (prev === url ? null : prev)), 2000);
    }).catch(() => {});
  }, []);

  // 出力デバイス一覧の再取得 (デバイスを抜き差ししたあとに「更新」で呼ぶ)。
  const refreshOutputDevices = useCallback(
    async (silent = false) => {
      try {
        setOutputState(await playbackApi.listOutputDevices());
      } catch (err) {
        if (!silent) pushToast("error", `出力デバイスの取得に失敗しました: ${err}`);
      }
    },
    [pushToast],
  );

  useEffect(() => {
    refreshOutputDevices(true);
  }, [refreshOutputDevices]);

  // 出力デバイスの選択肢 (同名デバイスも ID で区別する、#203)。
  const outputOptions = useMemo(() => outputDeviceOptions(outputState), [outputState]);

  // 出力デバイスの切替。"" = システム既定。失敗したら現在の状態を取り直す。
  const handleChangeOutputDevice = useCallback(
    async (v: string) => {
      const opt = outputOptions.options.find((o) => o.value === v);
      if (!opt) return;
      setOutputBusy(true);
      try {
        await playbackApi.setOutputDevice(opt.device);
      } catch (err) {
        pushToast("error", `出力デバイスを切り替えられませんでした: ${err}`);
      } finally {
        await refreshOutputDevices(true);
        setOutputBusy(false);
      }
    },
    [outputOptions, pushToast, refreshOutputDevices],
  );

  // CJK 字体ゆれ吸収レベルの変更。失敗時はアラートを表示して現在値に戻す。
  const handleChangeFoldLevel = useCallback(async (v: string) => {
    const prev = foldLevel;
    setFoldLevel(v);
    try {
      await libraryApi.setSearchFoldLevel(v);
    } catch (err) {
      pushToast("error", `字体ゆれ吸収レベルの設定に失敗しました: ${err}`);
      // 失敗した場合は最新状態を再取得して戻す。
      libraryApi.getSearchFoldLevel().then(setFoldLevel).catch(() => setFoldLevel(prev));
    }
  }, [foldLevel, pushToast]);

  const handleSetLibraryRoot = useCallback(async () => {
    const dir = await openDir({ directory: true, multiple: false });
    if (typeof dir !== "string") return;
    try {
      await libraryApi.setLibraryRoot(dir);
      setLibraryRoot(dir);
    } catch (err) {
      pushToast("error", `整理先の設定に失敗: ${err}`);
    }
  }, [pushToast]);

  // 既存トラックのパスから整理先を自動推定して設定する。
  const handleDetectLibraryRoot = useCallback(async () => {
    try {
      const detected = await libraryApi.detectLibraryRoot();
      if (!detected) {
        pushToast("info", "既存の曲から共通フォルダを推定できませんでした（曲が少ない / パスがばらばら）。");
        return;
      }
      await libraryApi.setLibraryRoot(detected);
      setLibraryRoot(detected);
    } catch (err) {
      pushToast("error", `自動検出に失敗: ${err}`);
    }
  }, [pushToast]);

  const handleToggleReplayGain = useCallback(() => {
    const next = !replayGain;
    setReplayGain(next);
    // 失敗時はトーストで通知し、ストアを元に戻す。
    playbackApi.setReplayGain(next).catch((err) => {
      pushToast("error", `ReplayGain の設定に失敗しました: ${err}`);
      setReplayGain(!next);
    });
  }, [replayGain, setReplayGain, pushToast]);

  const handleToggleAutoExport = useCallback(async () => {
    if (autoExportEnabled) {
      setAutoExport(false, autoExportPath);
      return;
    }
    let path = autoExportPath;
    if (!path) {
      const picked = await save({
        filters: [{ name: "iTunes Library XML", extensions: ["xml"] }],
        defaultPath: "iTunes Library.xml",
      });
      if (!picked) return;
      path = picked;
    }
    setAutoExport(true, path);
  }, [autoExportEnabled, autoExportPath, setAutoExport]);

  const handleChangeAutoExportPath = useCallback(async () => {
    const picked = await save({
      filters: [{ name: "iTunes Library XML", extensions: ["xml"] }],
      defaultPath: autoExportPath ?? "iTunes Library.xml",
    });
    if (!picked) return;
    setAutoExport(autoExportEnabled, picked);
  }, [autoExportEnabled, autoExportPath, setAutoExport]);

  // ライブラリのテキストスナップショット (#274)。出力先はフォルダ。
  const handleToggleSnapshot = useCallback(async () => {
    if (snapshotEnabled) {
      setSnapshot(false, snapshotPath);
      return;
    }
    let path = snapshotPath;
    if (!path) {
      const picked = await openDir({ directory: true, multiple: false });
      if (typeof picked !== "string") return;
      path = picked;
    }
    setSnapshot(true, path);
  }, [snapshotEnabled, snapshotPath, setSnapshot]);

  const handleChangeSnapshotPath = useCallback(async () => {
    const picked = await openDir({
      directory: true,
      multiple: false,
      defaultPath: snapshotPath ?? undefined,
    });
    if (typeof picked !== "string") return;
    setSnapshot(snapshotEnabled, picked);
  }, [snapshotEnabled, snapshotPath, setSnapshot]);

  const handleSnapshotNow = useCallback(async () => {
    if (!snapshotPath) return;
    setSnapshotBusy(true);
    try {
      const r = await libraryApi.exportLibrarySnapshot(snapshotPath, snapshotSync, false);
      pushToast("success", formatSnapshotResult(r));
    } catch (err) {
      pushToast("error", `スナップショットの書き出しに失敗しました: ${err}`);
    } finally {
      setSnapshotBusy(false);
    }
  }, [snapshotPath, snapshotSync, pushToast]);

  // Rust 側の既定バックアップファイル名 (library-YYYYMMDD-HHMMSS.db) と揃える。
  const defaultBackupFilename = useCallback(() => {
    const now = new Date();
    const pad = (n: number) => String(n).padStart(2, "0");
    const y = now.getFullYear();
    const m = pad(now.getMonth() + 1);
    const d = pad(now.getDate());
    const hh = pad(now.getHours());
    const mm = pad(now.getMinutes());
    const ss = pad(now.getSeconds());
    return `library-${y}${m}${d}-${hh}${mm}${ss}.db`;
  }, []);

  const handleBackupNow = useCallback(async () => {
    const picked = await save({
      filters: [{ name: "SQLite Database", extensions: ["db"] }],
      defaultPath: defaultBackupFilename(),
    });
    if (!picked) return;
    setBackupBusy(true);
    try {
      const path = await libraryApi.backupLibrary(picked);
      pushToast("success", `バックアップを保存しました: ${path}`);
    } catch (err) {
      pushToast("error", `バックアップに失敗しました: ${err}`);
    } finally {
      setBackupBusy(false);
    }
  }, [defaultBackupFilename, pushToast]);

  const handlePickRestoreFile = useCallback(async () => {
    const picked = await openDir({
      directory: false,
      multiple: false,
      filters: [{ name: "SQLite Database", extensions: ["db"] }],
    });
    if (!picked || Array.isArray(picked)) return;
    setRestoreConfirmPath(picked);
  }, []);

  const handleConfirmRestore = useCallback(async () => {
    if (!restoreConfirmPath) return;
    setRestoreBusy(true);
    try {
      const restartRequired = await libraryApi.restoreLibrary(restoreConfirmPath);
      setRestoreConfirmPath(null);
      if (restartRequired) {
        setRestoreDone(true);
      } else {
        pushToast("success", "ライブラリを復元しました");
      }
    } catch (err) {
      pushToast("error", `復元に失敗しました: ${err}`);
    } finally {
      setRestoreBusy(false);
    }
  }, [restoreConfirmPath, pushToast]);

  const handleCheckIntegrity = useCallback(async () => {
    setIntegrityBusy(true);
    try {
      const rows = await libraryApi.checkLibraryIntegrity();
      const healthy = rows.length === 1 && rows[0] === "ok";
      if (healthy) {
        pushToast("success", "整合性チェック: 問題ありませんでした");
      } else {
        pushToast("error", `整合性チェックで問題が見つかりました: ${rows.join("; ")}`, 8000);
      }
    } catch (err) {
      pushToast("error", `整合性チェックに失敗しました: ${err}`);
    } finally {
      setIntegrityBusy(false);
    }
  }, [pushToast]);

  const handleVacuum = useCallback(async () => {
    setVacuumBusy(true);
    try {
      await libraryApi.vacuumLibrary();
      pushToast("success", "ライブラリを最適化しました");
    } catch (err) {
      pushToast("error", `最適化に失敗しました: ${err}`);
    } finally {
      setVacuumBusy(false);
    }
  }, [pushToast]);

  const handleRefreshTechMeta = useCallback(async () => {
    setTechBusy(true);
    setTechProgress("");
    const unlisten = await libraryApi.onTechMetaProgress(({ done, total }) => {
      setTechProgress(total > 0 ? `${done} / ${total}` : "");
    });
    try {
      const r = await libraryApi.refreshTechMetadata();
      // 半数以上を確認できないときは保存先のオフラインを疑い、「対象なし」とは言わない。
      const unreachable = r.unchecked > 0 && r.unchecked * 2 >= r.checked;
      if (r.total === 0) {
        if (unreachable) {
          pushToast("info", `技術情報: ${r.unchecked} 曲のファイルを確認できませんでした`);
        } else {
          pushToast("success", "技術情報: 読み直しが必要な曲はありませんでした");
        }
      } else {
        const extra: string[] = [];
        if (r.missing > 0) extra.push(`ファイルなし ${r.missing} 曲`);
        if (r.failed > 0) extra.push(`読み取り失敗 ${r.failed} 曲`);
        if (unreachable) extra.push(`確認できず ${r.unchecked} 曲`);
        pushToast(
          extra.length > 0 ? "info" : "success",
          `技術情報を ${r.updated} 曲で更新しました` +
            (extra.length > 0 ? `（${extra.join(" / ")}）` : ""),
        );
      }
    } catch (err) {
      pushToast("error", `技術情報の再読み取りに失敗しました: ${err}`);
    } finally {
      unlisten();
      setTechBusy(false);
      setTechProgress("");
    }
  }, [pushToast]);

  const handleDownloadFfmpeg = useCallback(async () => {
    setFfBusy(true);
    setFfProgress("");
    try {
      await ffmpegApi.downloadFfmpeg();
      await refreshFfmpeg();
    } catch (err) {
      setFfProgress(`失敗: ${err}`);
    } finally {
      setFfBusy(false);
    }
  }, [refreshFfmpeg]);

  const handleDownloadCjk = useCallback(async () => {
    setCjkBusy(true);
    setCjkProgress("");
    const un = await fontsApi.onCjkFontProgress((p) => {
      const mbStr = (n: number) => (n / 1048576).toFixed(1);
      setCjkProgress(
        p.total > 0
          ? `${Math.round((p.downloaded / p.total) * 100)}% (${mbStr(p.downloaded)}/${mbStr(p.total)}MB)`
          : `${mbStr(p.downloaded)}MB`,
      );
    });
    try {
      await fontsApi.downloadCjkFont();
      await fontsApi.loadCjkFont(true);
      setCjkStatus(await fontsApi.cjkFontStatus());
    } catch (err) {
      pushToast("error", `CJK フォントの取得に失敗しました: ${err}`);
    } finally {
      un();
      setCjkBusy(false);
      setCjkProgress("");
    }
  }, [pushToast]);

  const handleCheckUpdate = useCallback(async () => {
    setChecking(true);
    setUpdateMsg("");
    try {
      const info = await systemApi.checkForUpdate();
      setUpdateInfo(info);
      setUpdateMsg(
        info.available
          ? `新しいバージョン ${info.latestVersion} があります（現在 ${info.currentVersion}）`
          : `最新です（${info.currentVersion}）`,
      );
    } catch (err) {
      setUpdateMsg(`確認に失敗: ${err}`);
    } finally {
      setChecking(false);
    }
  }, []);

  const handleScheduleOnClose = useCallback(() => {
    if (!updateInfo?.downloadUrl) return;
    setPendingUpdate({
      url: updateInfo.downloadUrl,
      version: updateInfo.latestVersion,
      sha256: updateInfo.downloadSha256,
      releaseUrl: updateInfo.releaseUrl,
    });
  }, [updateInfo, setPendingUpdate]);

  const openRepo = useCallback(() => {
    openShell(REPO_URL).catch(() => window.open(REPO_URL, "_blank"));
  }, []);

  const rbxSourceLabel: Record<RbxCliStatus["source"], string> = {
    override: "設定で指定したパス",
    cache: "ダウンロード済み（キャッシュ）",
    path: "PATH 上の rbx-cli（開発ビルドのみ）",
    none: "未検出",
  };

  const ffSourceLabel: Record<FfmpegStatus["source"], string> = {
    cache: "ダウンロード済み（キャッシュ）",
    bundled: "同梱（旧インストール）",
    path: "PATH 上の ffmpeg",
    none: "未検出",
  };

  return (
    <>
    <div className="modal-overlay" onClick={onClose}>
      <div className="modal settings-modal" onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <h2>
            <Icon name="settings" size={16} /> 設定
          </h2>
          <button className="modal-close" onClick={onClose}>
            <Icon name="x" size={16} />
          </button>
        </div>
        <div className="settings-body">
          <nav className="settings-nav">
            {SECTIONS.map((s) => (
              <button
                key={s.key}
                className={"settings-navitem" + (section === s.key ? " on" : "")}
                onClick={() => setSection(s.key)}
              >
                <Icon name={s.icon} size={15} />
                {s.label}
              </button>
            ))}
          </nav>

          <div className="settings-content">
            {section === "general" && (
              <>
                <Row
                  title="Key 表記"
                  info="表示だけが変わります。保存値（Camelot）や互換判定・検索（key:8A）はそのままです。"
                >
                  <select
                    value={keyNotation}
                    onChange={(e) => {
                      if (isKeyNotation(e.target.value)) setKeyNotation(e.target.value);
                    }}
                  >
                    {KEY_NOTATIONS.map((n) => (
                      <option key={n} value={n}>
                        {KEY_NOTATION_LABELS[n]}
                      </option>
                    ))}
                  </select>
                </Row>

                <Row
                  title="字体ゆれ吸収"
                  info="検索とスマートプレイリストで、字体の違いを同じ文字として扱います。強いほど広くヒットし、検索は少し重くなります。"
                >
                  <select
                    value={foldLevel}
                    onChange={(e) => handleChangeFoldLevel(e.target.value)}
                  >
                    <option value="standard">標準（かな・全半角・大小＋漢字字体 繁/簡/日）</option>
                    <option value="light">軽量（かな・全半角・大小のみ）</option>
                    <option value="off">オフ（完全一致・最速）</option>
                  </select>
                </Row>

                <Row
                  title="CD 取り込みの完了音"
                  info="CD の取り込みが終わると短い通知音を鳴らします（失敗時は低めの音）。再生中の曲には影響しません。"
                >
                  <div className="settings-pathrow">
                    <button
                      className="toolbar-btn"
                      onClick={() => playRipChime("done")}
                      title="完了音を試聴します"
                    >
                      <Icon name="play" size={14} /> 試聴
                    </button>
                    <Toggle on={ripSoundEnabled} onClick={() => setRipSoundEnabled(!ripSoundEnabled)} />
                  </div>
                </Row>

                <Row
                  title="閉じたときにトレイに残す"
                  info={CLOSE_TO_TRAY_INFO}
                  desc={closeToTrayUi.note ?? undefined}
                >
                  <Toggle
                    on={closeToTrayUi.on}
                    onClick={handleToggleCloseToTray}
                    disabled={closeToTrayUi.disabled}
                  />
                </Row>
              </>
            )}

            {section === "playback" && (
              <>
                <Row
                  title="ReplayGain"
                  info="曲ごとの音量差をならして再生します（解析済みの曲だけ）。"
                >
                  <Toggle on={replayGain} onClick={handleToggleReplayGain} />
                </Row>

                <Row
                  title="出力デバイス"
                  info="切り替えても再生中の曲・位置・キューはそのままです。「システム既定」は OS の既定出力に追従します。"
                >
                  <div className="settings-pathrow">
                    <select
                      value={outputOptions.value}
                      disabled={outputBusy || !outputState}
                      onChange={(e) => handleChangeOutputDevice(e.target.value)}
                      title={outputState?.active ? `現在の出力: ${outputState.active.name}` : undefined}
                    >
                      {outputOptions.options.map((o) => (
                        <option key={o.value} value={o.value}>
                          {o.label}
                        </option>
                      ))}
                    </select>
                    <button
                      className="toolbar-btn"
                      onClick={() => refreshOutputDevices()}
                      disabled={outputBusy}
                      title="接続中の出力デバイスを取り直します"
                    >
                      <Icon name="history" size={14} /> 更新
                    </button>
                  </div>
                </Row>
                {outputState && outputState.devices.length === 0 && (
                  <div className="settings-subrow">
                    <span className="settings-path">出力デバイスが見つかりません</span>
                  </div>
                )}
              </>
            )}

            {section === "library" && (
              <>
                <Row
                  title="整理先フォルダ"
                  desc="設定しただけでは既存のファイルは移動しません。"
                  info="取り込み・CD 取り込みの保存先と、メタデータ編集時の整理先です（<整理先>/<AlbumArtist>/<Album>/）。"
                >
                  <div className="settings-pathrow">
                    <span className="settings-path" title={libraryRoot ?? ""}>
                      {libraryRoot || "未設定（自動整理オフ）"}
                    </span>
                    <button
                      className="toolbar-btn"
                      onClick={handleDetectLibraryRoot}
                      title="既存の曲のパスから整理先フォルダを推定して設定します"
                    >
                      <Icon name="sparkle" size={14} /> 自動検出
                    </button>
                    <button className="toolbar-btn" onClick={handleSetLibraryRoot}>
                      <Icon name="folderOpen" size={14} /> 選択
                    </button>
                  </div>
                </Row>

                <Row
                  title="パスの付け替え"
                  info="ドライブやフォルダを移した・別の PC へライブラリを持っていったときに、曲のファイルパスの先頭をまとめて書き換えます。ファイルは動かしません。"
                >
                  <button className="toolbar-btn" onClick={() => setRelocateOpen(true)}>
                    <Icon name="folder" size={14} /> パスの付け替え…
                  </button>
                </Row>

                <Row
                  title="iTunes 互換 XML の自動エクスポート"
                  info="ライブラリに変更があると、操作が 1 分止まったとき・他のアプリに切り替えたとき・アプリ終了時に Library XML を書き出します（作業が続いても 10 分ごとに書き出し）。"
                >
                  <Toggle on={autoExportEnabled} onClick={handleToggleAutoExport} />
                </Row>
                {(autoExportEnabled || autoExportPath) && (
                  <div className="settings-subrow">
                    <span className="settings-path" title={autoExportPath ?? ""}>
                      {autoExportPath || "出力先 未設定"}
                    </span>
                    <button className="toolbar-btn" onClick={handleChangeAutoExportPath}>
                      <Icon name="folderOpen" size={14} /> 出力先を変更
                    </button>
                  </div>
                )}

                <Row
                  title="自動エクスポート時にあわせてバックアップ"
                  info="自動エクスポートが成功したとき library.db もバックアップします（直近5件を保持、30分未満の間隔ではスキップ）。"
                >
                  <Toggle on={autoBackupEnabled} onClick={() => setAutoBackupEnabled(!autoBackupEnabled)} />
                </Row>

                <div className="settings-sectitle">ライブラリのバックアップ</div>

                <Row
                  title="テキストスナップショット"
                  info="自動エクスポートが成功したときと起動時に、ライブラリの内容 (曲・アルバム・プレイリスト・解析値・タグ) を検索しやすい JSON に分けてフォルダへ書き出します（30分未満の間隔ではスキップ）。読むための複製で、復元には library.db のバックアップを使います。ファイルパスは含めません。git を選ぶと書き出し後にコミットし、upstream があれば push します（GitHub の公開リポジトリには push しません）。"
                >
                  <Toggle on={snapshotEnabled} onClick={handleToggleSnapshot} />
                </Row>
                {(snapshotEnabled || snapshotPath) && (
                  <div className="settings-subrow">
                    <span className="settings-path" title={snapshotPath ?? ""}>
                      {snapshotPath || "出力先 未設定"}
                    </span>
                    <button className="toolbar-btn" onClick={handleChangeSnapshotPath}>
                      <Icon name="folderOpen" size={14} /> 出力先を変更
                    </button>
                  </div>
                )}
                {(snapshotEnabled || snapshotPath) && (
                  <Row
                    title="スナップショットの同期"
                    info="git: 出力先にはプライベートリポジトリを clone したフォルダ (リポジトリのトップ) を指定します。1 つのリポジトリには 1 台の PC から書き込みます。認証は git の資格情報 (gh auth setup-git など) を使います。"
                  >
                    <select
                      value={snapshotSync}
                      onChange={(e) => {
                        const v = e.target.value;
                        if (v === "none" || v === "git") setSnapshotSync(v);
                      }}
                    >
                      <option value="none">なし（フォルダのみ）</option>
                      <option value="git">git</option>
                    </select>
                  </Row>
                )}
                {(snapshotEnabled || snapshotPath) && (
                  <Row title="スナップショットを今すぐ書き出す">
                    <button
                      className="toolbar-btn"
                      onClick={handleSnapshotNow}
                      disabled={snapshotBusy || !snapshotPath}
                    >
                      <Icon name="save" size={14} /> {snapshotBusy ? "書き出し中…" : "今すぐ書き出す"}
                    </button>
                  </Row>
                )}

                <Row
                  title="今すぐバックアップ"
                  info="解析結果やスマートプレイリストの条件など、XML に入らないデータも含めて library.db 全体を保存します。"
                >
                  <button className="toolbar-btn" onClick={handleBackupNow} disabled={backupBusy}>
                    <Icon name="save" size={14} /> {backupBusy ? "保存中…" : "今すぐバックアップ"}
                  </button>
                </Row>

                <Row
                  title="バックアップから復元"
                  desc="今のライブラリを置き換えます。"
                  info="復元前に自動で整合性チェックを行い、壊れていれば復元しません。"
                >
                  <button className="toolbar-btn" onClick={handlePickRestoreFile} disabled={restoreBusy}>
                    <Icon name="folderOpen" size={14} /> バックアップから復元…
                  </button>
                </Row>

                <Row
                  title="整合性チェック"
                  info="library.db が壊れていないか調べます（PRAGMA integrity_check）。"
                >
                  <button className="toolbar-btn" onClick={handleCheckIntegrity} disabled={integrityBusy}>
                    <Icon name="checkCircle" size={14} /> {integrityBusy ? "確認中…" : "整合性チェック"}
                  </button>
                </Row>

                <Row
                  title="最適化 (VACUUM)"
                  info="削除した分のディスク領域を回収します。曲が多いと数十秒かかることがあります。"
                >
                  <button className="toolbar-btn" onClick={handleVacuum} disabled={vacuumBusy}>
                    <Icon name="sparkle" size={14} /> {vacuumBusy ? "最適化中…" : "最適化 (VACUUM)"}
                  </button>
                </Row>

                <Row
                  title="技術情報を再読み取り"
                  info="ビットレートなどが未取得の曲と、ファイルサイズが変わった曲を読み直します。曲名などの編集内容は変わりません。"
                >
                  <button className="toolbar-btn" onClick={handleRefreshTechMeta} disabled={techBusy}>
                    <Icon name="waveform" size={14} />{" "}
                    {techBusy ? `読み取り中…${techProgress ? ` ${techProgress}` : ""}` : "技術情報を再読み取り"}
                  </button>
                </Row>
              </>
            )}

            {section === "fonts" && (
              <>
                <Row
                  title="表示フォント"
                  info="アプリ全体の基本フォント。漢字・かなはこの後ろの Noto CJK でそろえます。"
                >
                  <select
                    value={uiFont}
                    onChange={(e) => {
                      const v = e.target.value;
                      setUiFont(v);
                      fontsApi.setUiFont(v || null);
                      fontsApi.applyUiFont(v || null);
                    }}
                  >
                    <option value="">（システム既定）</option>
                    {fontList.map((f) => (
                      <option key={f} value={f}>
                        {f}
                      </option>
                    ))}
                  </select>
                </Row>

                <Row
                  title="CJK フォント (Noto Sans CJK)"
                  desc="初回に約31MB をダウンロードします。"
                  info="簡体字・繁体字・日本語を 1 つのフォントでそろえます。インストーラには入っていません。"
                >
                  <span className={"settings-badge" + (cjkStatus?.installed ? " ok" : " warn")}>
                    {cjkStatus?.installed ? (
                      <>
                        <Icon name="check" size={13} /> 適用済み
                      </>
                    ) : (
                      <>
                        <Icon name="warning" size={13} /> 未ダウンロード
                      </>
                    )}
                  </span>
                </Row>

                <div className="settings-actions">
                  <button
                    className="toolbar-btn primary"
                    onClick={handleDownloadCjk}
                    disabled={cjkBusy}
                  >
                    <Icon name="download" size={14} />
                    ダウンロード
                  </button>
                  {cjkProgress && <span className="settings-progress">{cjkProgress}</span>}
                </div>

                <div className="settings-note">
                  <Icon name="info" size={14} />
                  <span>Noto Sans CJK © Google — SIL Open Font License 1.1</span>
                </div>
              </>
            )}

            {section === "ffmpeg" && (
              <>
                <Row
                  title="ffmpeg の状態"
                  info="MP3/FLAC などへの変換に使う外部ツール。本体には組み込まず、別プロセスで呼び出します。"
                >
                  <span className={"settings-badge" + (ffStatus?.available ? " ok" : " warn")}>
                    {ffStatus?.available ? (
                      <>
                        <Icon name="check" size={13} /> 利用可能
                      </>
                    ) : (
                      <>
                        <Icon name="warning" size={13} /> 未検出
                      </>
                    )}
                  </span>
                </Row>
                {ffStatus && (
                  <div className="settings-kv">
                    <div>
                      <span className="k">取得元</span>
                      <span className="v">{ffSourceLabel[ffStatus.source]}</span>
                    </div>
                    {ffStatus.path && (
                      <div>
                        <span className="k">パス</span>
                        <span className="v mono" title={ffStatus.path}>
                          {ffStatus.path}
                        </span>
                      </div>
                    )}
                  </div>
                )}

                {ffStatus?.canDownload ? (
                  <div className="settings-note">
                    <Icon name="info" size={14} />
                    <span>
                      未検出のときは、<b>BtbN</b> の公式 win64 ビルド（GPL）を取得して
                      <code> %LOCALAPPDATA%\\…\\bin </code> に保存します。アプリを更新しても消えません。
                    </span>
                  </div>
                ) : (
                  <div className="settings-note">
                    <Icon name="info" size={14} />
                    <span>
                      この OS では自動取得は行いません。パッケージマネージャ等で ffmpeg を入れて PATH を通してください。
                    </span>
                  </div>
                )}

                <div className="settings-actions">
                  <button
                    className="toolbar-btn primary"
                    onClick={handleDownloadFfmpeg}
                    disabled={ffBusy || !ffStatus?.canDownload}
                  >
                    <Icon name="download" size={14} />
                    {ffStatus?.available ? "再取得 / 確認" : "今すぐ取得"}
                  </button>
                  <button className="toolbar-btn" onClick={refreshFfmpeg} disabled={ffBusy}>
                    再チェック
                  </button>
                  {ffProgress && <span className="settings-progress">{ffProgress}</span>}
                </div>
              </>
            )}

            {section === "usb" && (
              <>
                <Row
                  title="rbx-cli の状態"
                  info="USB 書き出し（CDJ / rekordbox 互換）に使う外部ツール。本体には組み込まず、別プロセスで呼び出します。"
                >
                  <span className={"settings-badge" + (rbxStatus?.available ? " ok" : " warn")}>
                    {rbxStatus == null ? (
                      "確認中…"
                    ) : rbxStatus.available ? (
                      <>
                        <Icon name="check" size={13} /> 利用可能
                      </>
                    ) : (
                      <>
                        <Icon name="warning" size={13} /> 利用不可
                      </>
                    )}
                  </span>
                </Row>
                {rbxStatus && (
                  <div className="settings-kv">
                    <div>
                      <span className="k">取得元</span>
                      <span className="v">{rbxSourceLabel[rbxStatus.source]}</span>
                    </div>
                    {rbxStatus.path && (
                      <div>
                        <span className="k">パス</span>
                        <span className="v mono" title={rbxStatus.path}>
                          {rbxStatus.path}
                        </span>
                      </div>
                    )}
                    {rbxStatus.version && (
                      <div>
                        <span className="k">バージョン</span>
                        <span className="v">
                          {rbxStatus.version}（protocol {rbxStatus.protocol}）
                        </span>
                      </div>
                    )}
                    <div>
                      <span className="k">取得対象</span>
                      <span className="v">v{rbxStatus.pinnedVersion}</span>
                    </div>
                  </div>
                )}
                {rbxStatus?.error && (
                  <div className="settings-note">
                    <Icon name="warning" size={14} />
                    <span>{rbxStatus.error}</span>
                  </div>
                )}
                <div className="settings-note">
                  <Icon name="info" size={14} />
                  <span>
                    rbx-cli は <b>GPL-2.0-or-later</b>（配布バイナリは実質 GPL-3.0）のオープンソースです。Crateforge
                    には同梱せず、「今すぐ取得」で上流の GitHub Release から取得し、チェックサムを確認してアプリのデータフォルダに保存します。
                    自分でビルドした rbx-cli を使う場合は「パスを指定」してください。
                  </span>
                </div>
                <div className="settings-actions">
                  <button
                    className="toolbar-btn primary"
                    onClick={handleDownloadRbx}
                    disabled={rbxBusy || !rbxStatus?.canDownload}
                  >
                    <Icon name="download" size={14} />
                    {rbxStatus?.available && rbxStatus.source === "cache" ? "再取得" : "今すぐ取得"}
                  </button>
                  <button className="toolbar-btn" onClick={handlePickRbx} disabled={rbxBusy}>
                    パスを指定…
                  </button>
                  {rbxStatus?.overridePath && (
                    <button className="toolbar-btn" onClick={handleClearRbx} disabled={rbxBusy}>
                      指定を解除
                    </button>
                  )}
                  <button className="toolbar-btn" onClick={refreshRbx} disabled={rbxBusy}>
                    再チェック
                  </button>
                  {rbxProgress && <span className="settings-progress">{rbxProgress}</span>}
                </div>

                <Row
                  title="Traktor の collection.nml"
                  info="USB 書き出しで「Traktor のキュー/グリッドを使う」ときだけ読みます（Crateforge には保存しません）。"
                >
                  <span className={"settings-badge" + (nmlStatus?.exists ? " ok" : " warn")}>
                    {nmlStatus?.exists ? "検出" : "未検出"}
                  </span>
                </Row>
                {nmlStatus && (
                  <div className="settings-kv">
                    <div>
                      <span className="k">使用するファイル</span>
                      <span className="v mono" title={nmlStatus.effectivePath ?? ""}>
                        {nmlStatus.effectivePath ?? "—"}
                      </span>
                    </div>
                    <div>
                      <span className="k">決め方</span>
                      <span className="v">
                        {nmlStatus.overridePath
                          ? "手動で指定"
                          : "自動検出（Documents/Native Instruments/Traktor */ の最新版）"}
                      </span>
                    </div>
                  </div>
                )}
                <div className="settings-actions">
                  <button className="toolbar-btn" onClick={handlePickNml}>
                    ファイルを指定…
                  </button>
                  {nmlStatus?.overridePath && (
                    <button className="toolbar-btn" onClick={handleClearNml}>
                      自動検出に戻す
                    </button>
                  )}
                </div>
              </>
            )}

            {section === "api" && (
              <>
                <div className="settings-note">
                  <Icon name="info" size={14} />
                  <span>
                    ローカル HTTP API サーバーです（既定はループバック 127.0.0.1 のみで待受）。
                    デフォルトは <b>無効</b> です。モバイルアプリ・ウェブプレイヤー（下の「LAN 公開」）や、
                    AI エージェント・外部ツールとの連携に使います。
                  </span>
                </div>

                <Row
                  title="API サーバーを有効化"
                  info={
                    apiStatus?.serverMode
                      ? "サーバーとして起動中（crateforge --server）は常に有効です。"
                      : "有効にすると 127.0.0.1 の下のポートで REST API を公開します。"
                  }
                >
                  <Toggle
                    on={apiStatus?.enabled ?? false}
                    onClick={handleToggleApiServer}
                    disabled={apiStatus?.serverMode ?? false}
                  />
                </Row>

                <Row
                  title="ログイン時にサーバーとして起動する"
                  info="ウィンドウは開かずトレイに常駐します（crateforge --server）。API サーバーは上の設定に関係なく起動します。ウィンドウはトレイかアプリをもう一度開くと出ます。"
                >
                  <Toggle
                    on={autostart ?? false}
                    onClick={handleToggleAutostart}
                    disabled={autostart === null}
                  />
                </Row>

                <Row
                  title="ポート番号"
                  desc="有効中に変えるとすぐ再起動します。"
                >
                  <div className="settings-pathrow">
                    <input
                      type="number"
                      min={1}
                      max={65535}
                      value={portInput}
                      onChange={(e) => setPortInput(e.target.value)}
                      onBlur={handleApplyPort}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.currentTarget.blur();
                        }
                      }}
                      style={{ width: 80, textAlign: "right" }}
                    />
                  </div>
                </Row>

                <Row
                  title="サーバー名"
                  info="モバイルアプリや TV のサーバー一覧に表示される名前です。空にするとこの PC のホスト名に戻ります。"
                >
                  <div className="settings-pathrow">
                    <input
                      type="text"
                      maxLength={64}
                      value={serverNameInput}
                      placeholder={serverNameDefault}
                      onChange={(e) => setServerNameInput(e.target.value)}
                      onBlur={handleApplyServerName}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.currentTarget.blur();
                        }
                      }}
                      style={{ width: 180 }}
                    />
                  </div>
                </Row>

                {apiStatus?.running && apiStatus.url && (
                  <div className="settings-note">
                    <Icon name="check" size={14} />
                    <span>
                      稼働中: <code>{apiStatus.url}</code>
                      {/* 希望ポートが使用中で別ポートに逃げたときは明示する (E7)。 */}
                      {apiStatus.port !== apiStatus.configuredPort && (
                        <>
                          <br />
                          {apiStatus.configuredPort} は使用中のため {apiStatus.port} で起動しました。
                          モバイルアプリなどにはこのポートの URL を使ってください。
                        </>
                      )}
                    </span>
                  </div>
                )}

                {apiStatus?.enabled && !apiStatus.running && (
                  <div className="settings-note">
                    <Icon name="warning" size={14} />
                    <span>有効ですが起動に失敗しています（ポートが使用中の可能性があります）。</span>
                  </div>
                )}

                {/* LAN 公開セクション */}
                <div className="settings-sectitle">LAN 公開（モバイルアプリ・ウェブプレイヤー）</div>

                {/* 見出しと同じ文言を繰り返さない (D9)。行は操作 (オン/オフ) の名前にする。 */}
                <Row
                  title="LAN に公開する"
                  info="同じ Wi-Fi のモバイルアプリや、スマホ / TV のブラウザ（ウェブプレイヤー）から再生・操作できます。トークンが必要です。"
                >
                  <Toggle
                    on={apiStatus?.lanEnabled ?? false}
                    onClick={() => handleToggleLan(!(apiStatus?.lanEnabled ?? false))}
                    disabled={!(apiStatus?.running ?? false)}
                  />
                </Row>

                {!(apiStatus?.running ?? false) && (
                  <div className="settings-note">
                    <Icon name="info" size={14} />
                    <span>LAN 公開を使うには、先に API サーバーを有効化してください。</span>
                  </div>
                )}

                {apiStatus?.lanEnabled && apiStatus.running && (
                  <>
                    {apiStatus.lanUrls.length > 0 ? (
                      <>
                        {/* おすすめ接続先 */}
                        <div className="settings-kv">
                          <div>
                            {/* 見出しは 1 行で (幅 60px の .k だと 3 行に折り返していた。D9) */}
                            <span className="k k-wide">おすすめの接続 URL</span>
                          </div>
                          <div style={{ alignItems: "flex-start", flexDirection: "column", gap: 8 }}>
                            <div style={{ display: "flex", alignItems: "center", width: "100%", gap: 6 }}>
                              <span className="v mono" style={{ flex: 1, minWidth: 0, wordBreak: "break-all", fontSize: "0.9em" }}>
                                {recommendedUrl}
                              </span>
                              <button
                                className="toolbar-btn"
                                onClick={() => recommendedUrl && handleCopyUrl(recommendedUrl)}
                                style={{ flexShrink: 0 }}
                              >
                                {copiedUrl === recommendedUrl ? (
                                  <>
                                    <Icon name="check" size={13} /> コピーしました
                                  </>
                                ) : (
                                  <>
                                    <Icon name="filePlus" size={13} /> コピー
                                  </>
                                )}
                              </button>
                            </div>
                            {qrSvg && (
                              <div
                                className="lan-qr"
                                dangerouslySetInnerHTML={{ __html: qrSvg }}
                                style={{ background: "#fff", padding: 8, width: "fit-content", borderRadius: 8 }}
                              />
                            )}
                          </div>
                        </div>

                        <div className="settings-note">
                          <Icon name="info" size={14} />
                          <span>同じ Wi-Fi のスマホ/TV でこの QR を読むか URL を開いてください。</span>
                        </div>

                        {/* その他の接続先（折りたたみ） */}
                        {apiStatus.lanUrls.slice(1).length > 0 && (
                          <details style={{ marginTop: 4 }}>
                            <summary style={{ cursor: "pointer", fontSize: "0.85em", opacity: 0.7, userSelect: "none" }}>
                              その他の接続先（うまく繋がらないとき）
                            </summary>
                            <div className="settings-kv" style={{ marginTop: 6 }}>
                              {apiStatus.lanUrls.slice(1).map((u) => {
                                const fullUrl = `${u}/?token=${apiStatus.token}`;
                                return (
                                  <div key={u} style={{ alignItems: "center" }}>
                                    <span className="v mono" style={{ flex: 1, minWidth: 0, wordBreak: "break-all", fontSize: "0.85em" }}>
                                      {fullUrl}
                                    </span>
                                    <button
                                      className="toolbar-btn"
                                      onClick={() => handleCopyUrl(fullUrl)}
                                      style={{ marginLeft: 6, flexShrink: 0 }}
                                    >
                                      {copiedUrl === fullUrl ? (
                                        <>
                                          <Icon name="check" size={13} /> コピーしました
                                        </>
                                      ) : (
                                        <>
                                          <Icon name="filePlus" size={13} /> コピー
                                        </>
                                      )}
                                    </button>
                                  </div>
                                );
                              })}
                            </div>
                          </details>
                        )}
                      </>
                    ) : (
                      <div className="settings-note">
                        <Icon name="warning" size={14} />
                        <span>LAN IP を取得できませんでした。</span>
                      </div>
                    )}

                    <Row
                      title="アクセストークン"
                      desc="再生成すると今のトークンは使えなくなります。"
                    >
                      <div className="settings-pathrow">
                        <span className="settings-badge mono" style={{ fontFamily: "monospace" }}>
                          {apiStatus.token
                            ? `${apiStatus.token.slice(0, 8)}…`
                            : "（未設定）"}
                        </span>
                        {apiStatus.token && (
                          <button
                            className="toolbar-btn"
                            onClick={() => handleCopyUrl(apiStatus.token!)}
                            title="モバイルアプリの「トークン」欄に貼り付けます"
                          >
                            {copiedUrl === apiStatus.token ? (
                              <>
                                <Icon name="check" size={13} /> コピーしました
                              </>
                            ) : (
                              <>
                                <Icon name="filePlus" size={13} /> トークンをコピー
                              </>
                            )}
                          </button>
                        )}
                        <button className="toolbar-btn" onClick={handleRegenerateToken}>
                          <Icon name="sparkle" size={14} /> 再生成
                        </button>
                      </div>
                    </Row>

                    <div className="settings-note warn">
                      <Icon name="warning" size={14} />
                      <span>
                        同じネットワークの端末からアクセスできます。信頼できる Wi-Fi のみで有効にしてください。通信は暗号化されません（HTTP）。
                      </span>
                    </div>

                    {/* ペアリングセクション */}
                    <div className="settings-sectitle">端末をペアリング</div>

                    <div className="settings-note">
                      <Icon name="info" size={14} />
                      <span>
                        TV やモバイル端末の画面に表示された 6 文字のコードを入力して「承認」してください。端末がトークンを自動取得し、トークンなしで操作できます。
                      </span>
                    </div>

                    <Row title="ペアリングコード">
                      <div className="settings-pathrow">
                        <input
                          type="text"
                          maxLength={8}
                          placeholder="例: AB2C3D"
                          value={pairingCode}
                          onChange={(e) => {
                            setPairingCode(e.target.value.toUpperCase());
                            setPairingMsg(null);
                          }}
                          onKeyDown={(e) => {
                            if (e.key === "Enter" && !pairingBusy) handleApprovePairing();
                          }}
                          style={{ width: 110, textTransform: "uppercase", fontFamily: "monospace", letterSpacing: "0.1em" }}
                        />
                        <button
                          className="toolbar-btn primary"
                          onClick={handleApprovePairing}
                          disabled={pairingBusy || !pairingCode.trim()}
                        >
                          <Icon name="check" size={14} /> 承認
                        </button>
                      </div>
                    </Row>

                    {pairingMsg && (
                      <div className={`settings-note${pairingMsg.type === "err" ? " warn" : ""}`}>
                        <Icon name={pairingMsg.type === "ok" ? "check" : "warning"} size={14} />
                        <span>{pairingMsg.text}</span>
                      </div>
                    )}

                    {pendingPairings.length > 0 && (
                      <>
                        <div style={{ marginTop: 8, fontSize: "0.85em", opacity: 0.7 }}>
                          承認待ちの端末（{pendingPairings.length} 件）：
                        </div>
                        {pendingPairings.map((p) => (
                          <div key={p.code} className="settings-kv" style={{ marginTop: 4 }}>
                            <span className="k mono" style={{ fontFamily: "monospace", letterSpacing: "0.1em" }}>
                              {p.code}
                            </span>
                            <span style={{ fontSize: "0.85em", opacity: 0.6 }}>
                              {Math.round(p.ageSecs / 60)} 分前にリクエスト
                            </span>
                          </div>
                        ))}
                        <button
                          className="toolbar-btn"
                          onClick={refreshPendingPairings}
                          style={{ marginTop: 4, alignSelf: "flex-start" }}
                        >
                          更新
                        </button>
                      </>
                    )}

                    {/* ペアリング済みデバイス */}
                    <div className="settings-sectitle">ペアリング済みデバイス</div>

                    {pairedDevices.length === 0 ? (
                      <div className="settings-note">
                        <Icon name="info" size={14} />
                        <span>
                          まだペアリングした端末はありません。上のコードを承認すると、ここに端末が並びます。各端末は個別に解除できます。
                        </span>
                      </div>
                    ) : (
                      <>
                        {pairedDevices.map((d) => {
                          const label = d.deviceName?.trim() || "名称未設定の端末";
                          return (
                            <div key={d.id} className="settings-kv" style={{ marginTop: 4, alignItems: "center" }}>
                              <div style={{ flex: 1, minWidth: 0 }}>
                                <div style={{ fontWeight: 500, wordBreak: "break-all" }}>{label}</div>
                                <div style={{ fontSize: "0.8em", opacity: 0.6 }}>
                                  {d.platform ? `${d.platform} · ` : ""}
                                  {d.role === "sync" ? "書き戻し許可 (sync)" : "リモート操作のみ (remote)"} ·
                                  {relativeFromNow(d.createdAt)}
                                </div>
                              </div>
                              <button
                                className="toolbar-btn"
                                onClick={() => handleRevokeDevice(d.id, label)}
                                disabled={revokingId === d.id}
                                style={{ flexShrink: 0 }}
                              >
                                <Icon name="x" size={13} /> 解除
                              </button>
                            </div>
                          );
                        })}
                        <button
                          className="toolbar-btn"
                          onClick={refreshPairedDevices}
                          style={{ marginTop: 4, alignSelf: "flex-start" }}
                        >
                          更新
                        </button>
                      </>
                    )}
                  </>
                )}
              </>
            )}

            {section === "assist" && (
              <>
                <Row
                  title="DJ ソフトの配信を受信"
                  info="Traktor / Mixxx の配信機能 (Broadcasting) の接続先を Crateforge にすると、デッキに曲をロードしたときの artist / title を受け取ります。音声は捨てます。待ち受けはこの PC (127.0.0.1) だけです。"
                >
                  <Toggle
                    on={npSnap?.icecast.enabled ?? false}
                    disabled={npSnap == null}
                    onClick={() => applyIcecast(!(npSnap?.icecast.enabled ?? false), npPortInput)}
                  />
                </Row>
                <Row title="ポート番号" info="既定は 8010。有効中に変えるとすぐ待ち受けし直します。">
                  <div className="settings-pathrow">
                    <input
                      type="number"
                      min={1}
                      max={65535}
                      value={npPortInput}
                      onChange={(e) => setNpPortInput(e.target.value)}
                      onBlur={() => {
                        if (npSnap && npPortInput !== String(npSnap.icecast.port)) {
                          void applyIcecast(npSnap.icecast.enabled, npPortInput);
                        }
                      }}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") e.currentTarget.blur();
                      }}
                      style={{ width: 80, textAlign: "right" }}
                    />
                  </div>
                </Row>
                {npSnap?.icecast.enabled && (
                  <div className="settings-note">
                    <Icon name={npSnap.icecast.error ? "warning" : "check"} size={14} />
                    <span>
                      {npSnap.icecast.error
                        ? npSnap.icecast.error
                        : npSnap.icecast.sources > 0
                          ? `受信中（${npSnap.icecast.sources} 件の接続）`
                          : "待ち受け中（DJ ソフトの配信を開始してください）"}
                    </span>
                  </div>
                )}
                <div className="settings-kv">
                  <div>
                    <span className="k">接続先</span>
                    <span className="v mono">
                      {npSnap?.icecast.host ?? "127.0.0.1"}:{npSnap?.icecast.port ?? 8010}
                    </span>
                  </div>
                  <div>
                    <span className="k">形式</span>
                    <span className="v">
                      Ogg Vorbis（いちばん軽い設定でよい）
                      <InfoTip
                        text="マウントパス・パスワードは何でも受け付けます。Traktor の配信は、曲をロードした時点で更新されることがあります（かけ始めた時点とは限りません）。"
                        label="形式の説明"
                      />
                    </span>
                  </div>
                </div>
                <div className="settings-actions">
                  <button
                    className="toolbar-btn primary"
                    onClick={() =>
                      nowPlayingApi
                        .openAssistWindow()
                        .catch((e) => pushToast("error", `DJ アシストを開けません: ${e}`))
                    }
                  >
                    <Icon name="sparkle" size={14} /> DJ アシストを開く
                  </button>
                </div>
              </>
            )}

            {section === "updates" && (
              <>
                <Row title="現在のバージョン">
                  <span className="settings-badge">{version || "—"}</span>
                </Row>
                <div className="settings-actions">
                  <button
                    className="toolbar-btn primary"
                    onClick={handleCheckUpdate}
                    disabled={checking}
                  >
                    <Icon name="download" size={14} />
                    {checking ? "確認中…" : "アップデートを確認"}
                  </button>
                  {updateMsg && <span className="settings-progress">{updateMsg}</span>}
                </div>

                {updateInfo?.available && (
                  <div className="settings-note">
                    <Icon name="info" size={14} />
                    <span>
                      バナーから今すぐ更新できます。または下のボタンで
                      <b> 閉じるときに更新</b> を予約できます（作業を中断しません）。
                    </span>
                  </div>
                )}

                <Row
                  title="閉じるときに更新"
                  info="アプリを閉じるときに更新をインストールします。"
                >
                  {pendingUpdate ? (
                    <div className="settings-pathrow">
                      <span className="settings-badge ok">
                        予約済み v{pendingUpdate.version}
                      </span>
                      <button className="toolbar-btn" onClick={() => setPendingUpdate(null)}>
                        取り消し
                      </button>
                    </div>
                  ) : (
                    <button
                      className="toolbar-btn"
                      onClick={handleScheduleOnClose}
                      disabled={!updateInfo?.available || !updateInfo?.downloadUrl}
                    >
                      閉じるときに更新を予約
                    </button>
                  )}
                </Row>
              </>
            )}

            {section === "about" && (
              <>
                <div className="settings-about">
                  <div className="settings-appname">
                    <Wordmark />
                  </div>
                  <div className="settings-ver">v{version || "—"}</div>
                  <p className="settings-tagline">
                    解析して選曲し、セットを鍛える。iTunes ライブラリ互換の DJ ミュージックブラウザ。
                  </p>
                  <button className="toolbar-btn" onClick={openRepo}>
                    <Icon name="info" size={14} /> リポジトリを開く
                  </button>
                </div>

                <div className="settings-sectitle">主な構成（ハイライト）</div>
                <div className="settings-credits">
                  {CREDITS.map((c) => (
                    <div key={c.name} className="settings-credit">
                      <div className="cr-top">
                        <span className="cr-name">{c.name}</span>
                        <span className="cr-lic">{c.license}</span>
                      </div>
                      {c.note && <div className="cr-note">{c.note}</div>}
                    </div>
                  ))}
                </div>

                <div className="settings-sectitle">サードパーティ・ライセンス（全文）</div>
                {showLicenses ? (
                  <LicenseList />
                ) : (
                  <div className="settings-actions">
                    <button className="toolbar-btn primary" onClick={() => setShowLicenses(true)}>
                      <Icon name="list" size={14} /> 全依存とライセンス全文を表示
                    </button>
                    <span className="settings-progress">
                      推移的依存を含む全パッケージとライセンス本文を表示します。
                    </span>
                  </div>
                )}

                <p className="settings-fine">
                  各ライブラリの著作権は各権利者に帰属します。MIT / BSD / Apache-2.0 / MPL-2.0 などのライセンスは上記「全文」に同梱しています。FFmpeg は GPL-3.0、USB 書き出しに使う rbx-cli は GPL-2.0-or-later（配布バイナリは実質 GPL-3.0）で配布されており、本アプリはこれらを外部コマンドとして呼び出すだけ（リンクはしていません／配布物にも含めません）です。rekordbox・CDJ は AlphaTheta 株式会社の商標であり、本アプリおよび rbx-cli は同社とは無関係です。
                </p>
              </>
            )}
          </div>
        </div>
      </div>
    </div>

    {relocateOpen && (
      <RelocatePathsDialog
        onClose={() => {
          setRelocateOpen(false);
          // 整理先フォルダも一緒に書き換わることがあるので読み直す。
          libraryApi.getLibraryRoot().then(setLibraryRoot).catch(() => {});
        }}
      />
    )}

    {restoreConfirmPath && (
      <div
        className="modal-overlay"
        onClick={() => !restoreBusy && setRestoreConfirmPath(null)}
      >
        <div className="modal restore-confirm-modal" onClick={(e) => e.stopPropagation()}>
          <div className="modal-header">
            <h2>
              <Icon name="warning" size={16} /> バックアップから復元しますか？
            </h2>
            <button
              className="modal-close"
              onClick={() => setRestoreConfirmPath(null)}
              disabled={restoreBusy}
            >
              <Icon name="x" size={16} />
            </button>
          </div>
          <div className="modal-body">
            <p>
              現在のライブラリを、選択したバックアップで置き換えます。この操作は元に戻せません。
            </p>
            <p className="settings-path" title={restoreConfirmPath}>
              {restoreConfirmPath}
            </p>
            <p className="settings-rowdesc">
              復元の前にバックアップファイルの整合性チェックを自動で行います。壊れている場合は復元されません。
            </p>
          </div>
          <div className="modal-footer">
            <button
              className="toolbar-btn"
              onClick={() => setRestoreConfirmPath(null)}
              disabled={restoreBusy}
            >
              キャンセル
            </button>
            <button
              className="toolbar-btn danger"
              onClick={handleConfirmRestore}
              disabled={restoreBusy}
            >
              {restoreBusy ? "復元中…" : "復元する"}
            </button>
          </div>
        </div>
      </div>
    )}

    {restoreDone && (
      <div className="modal-overlay">
        <div className="modal restore-confirm-modal" onClick={(e) => e.stopPropagation()}>
          <div className="modal-header">
            <h2>
              <Icon name="checkCircle" size={16} /> 復元が完了しました
            </h2>
          </div>
          <div className="modal-body">
            <p>
              ライブラリを復元しました。一部の状態はアプリ起動時にのみ読み込まれるため、変更を完全に反映するにはアプリの再起動が必要です。
            </p>
          </div>
          <div className="modal-footer">
            <button
              className="toolbar-btn primary"
              onClick={() => {
                setRestoreDone(false);
                onClose();
              }}
            >
              閉じる（手動で再起動してください）
            </button>
          </div>
        </div>
      </div>
    )}
    </>
  );
}

/**
 * 設定の 1 行 (#247)。
 * - `info`: 説明。見出し横の ⓘ に入れる (ホバー / クリック / フォーカスで表示)。
 * - `desc`: 行内に常に見せる短い注記。データが消える・置き換わる、ダウンロードが走る、
 *   再起動するなど、操作の前に知っておくべき注意や副作用だけに使う。
 */
function Row({
  title,
  desc,
  info,
  children,
}: {
  title: string;
  desc?: string;
  info?: string;
  children: React.ReactNode;
}) {
  return (
    <div className="settings-row">
      <div className="settings-rowtext">
        <div className="settings-rowtitle">
          {title}
          {info && <InfoTip text={info} label={`${title} の説明`} />}
        </div>
        {desc && <div className="settings-rowdesc">{desc}</div>}
      </div>
      <div className="settings-rowctl">{children}</div>
    </div>
  );
}

function Toggle({ on, onClick, disabled }: { on: boolean; onClick: () => void; disabled?: boolean }) {
  return (
    <button
      className={"settings-toggle" + (on ? " on" : "") + (disabled ? " disabled" : "")}
      onClick={disabled ? undefined : onClick}
      role="switch"
      aria-checked={on}
      disabled={disabled}
    >
      <span className="knob" />
    </button>
  );
}
