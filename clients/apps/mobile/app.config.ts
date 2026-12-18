import type { ExpoConfig } from "expo/config";

// Crateforge モバイルクライアント。app.json は廃し、ここを単一の真実とする。
// 要点:
// - Android 9+ の cleartext 既定禁止を expo-build-properties で解除（LAN http 接続のため）。
// - 背景再生: iOS は UIBackgroundModes=audio。Android は expo-crateforge-android-auto の
//   MediaLibraryService（Media3）が唯一の再生サービス（Android Auto 対応）。expo-audio の Android 背景再生
//   サービスは無効化する（同一 APK に再生サービスを 2 つ置かない）。
// - QR 接続のため expo-camera にカメラ権限文言を渡す。

const config: ExpoConfig = {
  name: "Crateforge",
  slug: "crateforge",
  version: "0.1.0",
  // EAS プロジェクト（@tainakanchu/crateforge）。動的設定なので projectId は手動で持つ。
  owner: "tainakanchu",
  extra: {
    eas: {
      projectId: "e7530a3f-f8cd-4569-a543-58469097cb3e",
    },
  },
  orientation: "portrait",
  // アイコンの PNG と crateforge.icon は scripts/gen-icon-svg.mjs が作る（`pnpm gen:icons` / `pnpm gen:mobile-icons`）。
  icon: "./assets/images/icon.png",
  scheme: "crateforge",
  userInterfaceStyle: "dark",
  // EAS Update（OTA）。JS/アセットの変更は再ビルド無しで配信。
  // fingerprint ポリシー = ネイティブ構成のフィンガープリントから runtimeVersion を自動算出し、
  // ネイティブが変わった時だけ OTA を無効化（=再ビルド必須）にする安全な方式。
  runtimeVersion: { policy: "fingerprint" },
  updates: {
    url: "https://u.expo.dev/e7530a3f-f8cd-4569-a543-58469097cb3e",
    // GitHub Releases の APK（EAS Build を経由しない）も production チャネルの OTA を受ける。
    // runtimeVersion（fingerprint）が一致する時だけ適用される。
    requestHeaders: { "expo-channel-name": "production" },
  },
  ios: {
    bundleIdentifier: "com.tainakanchu.crateforge",
    supportsTablet: true,
    // Icon Composer 形式（iOS 26 の Liquid Glass）。
    icon: "./assets/crateforge.icon",
    infoPlist: {
      // 背景再生（ロック中も継続）。
      UIBackgroundModes: ["audio"],
      // mDNS（Bonjour）で同一 LAN の Crateforge サーバーを探索するための宣言。
      // iOS 14+ はローカルネットワークアクセスに明示的な許可と Bonjour サービス型の宣言が必須。
      NSBonjourServices: ["_crateforge._tcp"],
      NSLocalNetworkUsageDescription:
        "同じ Wi-Fi 上のデスクトップ（Crateforge サーバー）を自動で探すためにローカルネットワークへアクセスします。",
    },
  },
  android: {
    package: "com.tainakanchu.crateforge",
    // mDNS 探索（expo-crateforge-mdns / NsdManager）は MulticastLock 取得に
    // CHANGE_WIFI_MULTICAST_STATE が必要。モバイルには app.plugin.js が無いためここで付与。
    permissions: ["android.permission.CHANGE_WIFI_MULTICAST_STATE"],
    adaptiveIcon: {
      // 背景はデスクトップのアイコンのタイルと同じ単色、前景は Camelot の輪（セーフゾーン内）。
      backgroundColor: "#111113",
      foregroundImage: "./assets/images/android-icon-foreground.png",
      monochromeImage: "./assets/images/android-icon-monochrome.png",
    },
    predictiveBackGestureEnabled: false,
  },
  web: {
    output: "static",
    favicon: "./assets/images/favicon.png",
  },
  plugins: [
    "expo-router",
    [
      "expo-splash-screen",
      {
        backgroundColor: "#0E1416",
        android: {
          image: "./assets/images/splash-icon.png",
          imageWidth: 76,
        },
      },
    ],
    "expo-secure-store",
    // Android Auto / 単一 Media3 再生サービス。mod は後ろのプラグインから先に実行されるため、
    // expo-audio より前に置いて expo-audio の manifest 変更の後で検査・除去させる。
    "expo-crateforge-android-auto",
    // iOS の UIBackgroundModes は ios.infoPlist で明示済み。Android の AudioControlsService は作らない。
    ["expo-audio", { enableBackgroundPlayback: false }],
    [
      "expo-camera",
      {
        cameraPermission: "接続用 QR コードを読み取るためにカメラを使用します。",
        recordAudioAndroid: false,
      },
    ],
    [
      "expo-build-properties",
      {
        android: {
          // LAN の http（平文）でデスクトップ API に接続するため許可。
          usesCleartextTraffic: true,
        },
      },
    ],
  ],
  experiments: {
    // typedRoutes は expo を起動して型生成しないと未登録ルートで誤検知するため OFF。
    // （CI/ローカルの tsc 検証を安定させる。href は string 扱いになる。）
    typedRoutes: false,
    reactCompiler: true,
  },
};

export default config;
