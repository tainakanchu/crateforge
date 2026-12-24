import { defineStories } from "behoove";

export const m3u = defineStories({
  id: "m3u",
  title: "M3U / M3U8",
  refs: ["docs/ui-spec.md §2.3.1", "website/src/content/docs/guide/import.md", "#290"],
  stories: {
    importCreatesNewPlaylist: {
      title: "M3U を取り込むと、`#PLAYLIST:` の値（無ければ拡張子を除いたファイル名）を名前にした新しいプレイリストを 1 つ作って開き、既存のプレイリストには足さない（入れる曲が 1 曲も無ければ作らない）",
    },
    textEncodingAndLineEndings: {
      title: "M3U の文字コードは、BOM（UTF-8 / UTF-16）があればそれに従い、無くて UTF-8 としても読めないものは Shift_JIS、それでも読めないものは Windows-1252 とみなし、改行は CRLF・LF・CR のどれでも読む",
    },
    utf8WithoutBomIsNotMistaken: {
      title: "BOM の無い UTF-8 の M3U は、日本語を含んでいても Shift_JIS と取り違えずに UTF-8 として読む",
    },
    acceptedTrackLocations: {
      title: "M3U の曲の行は、絶対パス・M3U のあるフォルダからの相対パス・`file://` URL（パーセントエンコードも可）・Windows の `\\` 区切りのどれでも読む",
    },
    usesLibraryTrackOrImportsFile: {
      title: "M3U の曲は、同じパスの曲（Windows / macOS では大文字小文字、macOS では NFC / NFD の違いを無視）がライブラリにあれば取り込み直さずにその曲を使い、無くても音声ファイルが実在すれば取り込む",
    },
    linkedFileIsSameTrack: {
      title: "macOS / Linux では、M3U の曲がリンクやハードリンクでライブラリの曲と同じ実体のファイルを指していれば、取り込み直さずにその曲を使う",
      deviation: {
        current: "ファイル名が違い、ライブラリに記録したサイズも今のファイルと合わない（または未記録の）ハードリンクは、別の曲として取り込む",
      },
    },
    windowsHardlinkIsSameTrack: {
      title: "Windows でも、M3U の曲がハードリンクでライブラリの曲と同じ実体のファイルを指していれば、取り込み直さずにその曲を使う",
      deviation: {
        current: "Windows ではリンクをたどったパスだけで比べるので、ハードリンクをどれも別の曲として取り込む",
      },
    },
    extinfIsNotUsedForMatching: {
      title: "M3U の `#EXTINF` の長さや表示名がライブラリの曲と一致しても、それだけでは同じ曲とみなさない（照合はパスだけで行う）",
    },
    unusableEntriesAreReported: {
      title: "M3U の曲のうち、実在しない曲・対応していない形式のファイル・`http(s)://` などの URL は、プレイリストに入れず、取り込みの結果で知らせる",
    },
    missingTracksAreNotRegistered: {
      title: "M3U の曲のうち、実在しない曲はリンク切れの曲としても登録せず、拡張子は対応していても読めないファイルは取り込まずに知らせる",
    },
    repeatedEntriesAreKept: {
      title: "同じ曲が M3U に複数回書かれていれば、その回数ぶんプレイリストに入れる",
    },
    importUndoKeepsTracks: {
      title: "M3U の取り込みは操作履歴に「プレイリスト「名前」を作成」の 1 件で残り、元に戻すとプレイリストだけが消えて、取り込んだ曲はライブラリに残る",
    },
    exportFollowsPlaylistOrder: {
      title: "通常プレイリストは、プレイリストの並び順どおりに M3U8 へ書き出す",
    },
    exportUsesCurrentSmartResult: {
      title: "スマートプレイリストは、いまの条件で選ばれている曲を、条件で決めた並びと上限のとおりに M3U8 へ書き出す",
    },
    exportFileFormat: {
      title: "書き出す M3U8 は、BOM なし・改行 LF で、`#EXTM3U`、`#PLAYLIST:<名前>`、曲ごとの `#EXTINF:<秒>,<アーティスト> - <曲名>`（長さ不明は `-1`、アーティストが空なら曲名だけ）とパスを書く",
    },
    exportPathStyles: {
      title: "M3U8 の曲のパスは、相対パスを選ぶと書き出し先フォルダからの相対パスを `/` 区切りで書き（ドライブや UNC 共有が違う曲だけ絶対パス）、絶対パスを選ぶと曲の場所をそのまま書く",
    },
    exportSkipsUnknownLocations: {
      title: "ファイルの場所が記録されていない曲は M3U8 に書かず、リンク切れの曲は書く",
    },
  },
});
