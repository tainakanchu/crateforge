// Crateforge TV 設定画面。
// 現在の接続先を表示し、サーバー一覧（切替・追加・削除。#92）へ行ける。
// 「切断」はサーバーを一覧に残したまま接続を外す（Gate がサーバー一覧へ送る）。登録の削除は
// サーバー一覧で確認つきで行う（ボタン 1 つで登録とトークンを消さないため）。

import { useState } from "react";
import { View, Text, Pressable, StyleSheet } from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";
import { useRouter } from "expo-router";

import { selectActiveServer, serverLabel, useConnection } from "@crateforge/core";
import { PALETTE, TV_FONT } from "@/theme/palette";

export default function SettingsScreen() {
  const router = useRouter();
  const baseUrl = useConnection((s) => s.baseUrl);
  const active = useConnection(selectActiveServer);
  const disconnect = useConnection((s) => s.disconnect);
  const [focusedBtn, setFocusedBtn] = useState<string | null>(null);

  const handleDisconnect = async () => {
    // 一覧に残す（トークンも残すので一覧から選び直せる）。Gate がサーバー一覧へ送る。
    await disconnect({ keepUrl: true, keepToken: true });
  };

  return (
    <SafeAreaView style={styles.safe}>
      <View style={styles.container}>
        <Text style={styles.title}>設定</Text>

        <View style={styles.card}>
          <Text style={styles.cardLabel}>接続先</Text>
          {active ? <Text style={styles.cardName}>{serverLabel(active)}</Text> : null}
          <Text style={styles.cardValue}>{baseUrl ?? "未接続"}</Text>
        </View>

        <View style={styles.actions}>
          <Pressable
            style={[styles.button, focusedBtn === "servers" && styles.buttonFocused]}
            onFocus={() => setFocusedBtn("servers")}
            onBlur={() => setFocusedBtn(null)}
            onPress={() => router.push("/servers")}
            accessibilityLabel="サーバー"
            hasTVPreferredFocus
          >
            <Text style={styles.buttonText}>サーバー</Text>
          </Pressable>

          <Pressable
            style={[
              styles.button,
              styles.dangerButton,
              focusedBtn === "disconnect" && styles.buttonFocused,
            ]}
            onFocus={() => setFocusedBtn("disconnect")}
            onBlur={() => setFocusedBtn(null)}
            onPress={handleDisconnect}
            accessibilityLabel="切断"
          >
            <Text style={styles.buttonText}>切断</Text>
          </Pressable>

          <Pressable
            style={[
              styles.button,
              focusedBtn === "back" && styles.buttonFocused,
            ]}
            onFocus={() => setFocusedBtn("back")}
            onBlur={() => setFocusedBtn(null)}
            onPress={() => router.back()}
          >
            <Text style={styles.buttonText}>← 戻る</Text>
          </Pressable>
        </View>
      </View>
    </SafeAreaView>
  );
}

const styles = StyleSheet.create({
  safe: {
    flex: 1,
    backgroundColor: PALETTE.bg,
  },
  container: {
    flex: 1,
    padding: 64,
    gap: 32,
  },
  title: {
    fontSize: TV_FONT.xl,
    fontWeight: "700",
    color: PALETTE.teal,
    marginBottom: 16,
  },
  card: {
    backgroundColor: PALETTE.surface,
    padding: 32,
    borderRadius: 8,
    borderWidth: 1,
    borderColor: PALETTE.border,
    gap: 8,
  },
  cardLabel: {
    fontSize: TV_FONT.sm,
    color: PALETTE.textSub,
  },
  cardName: {
    fontSize: TV_FONT.md,
    color: PALETTE.text,
    fontWeight: "600",
  },
  cardValue: {
    fontSize: TV_FONT.md,
    color: PALETTE.text,
    fontFamily: "monospace",
  },
  actions: {
    flexDirection: "row",
    gap: 24,
    marginTop: 16,
  },
  button: {
    backgroundColor: PALETTE.surface,
    paddingVertical: 20,
    paddingHorizontal: 48,
    borderRadius: 8,
    borderWidth: 3,
    borderColor: "transparent",
  },
  dangerButton: {
    backgroundColor: "#5C1A1A",
  },
  buttonFocused: {
    borderColor: PALETTE.teal,
  },
  buttonText: {
    fontSize: TV_FONT.md,
    color: PALETTE.text,
    fontWeight: "600",
  },
});
