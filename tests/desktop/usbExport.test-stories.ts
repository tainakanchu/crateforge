import { defineStories } from "behoove";

export const usbExport = defineStories({
  id: "usbExport",
  title: "USB 書き出し",
  refs: ["docs/ui-spec.md §3.12", "website/src/content/docs/guide/usb-export.md", "#283"],
  stories: {
    selectionExpandsFoldersAndSmartPlaylists: {
      title: "フォルダを選ぶと中のプレイリストをフォルダごと、スマートプレイリストを選ぶと書き出す時点の内容を書き出す",
    },
    libraryValuesAreExported: {
      title: "曲名・アーティスト・アルバム・ジャンル・コメント・年・トラック番号・ディスク番号・レーティング・キーは Crateforge のライブラリの値で書き出す（半星は切り上げ、キーは手動の上書きを優先して Am / F#m のような rekordbox の表記にする）",
    },
    resyncRewritesOnlyChangedTracks: {
      title: "曲を変えてから書き出し直すと、変わった曲だけをコピー・解析する（rbx-cli の更新で解析の内容が変わった直後の 1 回は、全曲を解析し直す）",
    },
    pruneRemovesTracksNotInSelection: {
      title: "以前書き出して今回の内容に無い曲は、「USB から消す」がオンなら USB から削除し、オフなら残す（プレイリストはどちらでも今回の内容に揃える）",
    },
    previousContentSurvivesInterruption: {
      title: "書き出しの中止・失敗・USB の取り外し・Crateforge の強制終了のどの場合も、USB には以前の内容がそのまま残る",
    },
    conflictStopsWithoutChangingUsb: {
      title: "前回の書き出しの後に rekordbox や CDJ で USB 上の曲の情報・プレイリスト・My Tag が変わっているときや、Crateforge 以外で書き出した曲があるときなどは、それを失わないよう、USB を変更せずに書き出しを中止する",
    },
    missingTracksAreKeptOnUsb: {
      title: "ファイルが見つからない曲もプレイリストから外さずに rbx-cli に渡し、以前この USB に書き出した曲なら「USB から消す」がオンでも USB 上の曲を残して、ほかの曲の書き出しを続ける",
    },
    missingTrackNoticeSaysExportContinues: {
      title: "以前書き出した曲のファイルが見つからないとき、書き出しの計画の画面は、USB 上の曲を残してほかの曲の書き出しを続けると案内する",
      deviation: {
        current: "計画の画面の注意書きに「以前書き出した曲が含まれていると、USB を変更せずに書き出しが中止されます」と、逆の案内が出る",
      },
    },
    traktorUsedOnlyForMatchedTracks: {
      title: "Traktor のキュー/グリッドは、ファイルパスが一致する曲か、ファイル名とサイズが一意に一致する曲にだけ使い、それ以外の曲と Traktor を使わない書き出しでは、キューもグリッドも送らない",
    },
    traktorCuesAndGridConverted: {
      title: "Traktor のグリッドマーカーは Traktor の BPM のビートグリッドに、ホットキュー 1〜8 はホットキュー A〜H に、割り当ての無いキューはメモリーキューに、ループはループになり、キューの名前はコメントになる",
    },
    traktorMatchDecidesUsbCues: {
      title: "Traktor と対応が付いた曲は、Traktor にキューが無ければ USB 上のキューも消え、対応が付かない曲と Traktor を使わない書き出しでは、USB 上のキュー（CDJ で保存したものも）がそのまま残る",
    },
    cdjEditsOverwrittenUnlessPreferred: {
      title: "Traktor のグリッドを送る曲は、CDJ でグリッドを変えていても Traktor のもので上書きし、「CDJ で変更したキュー/グリッドを優先する」がオンなら、変えた曲だけ USB 上のものをその書き出しの 1 回に限って残す",
    },
    targetPlayerRememberedPerUsb: {
      title: "対象のプレーヤーは USB（ボリューム名）ごとに記憶し、記録の無い USB・名前の無い USB・フォルダでは最後に使った設定を使う",
    },
    olderPlayersConvertAndPlanNotes: {
      title: "対象のプレーヤーが「古い機種」のときだけ AIFF への変換を rbx-cli に指定し、書き出しの計画に、変換する曲数と増える容量の目安（空き容量を超えそうなら警告）・exFAT / NTFS の USB・10,000 曲超えのうち当てはまるものだけを出す",
    },
  },
});
