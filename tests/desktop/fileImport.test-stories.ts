import { defineStories } from "behoove";

export const fileImport = defineStories({
  id: "fileImport",
  title: "取り込み",
  refs: ["docs/ui-spec.md §2.3, §4.1", "website/src/content/docs/guide/import.md"],
  stories: {
    folderScan: {
      title: "フォルダを取り込むと、サブフォルダもたどって flac / mp3 / m4a / wav / ogg などの対応する音楽ファイルだけを取り込み、`.` 始まりのファイル・フォルダと、置き換えた古いファイルを置く `_replaced` フォルダは飛ばす",
    },
    sameFileNotDuplicated: {
      title: "すでにライブラリにあるファイルは取り込み直しても二重に登録せず、macOS / Linux では、シンボリックリンクやハードリンクを通した別のパス・別の名前でも同じファイルとみなす",
    },
    windowsHardlinkNotDuplicated: {
      title: "Windows でも、すでにライブラリにあるファイルは、ハードリンクを通した別のパス・別の名前で取り込んでも二重に登録しない",
      deviation: {
        current: "Windows ではリンクをたどったパスだけで比べるのでハードリンクを別のファイルとみなし、確認ダイアログで「取り込む」を選ぶと同じ実体の曲が 2 つ登録される",
      },
    },
    findsImportedAndBrokenFiles: {
      title: "取り込む前に、ライブラリにある同じ曲（全角半角・かな・記号の違いを除いて曲名とアーティストが同じで、長さの差が 3 秒ちょうどまで）と、末尾がゼロで埋まった MP3 / M4A / FLAC などの圧縮形式のファイル（破損の疑い）を見つける",
    },
    confirmsBeforeImport: {
      title: "別の場所で取り込み済みの曲か破損の疑いがあるファイルが見つかったときは、取り込む前に確認ダイアログを開き、曲ごとに「取り込む / スキップ / 置き換え」を選べる",
    },
    defaultChoice: {
      title: "確認ダイアログの初めの選択は、ファイルがある取り込み済みの曲と破損の疑いがあるファイルなら「スキップ」、既存の曲のファイルが無いか壊れていれば「置き換え」、長さで確かめられない一致なら「取り込む」にする",
    },
    replaceKeepsTrack: {
      title: "取り込みの「置き換え」は、既存の曲の ID・レート・再生回数・プレイリストを残したままファイルだけを差し替え、古いファイルは削除せず `_replaced/<日付>/` へ移す（新しいファイルを読めずに失敗したら、曲も古いファイルも元のまま）",
    },
    titleArtistAlbumFromTags: {
      title: "取り込んだ曲の曲名・アーティスト・アルバムはファイルのタグから入れ、タグにアーティストやアルバムが無ければフォルダ名などで補わず空のままにし、曲名が無ければファイル名にする",
    },
    genreYearBpmFromTags: {
      title: "取り込んだ曲のジャンル・年・BPM も、ファイルのタグから入れる（BPM は ID3 の TBPM、MP4 の tmpo、Vorbis の BPM を読む）",
    },
    zipDestination: {
      title: "ドロップした zip は、整理先フォルダが未設定なら zip と同じ場所の `<zip 名>` フォルダ（同じ名前があれば `<zip 名> (2)`、`(3)` …）に、設定済みならアプリの一時フォルダに展開して整理先へコピーし、元の zip と既存のフォルダは変えない",
    },
    zipExtractsAudioOnly: {
      title: "zip から展開するのは対応する音楽ファイルだけで（画像・`__MACOSX`・`.` 始まり・シンボリックリンクは除く）、フォルダ構成を保ち、Windows で作られた zip の Shift_JIS の日本語ファイル名も文字化けさせない",
    },
    zipRejectsUnsafe: {
      title: "壊れた zip と、zip の外を指すパス（`..`・絶対パス）を含む zip、展開後の合計が上限を超える zip（上限ちょうどは展開する）は、途中まで展開したものも残さずエラーにし、一緒にドロップしたほかのファイルは取り込む",
    },
    zipArtwork: {
      title: "zip 内のジャケット画像は、曲と同じフォルダ（画像が無ければ順に親フォルダ）から `cover` > `folder` > `front` > `album` > `artwork` の順の名前で選び（画像が 1 枚だけならそれ、決められなければ付けない）、取り込んだ曲のうちアートワークの無い曲にだけ埋め込む",
    },
    xmlAddsAndKeepsLocal: {
      title: "iTunes XML を取り込むと、XML の曲とプレイリストをライブラリに足し（ファイルが見つからない曲もリンク切れの曲として登録する）、XML に無い手元の曲・プレイリストは変えずに残す",
    },
    xmlUpdatesOnlyWhenNewer: {
      title: "iTunes XML を取り込み直しても、手元のレートと再生回数は上書きせず、曲名などの情報は XML の更新日時が手元より新しいときだけ上書きする",
    },
    xmlKeepsFoldersAndOrder: {
      title: "iTunes XML のプレイリストは、入っているフォルダ（階層）と中の曲の順番を保って取り込む",
    },
  },
});
