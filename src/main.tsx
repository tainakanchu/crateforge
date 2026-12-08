import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { isTauri } from "./lib/env";
import "./styles.css";
import "./styles/camelot-keys.css";

// ウィンドウごとに中身を切り替える。DJ アシストのミニ画面 (label "assist"、#280) は
// メインの App もストアも読まない (ストアは localStorage を共有するので、小さいウィンドウの
// 幅で右ペイン幅などを書き換えないように)。ブラウザ表示では `?view=assist` で確かめられる。
const isAssist = isTauri
  ? getCurrentWindow().label === "assist"
  : new URLSearchParams(window.location.search).get("view") === "assist";

async function mount() {
  const root = ReactDOM.createRoot(document.getElementById("root")!);
  if (isAssist) {
    const { AssistWindow } = await import("./components/assist/AssistWindow");
    root.render(
      <React.StrictMode>
        <AssistWindow />
      </React.StrictMode>,
    );
    return;
  }
  const { default: App } = await import("./App");
  root.render(
    <React.StrictMode>
      <App />
    </React.StrictMode>,
  );
}

void mount();
